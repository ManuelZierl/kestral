//! Convert persisted turns into provenance-aware model history.
use super::{ChatAttachment, ChatMessage, ChatMessageRole, ChatMessageStatus, LlmChatMessage};
use crate::chat_attachments;

/// One stored message as the model reads it.
#[derive(Debug, Clone)]
pub(crate) struct HistoryTurn {
    /// Its position in the transcript.
    pub(crate) index: usize,
    pub(crate) message: LlmChatMessage,
}

/// Convert a persisted thread transcript into LLM conversation history.
///
/// Host-generated tool provenance and failed/refused assistant turns are
/// replayed so later questions can distinguish tool-supported answers from
/// unsupported claims. Raw tool output remains out of cross-turn history.
/// `context_budget` chooses how much of it a request carries.
///
/// Images stay attached as references, newest first, within what one request
/// can carry besides those of the new message (`current`).
pub(crate) fn conversation_history(
    transcript: &[ChatMessage],
    current: &[ChatAttachment],
) -> Vec<HistoryTurn> {
    let kept = chat_attachments::within_budget(transcript, current);
    transcript
        .iter()
        .enumerate()
        .filter_map(|(index, view)| {
            let message = history_message(view, is_partial_reply(transcript, index))?;
            let mut message = LlmChatMessage {
                content: chat_attachments::with_document_names(&message.content, &view.attachments),
                ..message
            };
            if view.attachments.iter().any(ChatAttachment::is_image) {
                if kept[index] == 0 {
                    let note = chat_attachments::omitted_note(&view.attachments);
                    message.content = format!("{}\n\n{note}", message.content).trim_start().into();
                } else {
                    message.images = chat_attachments::references(&view.attachments);
                }
            }
            Some(HistoryTurn { index, message })
        })
        .collect()
}

/// Marks text the host wrote into an assistant turn, so the model does not read
/// it back as something it said.
const HOST_STATUS_PREFIX: &str = "[host status, not a model reply]";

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

/// A message written in another assistant, whose files are not in Kestral.
fn with_missing_files(text: &str, names: &[String]) -> String {
    if names.is_empty() {
        return text.into();
    }
    let note = format!("[Files that are no longer available: {}]", names.join(", "));
    format!("{text}\n\n{note}").trim_start().into()
}

fn history_message(view: &ChatMessage, partial_reply: bool) -> Option<LlmChatMessage> {
    let plain = |role: &str, content: String| LlmChatMessage {
        role: role.into(),
        content,
        images: vec![],
        tool_calls: None,
        tool_call_id: None,
        name: None,
    };
    if let Some(origin) = &view.imported {
        let text = with_missing_files(&view.text, &origin.attachments);
        let role = match view.role {
            ChatMessageRole::User => "user",
            ChatMessageRole::Assistant => "assistant",
            ChatMessageRole::System | ChatMessageRole::ToolStatus => return None,
        };
        return (!text.is_empty()).then(|| plain(role, text));
    }
    let text = view.text.trim();
    if text.is_empty() && view.attachments.is_empty() {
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
