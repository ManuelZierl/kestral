//! Files between Chat, an app's backend and the artifacts it creates.
//!
//! A capability that carries [`ATTACHED`] in its input schema can work with
//! the files attached to the chat it is called from. The caller names them in
//! `files`; the host adds their content in `_kestral.files`, for the backend
//! only. A capability that carries [`CREATED`] returns files in its result. The
//! host stores each file once and keeps only its name, type, size and SHA-256
//! in the artifact and in the result, so neither a model nor the kernel's
//! records carry the bytes.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use app_host_kernel::ids::{AppId, RunId};
use app_host_kernel::invocation::{HandlerFailure, InvocationContext};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::artifact::Artifact;
use app_host_kernel::primitives::capability::{CapabilityDeclaration, CapabilityRef};
use app_host_kernel::primitives::grant::GrantStatus;
use app_host_kernel::JsonObject;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chat_store::{ChatAttachment, ChatMessageRole, ChatStore};
use crate::stored_files::StoredFiles;

const ATTACHED: &str = "x-kestral-attached-files-v1";
const CREATED: &str = "x-kestral-file-output-v1";
/// The property Chat fills with the ID of the chat, see `tool_mapping`.
const THREAD: &str = "chat_thread_id";
/// As much as fits into one message to an app's backend.
pub(crate) const MAX_ATTACHED_BYTES: usize = 6 * 1024 * 1024;
const MAX_ATTACHED_FILES: usize = 20;
const MAX_CREATED_FILES: usize = 20;
const MAX_NAME_CHARS: usize = 120;

#[derive(Default)]
pub(crate) struct AppFiles {
    host: OnceLock<HostFiles>,
    /// Stored by a run whose artifact is not committed yet.
    arriving: Mutex<Vec<(RunId, String)>>,
}

struct HostFiles {
    chats: Arc<Mutex<ChatStore>>,
    attached: StoredFiles,
    created: StoredFiles,
}

#[derive(Deserialize)]
struct Output {
    files: Vec<OutputFile>,
    /// What the app wants kept with the files, for example a program. It is
    /// part of the artifact and not of the answer to the caller.
    #[serde(default)]
    record: Option<Value>,
    #[serde(flatten)]
    answer: JsonObject,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputFile {
    name: String,
    mime_type: String,
    content_base64: String,
}

/// What a committed artifact says about one file.
#[derive(Deserialize)]
struct CreatedFile {
    name: String,
    mime_type: String,
    sha256: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArtifactFileContent {
    pub(crate) name: String,
    pub(crate) mime_type: String,
    pub(crate) content_base64: String,
}

pub(crate) struct Created {
    pub(crate) title: Option<String>,
    pub(crate) result: Value,
    pub(crate) content: Value,
}

fn marked(schema: &JsonObject, marker: &str) -> bool {
    schema.get(marker) == Some(&Value::Bool(true))
}

pub(crate) fn takes_attached(schema: &JsonObject) -> bool {
    marked(schema, ATTACHED)
}

pub(crate) fn creates_files(schema: &JsonObject) -> bool {
    marked(schema, CREATED)
}

/// Why a declaration that uses these contracts cannot work, if it cannot.
pub(crate) fn declaration_error(
    declaration: &CapabilityDeclaration,
    has_artifact_type: bool,
) -> Option<String> {
    let schema = &declaration.input_schema;
    if creates_files(schema) && !has_artifact_type {
        return Some(format!("'{CREATED}' needs an artifact type for the files"));
    }
    if takes_attached(schema) {
        let property = |name: &str, field: &str| {
            schema
                .get("properties")
                .and_then(|properties| properties.get(name))
                .and_then(|property| property.get(field))
                .and_then(Value::as_str)
        };
        let host_input = property(THREAD, crate::tool_mapping::HOST_INPUT_ANNOTATION);
        if property("files", "type") != Some("array")
            || host_input != Some(crate::tool_mapping::CURRENT_CHAT_THREAD_ID)
        {
            return Some(format!(
                "'{ATTACHED}' needs an array 'files' and a host-bound '{THREAD}'"
            ));
        }
    }
    None
}

/// The apps `holder` may hand attached files to.
pub(crate) fn tools(kernel: &Kernel, holder: &AppId) -> Vec<(AppId, String)> {
    let grants = kernel.grant_statuses_for(holder);
    kernel
        .installed_apps()
        .filter(|app| {
            app.manifest.capabilities.iter().any(|declaration| {
                takes_attached(&declaration.input_schema)
                    && grants.iter().any(|status| {
                        status.status == GrantStatus::Active
                            && status.grant.scope.covers(&CapabilityRef {
                                provider: app.manifest.app_id.clone(),
                                capability: declaration.name.clone(),
                            })
                    })
            })
        })
        .map(|app| {
            (
                app.manifest.app_id.clone(),
                app.manifest.display_name.clone(),
            )
        })
        .collect()
}

fn failure(message: impl Into<String>) -> HandlerFailure {
    HandlerFailure(message.into())
}

fn file_name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !name.starts_with('.')
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(|character| {
            character.is_control()
                || r#"/\:*?"<>|"#.contains(character)
                || matches!(character, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
}

fn mime_type_is_valid(mime_type: &str) -> bool {
    mime_type.len() <= 100
        && mime_type.split('/').count() == 2
        && mime_type.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
        })
}

impl AppFiles {
    pub(crate) fn connect(
        &self,
        chats: Arc<Mutex<ChatStore>>,
        attached: StoredFiles,
        created: StoredFiles,
    ) {
        let _ = self.host.set(HostFiles {
            chats,
            attached,
            created,
        });
    }

    fn host(&self) -> Result<&HostFiles, String> {
        self.host
            .get()
            .ok_or_else(|| "file storage is unavailable".into())
    }

    fn arriving(&self) -> std::sync::MutexGuard<'_, Vec<(RunId, String)>> {
        self.arriving.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The backend's input with the named files added. Only the owner of the
    /// chat, which is Chat or an identity, can hand over what is attached to it.
    pub(crate) fn bind(
        &self,
        input: &JsonObject,
        context: &InvocationContext,
    ) -> Result<JsonObject, HandlerFailure> {
        let mut bound = input.clone();
        let thread_id = bound.remove(THREAD);
        let names = input.get("files").and_then(Value::as_array);
        let Some(names) = names.filter(|names| !names.is_empty()) else {
            return Ok(bound);
        };
        let thread_id = thread_id
            .as_ref()
            .and_then(Value::as_str)
            .ok_or_else(|| failure("Files can only be used from the chat they are attached to."))?;
        if names.len() > MAX_ATTACHED_FILES {
            return Err(failure(format!(
                "At most {MAX_ATTACHED_FILES} attached files can be used at once."
            )));
        }
        let host = self.host().map_err(HandlerFailure)?;
        let attached = self
            .attached_to(thread_id, &context.invoked_by)
            .map_err(HandlerFailure)?;
        let mut total = 0;
        let mut files = Vec::new();
        for name in names {
            let name = name.as_str().unwrap_or("");
            let sha256 = attached.get(name).ok_or_else(|| {
                let known: Vec<_> = attached.keys().map(String::as_str).collect();
                failure(if known.is_empty() {
                    format!("There is no file \"{name}\". No file is attached to this chat.")
                } else {
                    format!(
                        "There is no file \"{name}\". Attached to this chat: {}",
                        known.join(", ")
                    )
                })
            })?;
            let bytes = host
                .attached
                .read(sha256)
                .map_err(|error| failure(format!("{name}: {error}")))?;
            total += bytes.len();
            if total > MAX_ATTACHED_BYTES {
                return Err(failure(format!(
                    "The files are too large. An app can work with up to {} MB at once.",
                    MAX_ATTACHED_BYTES / (1024 * 1024)
                )));
            }
            files.push(json!({
                "name": name,
                "size_bytes": bytes.len(),
                "content_base64": STANDARD.encode(bytes),
            }));
        }
        bound.insert("_kestral".into(), json!({ "files": files }));
        Ok(bound)
    }

    /// The files of a chat's messages. The newest of two equal names wins.
    fn attached_to(
        &self,
        thread_id: &str,
        caller: &AppId,
    ) -> Result<BTreeMap<String, String>, String> {
        let thread = self
            .host()?
            .chats
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?
            .get_thread(thread_id)?;
        let holder = match &thread.identity_id {
            Some(id) => crate::identities::identity_app_id(id),
            None => crate::chat_app::chat_app_id(),
        };
        if caller != &holder {
            return Err("Only this chat can hand over the files attached to it.".into());
        }
        Ok(thread
            .messages()
            .iter()
            .filter(|message| message.role == ChatMessageRole::User)
            .flat_map(|message| &message.attachments)
            .map(|attachment: &ChatAttachment| {
                (attachment.name().into(), attachment.sha256().into())
            })
            .collect())
    }

    /// Store the files of a result and describe them.
    pub(crate) fn keep(
        &self,
        result: Value,
        context: &InvocationContext,
    ) -> Result<Created, HandlerFailure> {
        let output: Output = serde_json::from_value(result)
            .map_err(|_| failure("The app answered in a form Kestral does not know."))?;
        if output.files.len() > MAX_CREATED_FILES {
            return Err(failure(format!(
                "The app created more than {MAX_CREATED_FILES} files."
            )));
        }
        let host = self.host().map_err(HandlerFailure)?;
        let mut names = BTreeSet::new();
        let mut contents = Vec::new();
        for file in &output.files {
            if !file_name_is_valid(&file.name) || !names.insert(file.name.to_lowercase()) {
                return Err(failure("The app created a file with an unusable name."));
            }
            if !mime_type_is_valid(&file.mime_type) {
                return Err(failure(format!("{} has an invalid type.", file.name)));
            }
            contents.push(
                STANDARD
                    .decode(&file.content_base64)
                    .map_err(|_| failure(format!("{} is not valid base64.", file.name)))?,
            );
        }
        let mut described = Vec::new();
        let mut kept = Vec::new();
        for (file, bytes) in output.files.iter().zip(&contents) {
            let sha256 = host
                .created
                .keep(bytes, |sha256| {
                    self.arriving()
                        .push((context.run_id.clone(), sha256.into()));
                    Ok(sha256.to_owned())
                })
                .map_err(HandlerFailure)?;
            let mut entry = json!({
                "name": file.name, "mime_type": file.mime_type, "size_bytes": bytes.len(),
            });
            described.push(entry.clone());
            entry["sha256"] = sha256.into();
            kept.push(entry);
        }
        let mut content = output.answer.clone();
        content.insert("files".into(), kept.into());
        if let Some(record) = output.record {
            content.insert("record".into(), record);
        }
        let mut answer = output.answer;
        answer.insert("files".into(), described.into());
        let names: Vec<_> = output.files.into_iter().map(|file| file.name).collect();
        Ok(Created {
            title: (!names.is_empty()).then(|| names.join(", ").chars().take(200).collect()),
            result: Value::Object(answer),
            content: Value::Object(content),
        })
    }

    /// Delete the files no artifact describes any more. The caller holds the
    /// kernel, so no artifact can appear meanwhile.
    pub(crate) fn collect(&self, kernel: &Kernel) -> Result<(), String> {
        self.host()?.created.collect(|| {
            let mut arriving = self.arriving();
            arriving.retain(|(run_id, _)| {
                kernel
                    .run_view(run_id)
                    .is_ok_and(|run| run.terminal_state.is_none())
            });
            Ok(kernel
                .artifacts()
                .flat_map(created_files)
                .map(|file| file.sha256)
                .chain(arriving.iter().map(|(_, sha256)| sha256.clone()))
                .collect())
        })
    }

    pub(crate) fn read(
        &self,
        artifact: &Artifact,
        sha256: &str,
    ) -> Result<ArtifactFileContent, String> {
        let file = created_files(artifact)
            .find(|file| file.sha256 == sha256)
            .ok_or("This artifact has no such file.")?;
        Ok(ArtifactFileContent {
            content_base64: STANDARD.encode(self.host()?.created.read(sha256)?),
            name: file.name,
            mime_type: file.mime_type,
        })
    }
}

fn created_files(artifact: &Artifact) -> impl Iterator<Item = CreatedFile> + '_ {
    artifact
        .content
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|file| CreatedFile::deserialize(file).ok())
}

#[cfg(test)]
mod tests;
