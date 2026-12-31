//! Documents the owner attaches to a Chat message.
//!
//! Chat reads no document itself. It hands the file in parts to an installed
//! app that offers `document.add`, which extracts and keeps the text. Every
//! reply asks that app for the passages that matter (see
//! `chat_runtime::documents`). Kestral stores the file itself, so that an app
//! that takes attached files can work with it (see `app_files`).
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use app_host_kernel::ids::{AppId, GrantId};
use app_host_kernel::invocation::{HandlerFailure, InvocationContext};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::services::router::AppDataChangeKind;
use app_host_kernel::JsonObject;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::chat_runtime::app_call::{silent_namespaces, Answered, AppCall};
use crate::chat_runtime::ChatHost;
use crate::chat_store::{ChatAttachment, ChatDocumentGap, ChatDocumentPassage, ChatThread};
use crate::kernel_access::with_kernel_blocking;
use crate::memory_contract::{self, DOCUMENT_ADD, DOCUMENT_EXCERPTS, DOCUMENT_REMOVE};

pub(crate) const MAX_DOCUMENT_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_MESSAGE_DOCUMENTS: usize = 8;
/// As much as fits into one message to an app's backend.
const MAX_CALL_BYTES: usize = 6 * 1024 * 1024;
const MAX_PART_BYTES: usize = 512 * 1024;
/// Files in memory at once, over all chats.
const MAX_UPLOADS: usize = 4;
const KEPT_FOR: Duration = Duration::from_secs(10 * 60);
const STEP_TIME: Duration = Duration::from_secs(90);
/// An app reads a long document in steps. More than this is a mistake.
const MAX_STEPS: usize = 2_000;
const INTERRUPTED: &str = "The upload was interrupted. Attach the document again.";
const MAX_PREVIEW: usize = 3;
const MAX_GAPS: usize = 50;
/// What an app that reads documents is asked to read.
const FORMATS: [&str; 6] = ["pdf", "docx", "xlsx", "csv", "md", "txt"];
/// Data that only an app that takes attached files can use.
const DATA_FORMATS: [&str; 5] = ["json", "tsv", "ods", "xls", "xml"];

/// One part of a document. The part at offset 0 starts the upload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ChatDocumentPart {
    pub(crate) name: String,
    pub(crate) offset_bytes: usize,
    pub(crate) total_bytes: usize,
    pub(crate) content_base64: String,
}

/// How far the app is, in its own unit, for example pages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatDocumentProgress {
    pub(crate) done: u64,
    pub(crate) total: u64,
    pub(crate) unit: String,
}

/// The installed app that works with a file attached to this chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatDocumentApp {
    pub(crate) app_id: String,
    pub(crate) name: String,
    /// Whether this chat may use it without being asked.
    pub(crate) allowed: bool,
}

/// What an app answers to one step of `document.add`.
#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
enum Step {
    Reading {
        done: u64,
        total: u64,
        unit: String,
    },
    Ready {
        size: u64,
        unit: String,
        #[serde(default)]
        preview: Vec<ChatDocumentPassage>,
        #[serde(default)]
        unread: Vec<ChatDocumentGap>,
        #[serde(default)]
        unread_omitted: u64,
    },
}

struct Upload {
    thread_id: String,
    name: String,
    total: usize,
    bytes: Arc<Vec<u8>>,
    sha256: Option<String>,
    /// Who may call and who receives the content, once reading has started.
    parties: Option<(AppId, AppId)>,
    progress: Option<ChatDocumentProgress>,
    cancelled: Arc<AtomicBool>,
    touched: Instant,
}

#[derive(Default)]
pub(crate) struct DocumentUploads(Mutex<BTreeMap<String, Upload>>);

impl DocumentUploads {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Upload>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn append(
        &self,
        thread_id: &str,
        upload_id: &str,
        part: &ChatDocumentPart,
        now: Instant,
    ) -> Result<usize, String> {
        if upload_id.is_empty() || upload_id.len() > 128 {
            return Err("invalid upload id".into());
        }
        format(&part.name)?;
        if part.total_bytes == 0 {
            return Err("This document is empty.".into());
        }
        if part.total_bytes > MAX_DOCUMENT_BYTES {
            return Err(format!(
                "This document is too large. Kestral accepts documents up to {} MB.",
                MAX_DOCUMENT_BYTES / (1024 * 1024)
            ));
        }
        let content = STANDARD
            .decode(&part.content_base64)
            .map_err(|_| "The document part is not valid base64.".to_string())?;
        if content.is_empty() || content.len() > MAX_PART_BYTES {
            return Err("A document part must hold 1 byte to 512 KiB.".into());
        }
        let mut uploads = self.lock();
        uploads.retain(|_, upload| {
            upload.parties.is_some() || now.saturating_duration_since(upload.touched) < KEPT_FOR
        });
        if part.offset_bytes == 0 {
            if uploads.len() >= MAX_UPLOADS {
                return Err(
                    "Other documents are still being read. Try again when they are done.".into(),
                );
            }
            uploads.insert(
                upload_id.into(),
                Upload {
                    thread_id: thread_id.into(),
                    name: part.name.clone(),
                    total: part.total_bytes,
                    bytes: Arc::default(),
                    sha256: None,
                    parties: None,
                    progress: None,
                    cancelled: Arc::default(),
                    touched: now,
                },
            );
        }
        let Some(upload) = uploads.get_mut(upload_id).filter(|upload| {
            upload.thread_id == thread_id
                && upload.parties.is_none()
                && upload.total == part.total_bytes
                && upload.bytes.len() == part.offset_bytes
                && content.len() <= part.total_bytes - part.offset_bytes
        }) else {
            uploads.remove(upload_id);
            return Err(INTERRUPTED.into());
        };
        Arc::make_mut(&mut upload.bytes).extend_from_slice(&content);
        upload.touched = now;
        if upload.bytes.len() == upload.total {
            upload.sha256 = Some(format!("{:x}", Sha256::digest(upload.bytes.as_slice())));
        }
        Ok(upload.bytes.len())
    }

    /// Start reading a complete upload for `holder` with `app`.
    fn begin(
        &self,
        thread_id: &str,
        upload_id: &str,
        holder: &AppId,
        app: &AppId,
    ) -> Result<Arc<AtomicBool>, String> {
        let mut uploads = self.lock();
        let upload = uploads
            .get_mut(upload_id)
            .filter(|upload| upload.thread_id == thread_id && upload.parties.is_none())
            .ok_or(INTERRUPTED)?;
        upload.parties = Some((holder.clone(), app.clone()));
        Ok(upload.cancelled.clone())
    }

    /// The name, content and SHA-256 of a complete upload.
    fn complete(
        &self,
        thread_id: &str,
        upload_id: &str,
    ) -> Result<(String, Arc<Vec<u8>>, String), String> {
        let uploads = self.lock();
        let upload = uploads
            .get(upload_id)
            .filter(|upload| upload.thread_id == thread_id && upload.parties.is_none())
            .ok_or(INTERRUPTED)?;
        let sha256 = upload.sha256.clone();
        Ok((
            upload.name.clone(),
            upload.bytes.clone(),
            sha256.ok_or("The document is not complete.")?,
        ))
    }

    fn report(&self, upload_id: &str, progress: ChatDocumentProgress) {
        if let Some(upload) = self.lock().get_mut(upload_id) {
            upload.progress = Some(progress);
        }
    }

    pub(crate) fn progress(&self, upload_id: &str) -> Option<ChatDocumentProgress> {
        self.lock().get(upload_id)?.progress.clone()
    }

    /// Stop an upload, or the reading of one, at the next step.
    pub(crate) fn cancel(&self, upload_id: &str) {
        let mut uploads = self.lock();
        let Some(upload) = uploads.get(upload_id) else {
            return;
        };
        upload.cancelled.store(true, Ordering::Release);
        if upload.parties.is_none() {
            uploads.remove(upload_id);
        }
    }

    /// Add the next part of the file to a `document.add` call. Only the app
    /// that reads this document receives it, and the Run records its SHA-256.
    pub(crate) fn bind(
        &self,
        provider: &AppId,
        input: &JsonObject,
        context: &InvocationContext,
        bound: &mut JsonObject,
    ) -> Result<(), HandlerFailure> {
        let text = |name: &str| input.get(name).and_then(serde_json::Value::as_str);
        let offset = input
            .get("offset_bytes")
            .and_then(serde_json::Value::as_u64)
            .and_then(|offset| usize::try_from(offset).ok())
            .ok_or_else(|| HandlerFailure("Invalid document request".into()))?;
        let bytes = self
            .lock()
            .get(text("document_id").unwrap_or(""))
            .filter(|upload| {
                upload.parties.as_ref() == Some(&(context.invoked_by.clone(), provider.clone()))
                    && upload.sha256.as_deref() == text("file")
            })
            .map(|upload| upload.bytes.clone())
            .filter(|bytes| offset <= bytes.len())
            .ok_or_else(|| HandlerFailure("Only Chat can hand over this document.".into()))?;
        let part = &bytes[offset..bytes.len().min(offset + MAX_CALL_BYTES)];
        bound
            .get_mut("_kestral")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(|| HandlerFailure("Invalid document request".into()))?
            .insert(
                "file".into(),
                json!({"size_bytes": bytes.len(), "content_base64": STANDARD.encode(part)}),
            );
        Ok(())
    }
}

/// Forgets the file however reading ends.
struct Reading<'a>(&'a DocumentUploads, &'a str);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.lock().remove(self.1);
    }
}

/// The format an app is told. The app checks the content itself.
fn format(name: &str) -> Result<&'static str, String> {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    let extension = extension.unwrap_or("").to_ascii_lowercase();
    let extension = if extension == "markdown" {
        "md"
    } else {
        &extension
    };
    FORMATS
        .into_iter()
        .chain(DATA_FORMATS)
        .find(|format| *format == extension)
        .ok_or_else(|| {
            "Kestral accepts images, PDF, DOCX, Markdown and text files, spreadsheets, and CSV, TSV, JSON and XML data."
                .into()
        })
}

pub(crate) struct DocumentReader {
    pub(crate) app_id: AppId,
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) content_hash: String,
    /// Where `holder` may keep and search documents without a prompt.
    pub(crate) namespace: Option<(String, GrantId)>,
}

/// The installed apps that can read documents, those `holder` may use first.
pub(crate) fn readers(kernel: &Kernel, holder: &AppId) -> Vec<DocumentReader> {
    let mut readers: Vec<_> = kernel
        .installed_apps()
        .filter(|app| {
            [DOCUMENT_ADD, DOCUMENT_EXCERPTS, DOCUMENT_REMOVE]
                .iter()
                .all(|name| {
                    app.manifest.capabilities.iter().any(|declaration| {
                        declaration.name.as_str() == *name
                            && memory_contract::enabled(&declaration.input_schema)
                    })
                })
        })
        .map(|app| {
            let app_id = &app.manifest.app_id;
            let search = silent_namespaces(kernel, holder, app_id, DOCUMENT_EXCERPTS);
            let namespace = silent_namespaces(kernel, holder, app_id, DOCUMENT_ADD)
                .into_iter()
                .find_map(|(name, _)| search.iter().find(|(known, _)| *known == name).cloned());
            DocumentReader {
                app_id: app_id.clone(),
                name: app.manifest.display_name.clone(),
                version: app.manifest.version.clone(),
                content_hash: app.content_hash.clone(),
                namespace,
            }
        })
        .collect();
    readers.sort_by_key(|reader| reader.namespace.is_none());
    readers
}

/// Chat, or the identity a thread belongs to.
fn holder(host: &ChatHost, thread_id: &str) -> Result<AppId, String> {
    Ok(match host.store()?.get_thread(thread_id)?.identity_id {
        Some(id) => crate::identities::identity_app_id(&id),
        None => crate::chat_app::chat_app_id(),
    })
}

/// Who works with a file of one format when it is attached to a message.
enum Taker {
    /// Reads it, so that its text is part of the chat.
    Reader(DocumentReader),
    /// Nobody reads it. This app can work with it when the model calls it.
    Tool(AppId, String),
}

/// A document is read if possible. Otherwise an app that takes attached files
/// can use it, and without one there is no point in attaching it.
fn taker(kernel: &Kernel, holder: &AppId, format: &str) -> Option<Taker> {
    let reader = FORMATS
        .contains(&format)
        .then(|| readers(kernel, holder).into_iter().next())
        .flatten();
    if reader
        .as_ref()
        .is_some_and(|reader| reader.namespace.is_some())
    {
        return reader.map(Taker::Reader);
    }
    crate::app_files::tools(kernel, holder)
        .into_iter()
        .next()
        .map(|(app_id, name)| Taker::Tool(app_id, name))
        .or(reader.map(Taker::Reader))
}

/// The app a file with this name would go to.
pub(crate) async fn app_for(
    host: &Arc<ChatHost>,
    thread_id: &str,
    name: &str,
) -> Result<Option<ChatDocumentApp>, String> {
    let holder = holder(host, thread_id)?;
    let format = format(name)?;
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        Ok(taker(kernel, &holder, format).map(|taker| match taker {
            Taker::Reader(reader) => ChatDocumentApp {
                app_id: reader.app_id.to_string(),
                name: reader.name,
                allowed: reader.namespace.is_some(),
            },
            Taker::Tool(app_id, name) => ChatDocumentApp {
                app_id: app_id.to_string(),
                name,
                allowed: true,
            },
        }))
    })
    .await
}

/// Store the file and add it to the thread's draft.
async fn attach(
    host: &Arc<ChatHost>,
    thread_id: &str,
    bytes: Arc<Vec<u8>>,
    attachment: ChatAttachment,
) -> Result<ChatThread, String> {
    let (host, thread_id) = (host.clone(), thread_id.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        host.files.keep(&bytes, |_| {
            host.store()?.update_draft_attachments(&thread_id, |draft| {
                crate::chat_attachments::add_to_draft(draft, attachment)
            })
        })
    })
    .await
    .map_err(|error| format!("attachment task failed: {error}"))?
}

pub(crate) fn put_part(
    host: &ChatHost,
    thread_id: &str,
    upload_id: &str,
    part: &ChatDocumentPart,
) -> Result<usize, String> {
    host.store()?.get_thread(thread_id)?;
    host.app_files
        .documents
        .append(thread_id, upload_id, part, Instant::now())
}

/// Let an app read a complete upload and add it to the thread's draft.
pub(crate) async fn add(
    host: &Arc<ChatHost>,
    thread_id: String,
    upload_id: String,
) -> Result<ChatThread, String> {
    let uploads = &host.app_files.documents;
    let _reading = Reading(uploads, &upload_id);
    let holder = holder(host, &thread_id)?;
    let (name, bytes, sha256) = uploads.complete(&thread_id, &upload_id)?;
    let total = bytes.len();
    let format = format(&name)?;
    let taker = with_kernel_blocking(host.kernel.clone(), {
        let holder = holder.clone();
        move |kernel| Ok(taker(kernel, &holder, format))
    })
    .await?
    .ok_or("No installed app can use this file. Install one under Apps, for example Documents.")?;
    let reader = match taker {
        Taker::Reader(reader) => reader,
        Taker::Tool(_, app_name) => {
            if total > crate::app_files::MAX_ATTACHED_BYTES {
                return Err(format!(
                    "This file is too large for {app_name}, which can use files up to {} MB.",
                    crate::app_files::MAX_ATTACHED_BYTES / (1024 * 1024)
                ));
            }
            let file = ChatAttachment::File {
                sha256,
                name: crate::chat_attachments::display_name(&name),
                byte_length: total as u64,
            };
            let thread = attach(host, &thread_id, bytes, file).await?;
            published(host, &thread).await;
            return Ok(thread);
        }
    };
    let Some((namespace, _)) = &reader.namespace else {
        return Err(format!(
            "{} has no permission to read documents for this chat. Grant it under Settings → Permissions.",
            reader.name
        ));
    };
    let cancelled = uploads.begin(&thread_id, &upload_id, &holder, &reader.app_id)?;
    let mut offset = 0;
    let mut last = ChatDocumentProgress::default();
    let mut idle = 0;
    let result = 'reading: {
        for _ in 0..MAX_STEPS {
            let mut input = JsonObject::new();
            input.insert("namespace".into(), json!(namespace));
            input.insert("document_id".into(), json!(upload_id));
            input.insert("name".into(), json!(name));
            input.insert("format".into(), json!(format));
            input.insert("file".into(), json!(sha256));
            input.insert("offset_bytes".into(), json!(offset));
            let (_, answer) = AppCall {
                thread_id: &thread_id,
                holder: &holder,
                app_id: &reader.app_id,
                capability: DOCUMENT_ADD,
                reason: "document attached to a message",
                goal: &format!("Read {name}"),
                time_left: STEP_TIME,
                cancelled: &cancelled,
            }
            .run(host, input)
            .await;
            if cancelled.load(Ordering::Acquire) {
                break 'reading Err("Reading this document was cancelled.".into());
            }
            let step = match answer {
                Answered::Completed(value) => serde_json::from_value(value).map_err(|_| {
                    format!("{} answered in a form Kestral does not know.", reader.name)
                }),
                Answered::TimedOut => Err(format!("{} did not answer in time.", reader.name)),
                Answered::NotAllowed => {
                    Err(format!("{} was not permitted to read it.", reader.name))
                }
                Answered::Failed(reason) => Err(reason),
            };
            let progress = match step {
                Err(error) => break 'reading Err(error),
                Ok(Step::Ready {
                    size,
                    unit,
                    mut preview,
                    mut unread,
                    unread_omitted,
                }) => {
                    let omitted = unread.len().saturating_sub(MAX_GAPS) as u64;
                    preview.truncate(MAX_PREVIEW);
                    unread.truncate(MAX_GAPS);
                    break 'reading Ok(ChatAttachment::Document {
                        sha256: sha256.clone(),
                        name: crate::chat_attachments::display_name(&name),
                        byte_length: total as u64,
                        app_id: reader.app_id.to_string(),
                        app_name: reader.name.clone(),
                        document_id: upload_id.clone(),
                        size,
                        unit: clip(&unit, 40),
                        preview: preview
                            .into_iter()
                            .map(ChatDocumentPassage::clipped)
                            .collect(),
                        unread: unread.into_iter().map(ChatDocumentGap::clipped).collect(),
                        unread_omitted: unread_omitted + omitted,
                    });
                }
                Ok(Step::Reading { done, total, unit }) => ChatDocumentProgress {
                    done: done.min(total),
                    total,
                    unit: clip(&unit, 40),
                },
            };
            // Three steps without progress are a hanging app, not a long file.
            let next = (offset + MAX_CALL_BYTES).min(total);
            idle = if progress == last && next == offset {
                idle + 1
            } else {
                0
            };
            if idle == 3 {
                break 'reading Err(format!("{} made no progress.", reader.name));
            }
            offset = next;
            last = progress.clone();
            uploads.report(&upload_id, progress);
        }
        Err(format!("{} needed too many steps.", reader.name))
    };
    let stored = match result {
        Ok(attachment) => attach(host, &thread_id, bytes, attachment).await,
        Err(error) => Err(error),
    };
    match stored {
        Ok(thread) => {
            let attached = thread.draft_attachments.iter().any(|attachment| {
                matches!(attachment, ChatAttachment::Document { document_id, .. } if *document_id == upload_id)
            });
            if !attached {
                // The same file was attached before; that copy stays.
                forget(host, holder, reader.app_id, upload_id.clone()).await;
            }
            published(host, &thread).await;
            Ok(thread)
        }
        Err(error) => {
            forget(host, holder, reader.app_id, upload_id.clone()).await;
            Err(error)
        }
    }
}

async fn published(host: &Arc<ChatHost>, thread: &ChatThread) {
    crate::chat_threads::publish_chat_thread_change(
        host,
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
}

/// Ask the app to delete what it kept of documents no message shows any more.
/// It may be disabled or removed; its own list can delete them later.
pub(crate) async fn forget_unused(
    host: &Arc<ChatHost>,
    holder_of: &str,
    removed: Vec<ChatAttachment>,
) {
    let holder = AppId::new(holder_of);
    for attachment in removed {
        let ChatAttachment::Document {
            app_id,
            document_id,
            ..
        } = attachment
        else {
            continue;
        };
        let used = host
            .store()
            .map(|store| store.shows_document(&document_id))
            .unwrap_or(true);
        if !used {
            forget(host, holder.clone(), AppId::new(app_id), document_id).await;
        }
    }
}

pub(crate) fn holder_id(host: &ChatHost, thread_id: &str) -> Result<String, String> {
    Ok(holder(host, thread_id)?.to_string())
}

async fn forget(host: &Arc<ChatHost>, holder: AppId, app_id: AppId, document_id: String) {
    let namespace = with_kernel_blocking(host.kernel.clone(), {
        let (holder, app_id) = (holder.clone(), app_id.clone());
        move |kernel| Ok(silent_namespaces(kernel, &holder, &app_id, DOCUMENT_REMOVE))
    })
    .await
    .unwrap_or_default();
    let Some((namespace, _)) = namespace.into_iter().next() else {
        return;
    };
    let mut input = JsonObject::new();
    input.insert("namespace".into(), json!(namespace));
    input.insert("document_id".into(), json!(document_id));
    let (_, answer) = AppCall {
        thread_id: "",
        holder: &holder,
        app_id: &app_id,
        capability: DOCUMENT_REMOVE,
        reason: "attached document removed",
        goal: "Delete the text of a removed document",
        time_left: Duration::from_secs(20),
        cancelled: &AtomicBool::new(false),
    }
    .run(host, input)
    .await;
    if !matches!(answer, Answered::Completed(_)) {
        eprintln!("a removed document may still be stored by {app_id}: {answer:?}");
    }
}

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[cfg(test)]
mod tests;
