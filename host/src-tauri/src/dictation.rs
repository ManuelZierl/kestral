//! A composer operation, independent of model generation and thread history.
use std::time::Duration;

use app_host_kernel::ids::AppId;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};

use crate::owner_calls::{OwnerCall, OwnerCalls};

pub const CAPABILITY: &str = "speech.transcribe";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recording {
    audio_base64: String,
    mime_type: String,
    language: String,
}

impl Recording {
    fn validate(&self) -> Result<(), String> {
        if !matches!(
            self.mime_type.as_str(),
            "audio/webm" | "audio/mp4" | "audio/ogg"
        ) || self.audio_base64.is_empty()
            || self.audio_base64.len() > 960_000
            || STANDARD.decode(&self.audio_base64).is_err()
            || !(self.language == "auto"
                || (self.language.len() == 2
                    && self.language.bytes().all(|c| c.is_ascii_lowercase())))
        {
            return Err("Invalid recording, language or size (maximum 720 KB)".into());
        }
        Ok(())
    }
}

const TRANSCRIBE: OwnerCall = OwnerCall {
    capability: CAPABILITY,
    reason: "Composer dictation",
    goal: "Transcribe microphone recording",
    busy: "Another transcription is already running",
    refused: "Transcription was refused or cancelled",
    timeout: Duration::from_secs(120),
};

pub(crate) fn transcribe(
    calls: &OwnerCalls,
    provider: AppId,
    request_id: String,
    recording: Recording,
) -> Result<String, String> {
    recording.validate()?;
    calls
        .run(&TRANSCRIBE, provider, request_id, recording)?
        .get("text")
        .and_then(|text| text.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.len() <= 32_000)
        .map(str::to_owned)
        .ok_or_else(|| "No usable transcript returned".into())
}

#[cfg(test)]
mod tests;
