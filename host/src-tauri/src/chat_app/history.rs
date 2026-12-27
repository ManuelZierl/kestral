//! Convert persisted turns into bounded, provenance-aware model history.
use super::{
    truncate_chars, ChatMessage, ChatMessageRole, ChatMessageStatus, LlmChatMessage,
    MAX_HISTORY_CHARS, MAX_HISTORY_MESSAGES,
};
use crate::chat_store::ChatImage;
use crate::llm_client::ImageInput;
use serde::Serialize;

/// The part of a thread the next message sends to the model.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChatHistoryWindow {
    /// The oldest message that is still sent, or `None` when nothing is.
    pub first_sent_message_id: Option<String>,
    /// Older messages stay in the thread but are no longer sent.
    pub leaves_out_older: bool,
    /// Only the beginning of the oldest message fits.
    pub first_sent_is_shortened: bool,
}

/// Convert a persisted thread transcript into LLM conversation history.
///
/// Host-generated tool provenance and failed/refused assistant turns are
/// replayed so later questions can distinguish tool-supported answers from
/// unsupported claims. Raw tool output remains out of cross-turn history.
/// History is capped to the most recent [`MAX_HISTORY_MESSAGES`] and
/// [`MAX_HISTORY_CHARS`].
///
/// `load_image` is asked for the images of the kept messages, newest first.
/// The model is told about every image it does not return.
pub fn conversation_history(
    transcript: &[ChatMessage],
    load_image: &mut dyn FnMut(&ChatImage) -> Option<ImageInput>,
) -> Vec<LlmChatMessage> {
    let (mut history, omitted) = capped_history(transcript);
    history.drain(..omitted);
    for (view, message) in history.iter_mut().rev() {
        message.images = view.images.iter().filter_map(&mut *load_image).collect();
        if message.images.len() < view.images.len() {
            message.content.push_str(IMAGE_LEFT_OUT);
        }
    }
    let mut history = history
        .into_iter()
        .map(|(_, message)| message)
        .collect::<Vec<_>>();
    if let Some(message) = history.first_mut() {
        message.content = truncate_chars(&message.content, MAX_HISTORY_CHARS);
    }
    history
}

/// Says which messages [`conversation_history`] leaves out, for the owner.
pub fn history_window(transcript: &[ChatMessage]) -> ChatHistoryWindow {
    let (history, omitted) = capped_history(transcript);
    let first = history.get(omitted);
    ChatHistoryWindow {
        first_sent_message_id: first.map(|(view, _)| view.message_id.clone()),
        leaves_out_older: omitted > 0,
        first_sent_is_shortened: first
            .is_some_and(|(_, message)| message.content.chars().count() > MAX_HISTORY_CHARS),
    }
}

/// Every message the model could see, and how many of the oldest exceed the cap.
fn capped_history(transcript: &[ChatMessage]) -> (Vec<(&ChatMessage, LlmChatMessage)>, usize) {
    let history = transcript
        .iter()
        .enumerate()
        .filter_map(|(index, view)| {
            history_message(view, is_partial_reply(transcript, index)).map(|sent| (view, sent))
        })
        .collect::<Vec<_>>();
    let mut chars = 0;
    let kept = history
        .iter()
        .rev()
        .take(MAX_HISTORY_MESSAGES)
        .take_while(|(_, message)| {
            chars += message.content.chars().count();
            chars <= MAX_HISTORY_CHARS
        })
        .count()
        // The latest message is always sent, shortened if necessary.
        .max(history.len().min(1));
    let omitted = history.len() - kept;
    (history, omitted)
}

/// Marks text the host wrote into an assistant turn, so the model does not read
/// it back as something it said.
const HOST_STATUS_PREFIX: &str = "[host status, not a model reply]";

const IMAGE_LEFT_OUT: &str = "\n\n[host note: an image of this message is not included any more]";

/// How `keep_partial_reply` opens the explanation behind a reply that stopped
/// part-way.
pub(crate) const INCOMPLETE_REPLY_PREFIX: &str = "The reply above is incomplete.";

/// Whether this stopped turn is the model's own text, kept ahead of the host's
/// explanation of why it stopped.
fn is_partial_reply(transcript: &[ChatMessage], index: usize) -> bool {
    transcript.get(index + 1).is_some_and(|next| {
        next.role == ChatMessageRole::Assistant
            && next.status == transcript[index].status
            && next.text.starts_with(INCOMPLETE_REPLY_PREFIX)
    })
}

fn history_message(view: &ChatMessage, partial_reply: bool) -> Option<LlmChatMessage> {
    let plain = |role: &str, content: String| LlmChatMessage {
        role: role.into(),
        content,
        tool_calls: None,
        tool_call_id: None,
        name: None,
        images: vec![],
    };
    let text = view.text.trim();
    if text.is_empty() {
        return None;
    }
    match view.role {
        ChatMessageRole::User => (view.status == Some(ChatMessageStatus::Completed))
            .then(|| plain("user", view.text.clone())),
        // Replay assistant turns unless they are still in flight, so a failed or
        // refused answer stays part of the record the model reasons over. Text
        // of a failed or cancelled turn is the host's explanation, except for
        // the partial reply kept ahead of it.
        ChatMessageRole::Assistant => match view.status {
            Some(ChatMessageStatus::Pending) => None,
            Some(ChatMessageStatus::Failed | ChatMessageStatus::Cancelled) if !partial_reply => {
                Some(plain("assistant", format!("{HOST_STATUS_PREFIX} {text}")))
            }
            _ => Some(plain("assistant", view.text.clone())),
        },
        ChatMessageRole::ToolStatus => match view.status {
            Some(ChatMessageStatus::Completed) if view.run_id.is_some() => {
                Some(plain("assistant", format!("[tool success] {text}")))
            }
            Some(ChatMessageStatus::Failed) => {
                Some(plain("assistant", format!("[tool error] {text}")))
            }
            _ => None,
        },
        ChatMessageRole::System => None,
    }
}
