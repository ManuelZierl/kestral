//! Convert persisted turns into bounded, provenance-aware model history.
use super::{
    truncate_chars, ChatMessage, ChatMessageRole, ChatMessageStatus, LlmChatMessage,
    MAX_HISTORY_CHARS, MAX_HISTORY_MESSAGES,
};

/// Convert a persisted thread transcript into LLM conversation history.
///
/// Host-generated tool provenance and failed/refused assistant turns are
/// replayed so later questions can distinguish tool-supported answers from
/// unsupported claims. Raw tool output remains out of cross-turn history.
/// History is capped to the most recent [`MAX_HISTORY_MESSAGES`].
pub fn conversation_history(transcript: &[ChatMessage]) -> Vec<LlmChatMessage> {
    let mut history = transcript
        .iter()
        .filter_map(history_message)
        .collect::<Vec<_>>();
    if history.len() > MAX_HISTORY_MESSAGES {
        history.drain(..history.len() - MAX_HISTORY_MESSAGES);
    }
    while history.len() > 1
        && history
            .iter()
            .map(|message| message.content.chars().count())
            .sum::<usize>()
            > MAX_HISTORY_CHARS
    {
        history.remove(0);
    }
    if let Some(message) = history.first_mut() {
        message.content = truncate_chars(&message.content, MAX_HISTORY_CHARS);
    }
    history
}

fn history_message(view: &ChatMessage) -> Option<LlmChatMessage> {
    let plain = |role: &str, content: String| LlmChatMessage {
        role: role.into(),
        content,
        tool_calls: None,
        tool_call_id: None,
        name: None,
    };
    let text = view.text.trim();
    if text.is_empty() {
        return None;
    }
    match view.role {
        ChatMessageRole::User => (view.status == Some(ChatMessageStatus::Completed))
            .then(|| plain("user", view.text.clone())),
        // Replay assistant turns unless they are still in flight, so a failed or
        // refused answer stays part of the record the model reasons over.
        ChatMessageRole::Assistant => (view.status != Some(ChatMessageStatus::Pending))
            .then(|| plain("assistant", view.text.clone())),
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
