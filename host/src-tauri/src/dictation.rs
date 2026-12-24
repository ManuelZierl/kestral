//! A composer operation, independent of model generation and thread history.
use crate::{chat_app::chat_app_id, invocation_executor};
use app_host_kernel::ids::{AppId, CapabilityName, RunId};
use app_host_kernel::invocation::{InvocationRequest, InvocationResult};
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::DataScope;
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::Kernel;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

/// What dictation may touch: the kernel, and its own single active clip.
pub(crate) struct DictationHost {
    pub(crate) kernel: Arc<Mutex<Kernel>>,
    pub(crate) active: Mutex<Active>,
}

pub(crate) fn transcribe(
    host: Arc<DictationHost>,
    provider: AppId,
    request_id: String,
    recording: Recording,
) -> Result<String, String> {
    recording.validate()?;
    let input = serde_json::to_value(recording).map_err(|e| e.to_string())?;
    let input = serde_json::from_value(input).map_err(|e| e.to_string())?;
    let (run, prepared) = {
        let mut kernel = host.kernel.lock().map_err(|_| "kernel lock poisoned")?;
        let mut active = host.active.lock().map_err(|_| "dictation lock poisoned")?;
        if active.is_some() {
            return Err("Another transcription is already running".into());
        }
        if request_id.is_empty() || request_id.len() > 128 {
            return Err("Invalid dictation request ID".into());
        }
        let run = kernel
            .start_run(
                Initiator::App {
                    app_id: chat_app_id(),
                    reason: "Composer dictation".into(),
                },
                "Transcribe microphone recording",
            )
            .map_err(|e| e.to_string())?;
        let prepared = kernel
            .prepare_invocation_with_timeout(
                &run,
                &CapabilityRef {
                    provider,
                    capability: CapabilityName::new(CAPABILITY),
                },
                InvocationRequest {
                    input,
                    data_scope: DataScope::None,
                },
                Duration::from_secs(120),
            )
            .map_err(|e| e.to_string());
        *active = Some((request_id, run.clone()));
        (run, prepared)
    };
    let result = invocation_executor::execute(
        &host.kernel,
        &run,
        prepared,
        RunTerminalState::Failed,
        |token| token.execute(),
    );
    *host.active.lock().map_err(|_| "dictation lock poisoned")? = None;
    match result
        .map_err(invocation_executor::Failure::message)?
        .result
    {
        InvocationResult::Completed { result, .. } => result
            .get("text")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty() && text.len() <= 32_000)
            .map(str::to_owned)
            .ok_or_else(|| "No usable transcript returned".into()),
        InvocationResult::Refused { .. } => Err("Transcription was refused or cancelled".into()),
        InvocationResult::Failed { error } => Err(error),
    }
}

/// Cancel the active transcription only while `request_id` still names it,
/// so a stale cancel cannot stop a later clip. The caller holds the kernel
/// lock, matching the kernel-then-dictation order used by [`transcribe`].
pub(crate) fn cancel(
    host: &DictationHost,
    kernel: &mut Kernel,
    request_id: &str,
) -> Result<(), String> {
    let active = host.active.lock().map_err(|_| "dictation lock poisoned")?;
    if let Some((id, run)) = active.as_ref() {
        if id == request_id {
            kernel.cancel_pending_invocations_for_run(run);
        }
    }
    Ok(())
}

pub(crate) type Active = Option<(String, RunId)>;

#[cfg(test)]
mod tests;
