//! File content as a model sees it.
//!
//! The File Broker exchanges bytes as base64. A model reads and writes text, so
//! its tools say `content_text` instead; the capabilities stay as they are.

use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::JsonObject;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde_json::{json, Value};

const BYTES: &str = "content_base64";
const TEXT: &str = "content_text";
const WRITE: &str = "file.create-or-replace";
/// Fits into one tool result together with the other fields.
const MAX_TEXT_CHARS: usize = 24_000;

fn is(capability: &CapabilityRef, names: &[&str]) -> bool {
    capability.provider == super::file_broker_app_id()
        && names.contains(&capability.capability.as_str())
}

/// The write tool takes text.
pub(crate) fn tool_schema(capability: &CapabilityRef, schema: &mut JsonObject) {
    if !is(capability, &[WRITE]) {
        return;
    }
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.remove(BYTES);
        properties.insert(
            TEXT.into(),
            json!({"type": "string", "description": "The complete new content of the file"}),
        );
    }
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        for name in required.iter_mut().filter(|name| *name == BYTES) {
            *name = TEXT.into();
        }
    }
}

/// Turns the text a model wrote into the capability's input.
pub(crate) fn tool_input(capability: &CapabilityRef, input: &mut JsonObject) {
    if is(capability, &[WRITE]) {
        if let Some(Value::String(text)) = input.get(TEXT) {
            let bytes = STANDARD.encode(text);
            input.remove(TEXT);
            input.insert(BYTES.into(), bytes.into());
        }
    }
}

/// Shows a text file that was read as text. Other files keep their bytes.
pub(crate) fn tool_result(capability: &CapabilityRef, mut result: Value) -> Value {
    if !is(capability, &["file.read", "file.read-range"]) {
        return result;
    }
    let Some(fields) = result.as_object_mut() else {
        return result;
    };
    let starts_later = fields.get("offset_bytes").and_then(Value::as_u64) > Some(0);
    let ends_early = fields.get("truncated") == Some(&json!(true))
        || fields.get("end_of_file") == Some(&json!(false));
    let text = fields
        .get(BYTES)
        .and_then(Value::as_str)
        .and_then(|content| STANDARD.decode(content).ok())
        .and_then(|bytes| text(&bytes, starts_later, ends_early));
    let Some(mut text) = text else {
        return result;
    };
    if let Some((end, _)) = text.char_indices().nth(MAX_TEXT_CHARS) {
        text.truncate(end);
        fields.insert(
            "note".into(),
            format!("Only the first {end} bytes of this result are shown. Read the rest in parts with the file range tool.").into(),
        );
    }
    fields.remove(BYTES);
    fields.insert(TEXT.into(), text.into());
    result
}

/// The text of a UTF-8 file. A part of a file can start or end inside a
/// character, which is left out.
fn text(bytes: &[u8], starts_later: bool, ends_early: bool) -> Option<String> {
    let inside = |byte: &&u8| (0x80..0xC0).contains(*byte);
    let start = bytes.iter().take(3).take_while(inside).count();
    let bytes = &bytes[if starts_later { start } else { 0 }..];
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if ends_early && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    (!text.contains('\0')).then(|| text.to_string())
}

#[cfg(test)]
mod tests;
