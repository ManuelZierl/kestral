//! What the host itself knows about an action awaiting approval, stated next
//! to the raw input in trusted chrome.
//!
//! Only facts the host can establish are reported: where a brokered file write
//! would land, whether something is already there, and the size and type of
//! binary data. Nothing here is taken from an app's description of itself.

use std::sync::{Arc, Mutex, OnceLock};

use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::JsonObject;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use serde_json::Value;

use crate::file_resources::FileResourceRegistryService;

/// Most text of a file that a dialog shows.
const MAX_PREVIEW_CHARS: usize = 4_000;
const MAX_MESSAGE_CHARS: usize = 500;
/// Shorter strings are read as ordinary text even if they look like base64.
const MIN_UNLABELLED_BASE64: usize = 512;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct ApprovalFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) file_write: Option<FileWriteFacts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) file_read: Option<FileReadFacts>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) binary: Vec<BinaryFacts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) model_request: Option<ModelRequestFacts>,
}

/// The parts of a model or agent request a person can check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ModelRequestFacts {
    /// The newest user message, shortened.
    pub(crate) message: Option<String>,
    pub(crate) message_truncated: bool,
    pub(crate) earlier_messages: usize,
    /// Characters of standing instructions sent along.
    pub(crate) instruction_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FileWriteFacts {
    /// The name the owner gave the registered file or folder.
    pub(crate) resource_name: String,
    /// Path inside a registered folder; empty for a registered file.
    pub(crate) relative_path: String,
    /// `None` when the host could not tell.
    pub(crate) replaces_existing: Option<bool>,
    pub(crate) bytes: usize,
    /// The new content, when it is text.
    pub(crate) text: Option<String>,
    pub(crate) text_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FileReadFacts {
    /// The name the owner gave the registered file or folder.
    pub(crate) resource_name: String,
    /// Path inside a registered folder; empty for a registered file.
    pub(crate) relative_path: String,
    /// Size of the whole file; `None` when the host could not tell.
    pub(crate) total_bytes: Option<u64>,
    /// Most the request would return.
    pub(crate) limit_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct BinaryFacts {
    pub(crate) field: String,
    pub(crate) media_type: Option<String>,
    pub(crate) bytes: usize,
}

/// Host state the facts are read from, attached once the host is built.
#[derive(Default)]
pub(crate) struct ApprovalSources {
    files: OnceLock<Arc<Mutex<FileResourceRegistryService>>>,
}

impl ApprovalSources {
    pub(crate) fn attach(&self, files: Arc<Mutex<FileResourceRegistryService>>) {
        let _ = self.files.set(files);
    }

    pub(crate) fn describe(&self, capability: &CapabilityRef, input: &JsonObject) -> ApprovalFacts {
        if capability.provider == crate::file_resources::file_broker_app_id()
            && capability.capability.as_str() == "file.create-or-replace"
        {
            if let Some(file_write) = self.describe_write(input) {
                return ApprovalFacts {
                    file_write: Some(file_write),
                    ..ApprovalFacts::default()
                };
            }
        }
        if capability.provider == crate::file_resources::file_broker_app_id()
            && capability.capability.as_str() == "file.read"
        {
            return ApprovalFacts {
                file_read: self.describe_read(input),
                ..ApprovalFacts::default()
            };
        }
        let mut binary = vec![];
        collect_binary(input, &mut binary);
        let model_request = matches!(capability.capability.as_str(), "agent.run" | "llm.generate")
            .then(|| describe_model_request(input))
            .flatten();
        ApprovalFacts {
            binary,
            model_request,
            ..ApprovalFacts::default()
        }
    }

    fn describe_read(&self, input: &JsonObject) -> Option<FileReadFacts> {
        let relative_path = input
            .get("relative_path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let files = self.files.get()?.try_lock().ok()?;
        let (resource_name, total_bytes) =
            files.read_target(input.get("resource_id")?.as_str()?, relative_path)?;
        Some(FileReadFacts {
            resource_name,
            relative_path: relative_path.to_string(),
            total_bytes,
            limit_bytes: crate::file_resources::read_limit(
                input.get("limit_bytes").and_then(Value::as_u64),
            ),
        })
    }

    fn describe_write(&self, input: &JsonObject) -> Option<FileWriteFacts> {
        let content = STANDARD
            .decode(input.get("content_base64")?.as_str()?)
            .ok()?;
        let resource_id = input.get("resource_id")?.as_str()?;
        let relative_path = input
            .get("relative_path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // Never wait: an approval must not depend on another file operation.
        let files = self.files.get()?.try_lock().ok()?;
        let (resource_name, replaces_existing) = files.write_target(resource_id, relative_path)?;
        let bytes = content.len();
        let text = String::from_utf8(content)
            .ok()
            .filter(|text| !text.contains('\0'));
        let text_truncated = text
            .as_ref()
            .is_some_and(|text| text.chars().count() > MAX_PREVIEW_CHARS);
        Some(FileWriteFacts {
            resource_name,
            relative_path: relative_path.to_string(),
            replaces_existing,
            bytes,
            text: text.map(|text| text.chars().take(MAX_PREVIEW_CHARS).collect()),
            text_truncated,
        })
    }
}

fn describe_model_request(input: &JsonObject) -> Option<ModelRequestFacts> {
    let messages = input.get("messages")?.as_array()?;
    let field = |message: &Value, name: &str| {
        message
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let separate = input
        .get("system_prompt")
        .and_then(Value::as_str)
        .map(str::to_string);
    let instructions = separate.unwrap_or_else(|| {
        messages
            .iter()
            .filter(|message| field(message, "role") == "system")
            .map(|message| field(message, "content"))
            .collect()
    });
    let turns: Vec<&Value> = messages
        .iter()
        .filter(|message| field(message, "role") != "system")
        .collect();
    let newest = turns
        .iter()
        .rposition(|message| field(message, "role") == "user");
    let content = newest.map(|index| field(turns[index], "content"));
    Some(ModelRequestFacts {
        message_truncated: content
            .as_ref()
            .is_some_and(|text| text.chars().count() > MAX_MESSAGE_CHARS),
        message: content.map(|text| text.chars().take(MAX_MESSAGE_CHARS).collect()),
        earlier_messages: turns.len() - usize::from(newest.is_some()),
        instruction_chars: instructions.chars().count(),
    })
}

fn collect_binary(input: &JsonObject, found: &mut Vec<BinaryFacts>) {
    for (field, value) in input {
        match value {
            Value::String(text) => {
                let labelled = field.ends_with("base64");
                if !labelled && text.len() < MIN_UNLABELLED_BASE64 {
                    continue;
                }
                let Ok(decoded) = STANDARD.decode(text) else {
                    continue;
                };
                let media_type = ["mime_type", "media_type", "content_type"]
                    .iter()
                    .find_map(|key| input.get(*key).and_then(Value::as_str))
                    .map(str::to_string);
                found.push(BinaryFacts {
                    field: field.clone(),
                    media_type,
                    bytes: decoded.len(),
                });
            }
            Value::Object(nested) => collect_binary(nested, found),
            Value::Array(items) => {
                for nested in items.iter().filter_map(Value::as_object) {
                    collect_binary(nested, found);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
