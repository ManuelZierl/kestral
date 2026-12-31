//! Whole files on their way from an app surface to that app's own backend.
//!
//! A message between a surface and the host is smaller than most files. The
//! host therefore collects one file per open surface in memory, and the app
//! then names the finished file in a single capability call. Holding a file is
//! not an action: it reads nothing, reaches no backend and is never stored.
//!
//! A capability opts in with [`MARKER`] and a required `file` input, which is
//! the SHA-256 of a held file. The backend receives the content in
//! `_kestral.file`, so the Run's recorded input still identifies it.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use app_host_kernel::ids::{AppId, ResourceId};
use app_host_kernel::invocation::{HandlerFailure, InvocationContext, InvocationResult};
use app_host_kernel::kernel::{Kernel, SurfaceActionOutcome};
use app_host_kernel::primitives::capability::{
    CapabilityDeclaration, CapabilityEffect, CapabilityRef,
};
use app_host_kernel::primitives::grant::{DataScope, GrantStatus};
use app_host_kernel::primitives::surface::ActionIntent;
use app_host_kernel::services::surfaces::SurfaceBinding;
use app_host_kernel::JsonObject;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::file_resources::{
    file_broker_app_id, FileResourceGrantOperation, FileResourceRegistryService,
    SurfaceFileResource, MAX_WHOLE_FILE_BYTES,
};

const MARKER: &str = "x-kestral-file-input-v1";
const MAX_PART_BYTES: usize = 512 * 1024;
/// Files kept at once, over all surfaces.
const MAX_HELD_FILES: usize = 4;
const KEPT_FOR: Duration = Duration::from_secs(10 * 60);

/// What a surface learns about the file it handed over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SurfaceFileStatus {
    pub(crate) received_bytes: usize,
    pub(crate) total_bytes: usize,
    /// Set once the file is complete. It is the `file` input of a capability.
    pub(crate) sha256: Option<String>,
}

/// One part of a file. The part at offset 0 starts a new file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SurfaceFilePart {
    pub(crate) offset_bytes: usize,
    pub(crate) total_bytes: usize,
    pub(crate) content_base64: String,
}

/// A registered file the surface asks the File Broker for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SurfaceFileRequest {
    pub(crate) resource_id: ResourceId,
    #[serde(default)]
    pub(crate) relative_path: Option<String>,
    /// A larger file is reported with its size and not held.
    pub(crate) max_bytes: u64,
    pub(crate) goal: String,
}

struct HeldFile {
    app_id: AppId,
    total: usize,
    bytes: Arc<Vec<u8>>,
    sha256: Option<String>,
    touched: Instant,
}

#[derive(Default)]
pub(crate) struct SurfaceFiles {
    held: Mutex<BTreeMap<SurfaceBinding, HeldFile>>,
    /// Documents on their way from Chat to the app that reads them.
    pub(crate) documents: crate::chat_documents::DocumentUploads,
    /// Files attached to chats, and files that apps create.
    pub(crate) app_files: crate::app_files::AppFiles,
}

impl SurfaceFiles {
    fn slots(&self) -> MutexGuard<'_, BTreeMap<SurfaceBinding, HeldFile>> {
        self.slots_at(Instant::now())
    }

    fn slots_at(&self, now: Instant) -> MutexGuard<'_, BTreeMap<SurfaceBinding, HeldFile>> {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.retain(|_, file| now.saturating_duration_since(file.touched) < KEPT_FOR);
        held
    }

    pub(crate) fn append(
        &self,
        binding: &SurfaceBinding,
        part: &SurfaceFilePart,
    ) -> Result<SurfaceFileStatus, String> {
        if part.total_bytes == 0 {
            return Err("The file is empty.".into());
        }
        if part.total_bytes > MAX_WHOLE_FILE_BYTES {
            return Err(format!(
                "The file is larger than {} MiB.",
                MAX_WHOLE_FILE_BYTES / (1024 * 1024)
            ));
        }
        let content = STANDARD
            .decode(&part.content_base64)
            .map_err(|_| "The file part is not valid base64.".to_string())?;
        if content.len() > MAX_PART_BYTES {
            return Err("A file part may hold at most 512 KiB.".into());
        }
        let mut held = self.slots();
        if part.offset_bytes == 0 {
            Self::make_room(&mut held, binding)?;
            held.insert(
                binding.clone(),
                HeldFile {
                    app_id: binding.app_id.clone(),
                    total: part.total_bytes,
                    bytes: Arc::default(),
                    sha256: None,
                    touched: Instant::now(),
                },
            );
        }
        let fits = held.get(binding).is_some_and(|file| {
            file.sha256.is_none()
                && file.total == part.total_bytes
                && file.bytes.len() == part.offset_bytes
                && !content.is_empty()
                && content.len() <= part.total_bytes - part.offset_bytes
        });
        if !fits {
            held.remove(binding);
            return Err(
                "The parts of the file did not fit together. Choose the file again.".into(),
            );
        }
        let file = held.get_mut(binding).expect("checked above");
        Arc::make_mut(&mut file.bytes).extend_from_slice(&content);
        file.touched = Instant::now();
        if file.bytes.len() == file.total {
            file.sha256 = Some(sha256(&file.bytes));
        }
        Ok(SurfaceFileStatus {
            received_bytes: file.bytes.len(),
            total_bytes: file.total,
            sha256: file.sha256.clone(),
        })
    }

    /// Hold a complete file and return its SHA-256.
    pub(crate) fn hold(&self, binding: &SurfaceBinding, bytes: Vec<u8>) -> Result<String, String> {
        let sha256 = sha256(&bytes);
        let mut held = self.slots();
        Self::make_room(&mut held, binding)?;
        held.insert(
            binding.clone(),
            HeldFile {
                app_id: binding.app_id.clone(),
                total: bytes.len(),
                sha256: Some(sha256.clone()),
                bytes: Arc::new(bytes),
                touched: Instant::now(),
            },
        );
        Ok(sha256)
    }

    /// A surface holds one file; another surface's file is never pushed out.
    fn make_room(
        held: &mut BTreeMap<SurfaceBinding, HeldFile>,
        binding: &SurfaceBinding,
    ) -> Result<(), String> {
        held.remove(binding);
        if held.len() >= MAX_HELD_FILES {
            return Err(
                "Other app pages are holding files. Close one of them, or try again in 10 minutes."
                    .into(),
            );
        }
        Ok(())
    }

    pub(crate) fn release(&self, binding: &SurfaceBinding) {
        self.slots().remove(binding);
    }

    /// Forget what the pages of an app that is no longer active handed over.
    pub(crate) fn release_app(&self, app_id: &AppId) {
        self.slots().retain(|_, file| &file.app_id != app_id);
    }

    fn content(&self, app_id: &AppId, sha256: &str) -> Option<Arc<Vec<u8>>> {
        self.slots()
            .values()
            .find(|file| &file.app_id == app_id && file.sha256.as_deref() == Some(sha256))
            .map(|file| file.bytes.clone())
    }

    /// The backend's input with the held file added. Only the app that handed
    /// the file over can name it, and only its own backend receives it.
    pub(crate) fn bind(
        &self,
        provider: &AppId,
        input: &JsonObject,
        context: &InvocationContext,
    ) -> Result<JsonObject, HandlerFailure> {
        if &context.invoked_by != provider {
            return Err(HandlerFailure(
                "Only this app's own page can hand it a file.".into(),
            ));
        }
        let named = input.get("file").and_then(Value::as_str).unwrap_or("");
        let bytes = self.content(&context.invoked_by, named).ok_or_else(|| {
            HandlerFailure(
                "Kestral no longer has this file (files are kept for 10 minutes while the page is open). Choose it again."
                    .into(),
            )
        })?;
        let mut bound = input.clone();
        bound.insert(
            "_kestral".into(),
            json!({"file": {
                "sha256": named,
                "size_bytes": bytes.len(),
                "content_base64": STANDARD.encode(bytes.as_slice()),
            }}),
        );
        Ok(bound)
    }
}

pub(crate) fn enabled(schema: &JsonObject) -> bool {
    schema.get(MARKER) == Some(&Value::Bool(true))
}

/// Why a package may not declare this input, if it asks for a file.
pub(crate) fn declaration_error(declaration: &CapabilityDeclaration) -> Option<String> {
    let schema = &declaration.input_schema;
    if !schema.contains_key(MARKER) {
        return None;
    }
    // Only these actions get the confirmation that names the file and its size.
    if !matches!(
        declaration.effect,
        CapabilityEffect::ReadOnly | CapabilityEffect::LocalWrite
    ) {
        return Some(format!(
            "'{MARKER}' needs the effect 'read-only' or 'local-write'"
        ));
    }
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|names| names.contains(&json!("file")));
    let text = schema
        .get("properties")
        .and_then(|properties| properties.get("file"))
        .and_then(|file| file.get("type"))
        == Some(&json!("string"));
    (!enabled(schema) || !required || !text).then(|| {
        format!("'{MARKER}' must be true and needs a required string property named 'file'")
    })
}

/// The File Broker call that reads one registered file completely.
pub(crate) fn read_intent(request: &SurfaceFileRequest) -> ActionIntent {
    let input = json!({
        "resource_id": request.resource_id,
        "relative_path": request.relative_path,
        "limit_bytes": request.max_bytes.clamp(1, MAX_WHOLE_FILE_BYTES as u64),
    });
    ActionIntent {
        capability: CapabilityRef {
            provider: file_broker_app_id(),
            capability: app_host_kernel::ids::CapabilityName::new(
                FileResourceGrantOperation::Read.capability_name(),
            ),
        },
        input: input.as_object().cloned().expect("object literal"),
        data_scope: DataScope::Resources {
            resource_ids: vec![request.resource_id.clone()],
        },
        goal: request.goal.clone(),
    }
}

/// Keep the content of a completed read for its surface and take it out of the
/// result, which is what the surface receives. A cut file is not kept.
pub(crate) fn keep_read(
    files: &SurfaceFiles,
    kernel: &Mutex<Kernel>,
    binding: &SurfaceBinding,
    mut outcome: SurfaceActionOutcome,
) -> Result<SurfaceActionOutcome, String> {
    let InvocationResult::Completed { result, .. } = &mut outcome.result else {
        return Ok(outcome);
    };
    let read = result
        .as_object_mut()
        .ok_or("The file could not be read.")?;
    let content = match read.remove("content_base64") {
        Some(Value::String(content)) => STANDARD.decode(content).map_err(|e| e.to_string())?,
        _ => return Err("The file could not be read.".into()),
    };
    if read.get("truncated") == Some(&Value::Bool(false)) {
        files.hold(binding, content)?;
        // The page may have been closed while the owner was asked.
        release_if_closed(files, kernel, binding)?;
    }
    Ok(outcome)
}

/// Checked after the content is held: a page that closes later releases it.
pub(crate) fn release_if_closed(
    files: &SurfaceFiles,
    kernel: &Mutex<Kernel>,
    binding: &SurfaceBinding,
) -> Result<(), String> {
    let open = kernel
        .lock()
        .map_err(|_| "kernel lock poisoned".to_string())?
        .require_open_surface(binding)
        .map_err(|error| error.to_string());
    if open.is_err() {
        files.release(binding);
    }
    open
}

/// The registered files and folders this app may already use, named as the
/// owner named them. Others are not mentioned, not even by number.
pub(crate) fn resources_for(
    kernel: &Kernel,
    registry: &FileResourceRegistryService,
    app_id: &AppId,
) -> Vec<SurfaceFileResource> {
    let active = kernel
        .grant_statuses_for(app_id)
        .into_iter()
        .filter(|view| view.status == GrantStatus::Active)
        .map(|view| view.grant)
        .collect::<Vec<_>>();
    registry.resources_granted_by(&active)
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests;
