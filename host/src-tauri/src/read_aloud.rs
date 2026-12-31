//! Turns one part of a message the owner chose to hear into audio. The client
//! splits the message and plays the parts; nothing keeps the audio.
use std::time::Duration;

use app_host_kernel::ids::AppId;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};

use crate::owner_calls::{OwnerCall, OwnerCalls};

pub const CAPABILITY: &str = "speech.synthesize";
/// The parts one client may prepare at the same time.
pub(crate) const MAX_PARTS: usize = 4;
const MAX_TEXT_CHARS: usize = 1_000;
const MAX_AUDIO_BASE64_CHARS: usize = 7 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SpeechPart {
    text: String,
    /// A longer piece of the same message, so that a provider can tell its
    /// language.
    sample: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SpeechAudio {
    mime_type: String,
    audio_base64: String,
}

const SYNTHESIZE: OwnerCall = OwnerCall {
    capability: CAPABILITY,
    reason: "Read a message aloud",
    goal: "Turn part of a message into speech",
    busy: "Too many parts are being read aloud at once",
    refused: "Reading aloud was refused or cancelled",
    timeout: Duration::from_secs(90),
};

pub(crate) fn synthesize(
    calls: &OwnerCalls,
    provider: AppId,
    request_id: String,
    part: SpeechPart,
) -> Result<SpeechAudio, String> {
    if part.text.trim().is_empty()
        || part.text.chars().count() > MAX_TEXT_CHARS
        || part.sample.chars().count() > 2 * MAX_TEXT_CHARS
    {
        return Err("Invalid text to read aloud".into());
    }
    let answer = calls.run(&SYNTHESIZE, provider, request_id, part)?;
    serde_json::from_value::<SpeechAudio>(answer)
        .ok()
        .filter(|audio| {
            matches!(
                audio.mime_type.as_str(),
                "audio/wav" | "audio/mpeg" | "audio/ogg" | "audio/flac" | "audio/mp4"
            ) && (1..=MAX_AUDIO_BASE64_CHARS).contains(&audio.audio_base64.len())
                && STANDARD.decode(&audio.audio_base64).is_ok()
        })
        .ok_or_else(|| "No usable audio returned".into())
}

#[cfg(test)]
mod tests;
