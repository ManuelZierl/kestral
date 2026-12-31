//! Chats taken over from other assistants.
//!
//! The page reads the export file on the owner's device and sends only the
//! conversations the owner chose, in the shape below. They become ordinary
//! threads in one write to the chat store. Nothing in them is run, sent to a
//! model or turned into a permission.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use app_host_kernel::ids::ResourceId;
use app_host_kernel::services::router::AppDataChangeKind;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::chat_runtime::ChatHost;
use crate::chat_store::{
    ChatImportOmissions, ChatImportOrigin, ChatImportSource, ChatMessage, ChatMessageOrigin,
    ChatMessageRole, ChatMessageStatus, ChatStore, ChatThread,
};
use crate::kernel_access::with_kernel_blocking;
use crate::{chat_app, identities};

/// Every change writes all chats, so their size has a limit.
const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;
const MAX_PART_BYTES: usize = 512 * 1024;
const MAX_TITLE_CHARS: usize = 200;
const MAX_NAME_CHARS: usize = 255;
const MAX_ATTACHMENTS: usize = 100;
/// Imports being sent at once, for example from two windows.
const MAX_UPLOADS: usize = 2;
const KEPT_FOR: Duration = Duration::from_secs(10 * 60);
const INTERRUPTED: &str = "The import was interrupted and nothing was added. Start it again.";

/// Part of the JSON text of a list of [`ImportedChat`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatImportPart {
    import_id: String,
    index: usize,
    text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatImportRequest {
    import_id: String,
    source: ChatImportSource,
    file_name: String,
    /// The identity the chats act as, or Chat itself.
    identity_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportedChat {
    source_id: String,
    title: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    omitted: ChatImportOmissions,
    messages: Vec<ImportedMessage>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportedMessage {
    source_id: String,
    role: ImportedRole,
    created_at: DateTime<Utc>,
    text: String,
    /// Names of files that are not in Kestral.
    attachments: Vec<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ImportedRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ChatImportResult {
    added: usize,
    /// The same conversation, message for message, was imported before.
    already_there: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ChatImportUndone {
    deleted: usize,
    /// Continued in Kestral since, so they stay.
    kept: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChatImportView {
    import_id: String,
    source: ChatImportSource,
    file_name: String,
    imported_at: String,
    chats: Vec<ImportedChatView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ImportedChatView {
    source_id: String,
    message_count: usize,
    last_message_id: String,
    continued: bool,
}

#[derive(Default)]
pub(crate) struct ImportUploads(Mutex<BTreeMap<String, Upload>>);

struct Upload {
    parts: Vec<String>,
    touched: Instant,
}

impl ImportUploads {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Upload>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the next part. Repeating the last one, after a lost answer, is fine.
    pub(crate) fn append(&self, part: ChatImportPart, now: Instant) -> Result<(), String> {
        if part.import_id.is_empty() || part.import_id.len() > 64 {
            return Err("invalid import id".into());
        }
        if part.text.is_empty() || part.text.len() > MAX_PART_BYTES {
            return Err("An import part must hold 1 byte to 512 KiB.".into());
        }
        let mut uploads = self.lock();
        uploads.retain(|_, upload| now.saturating_duration_since(upload.touched) < KEPT_FOR);
        if part.index == 0 && !uploads.contains_key(&part.import_id) {
            if uploads.len() >= MAX_UPLOADS {
                return Err("Another import is running. Try again when it is done.".into());
            }
            uploads.insert(
                part.import_id.clone(),
                Upload {
                    parts: Vec::new(),
                    touched: now,
                },
            );
        }
        let upload = uploads.get_mut(&part.import_id).ok_or(INTERRUPTED)?;
        upload.touched = now;
        if part.index + 1 == upload.parts.len() && upload.parts[part.index] == part.text {
            return Ok(());
        }
        let size: usize = upload.parts.iter().map(String::len).sum();
        if part.index != upload.parts.len() || size + part.text.len() > MAX_IMPORT_BYTES {
            uploads.remove(&part.import_id);
            return Err(if size + MAX_PART_BYTES > MAX_IMPORT_BYTES {
                format!(
                    "Choose fewer chats. One import can hold up to {} MB of text.",
                    MAX_IMPORT_BYTES / (1024 * 1024)
                )
            } else {
                INTERRUPTED.into()
            });
        }
        upload.parts.push(part.text);
        Ok(())
    }

    fn take(&self, import_id: &str) -> Option<String> {
        let upload = self.lock().remove(import_id)?;
        Some(upload.parts.concat())
    }
}

pub(crate) async fn finish(
    host: &Arc<ChatHost>,
    request: ChatImportRequest,
) -> Result<ChatImportResult, String> {
    let identity = match &request.identity_id {
        Some(id) => Some(identities::get(&host.identities, id)?.id),
        None => None,
    };
    let engine = with_kernel_blocking(host.kernel.clone(), |kernel| {
        Ok(chat_app::new_chat_engine(kernel, None))
    })
    .await?;
    let importing = host.clone();
    let (result, created) = tauri::async_runtime::spawn_blocking(move || {
        let Some(text) = importing.chat_imports.take(&request.import_id) else {
            // The answer to an earlier try got lost.
            let added = threads_of(&*importing.store()?, &request.import_id).count();
            return match added {
                0 => Err(INTERRUPTED.to_string()),
                added => Ok((
                    ChatImportResult {
                        added,
                        already_there: 0,
                    },
                    Vec::new(),
                )),
            };
        };
        let chats: Vec<ImportedChat> = serde_json::from_str(&text)
            .map_err(|error| format!("The chosen chats could not be read: {error}"))?;
        let total = chats.len();
        let mut store = importing.store()?;
        let mut present: BTreeSet<_> = store.threads().iter().filter_map(revision).collect();
        let mut threads = Vec::new();
        for chat in chats {
            let mut thread = store.new_thread(engine.clone());
            thread.identity_id = identity.clone();
            fill(&mut thread, chat, &request)?;
            if present.insert(revision(&thread).expect("the thread was imported")) {
                threads.push(thread);
            }
        }
        let created: Vec<(String, u64)> = threads
            .iter()
            .map(|thread| (thread.resource_id.clone(), thread.revision))
            .collect();
        store.add_threads(threads)?;
        Ok((
            ChatImportResult {
                added: created.len(),
                already_there: total - created.len(),
            },
            created,
        ))
    })
    .await
    .map_err(|error| format!("the import stopped: {error}"))??;
    publish(host, created, AppDataChangeKind::Created).await;
    Ok(result)
}

/// What makes two imports the same conversation in the same state.
fn revision(thread: &ChatThread) -> Option<(ChatImportSource, String, usize, String)> {
    let origin = thread.imported.as_ref()?;
    Some((
        origin.source,
        origin.source_id.clone(),
        origin.message_count,
        origin.last_message_id.clone(),
    ))
}

fn fill(
    thread: &mut ChatThread,
    chat: ImportedChat,
    request: &ChatImportRequest,
) -> Result<(), String> {
    let title: String = chat.title.trim().chars().take(MAX_TITLE_CHARS).collect();
    let refused = |reason: &str| format!("\"{title}\" cannot be imported: {reason}");
    let Some(last) = chat.messages.last() else {
        return Err(refused("it has no messages"));
    };
    let short = |text: &str| !text.is_empty() && text.len() <= MAX_NAME_CHARS;
    if title.is_empty()
        || !short(&chat.source_id)
        || !short(&request.file_name)
        || !chat.messages.iter().all(|message| {
            short(&message.source_id)
                && message.attachments.len() <= MAX_ATTACHMENTS
                && message.attachments.iter().all(|name| short(name))
        })
    {
        return Err(refused("a name is missing or too long"));
    }
    thread.imported = Some(ChatImportOrigin {
        import_id: request.import_id.clone(),
        source: request.source,
        source_id: chat.source_id,
        file_name: request.file_name.clone(),
        imported_at: Utc::now().to_rfc3339(),
        message_count: chat.messages.len(),
        last_message_id: last.source_id.clone(),
        omitted: chat.omitted,
    });
    thread.title = title;
    thread.created_at = chat.created_at.to_rfc3339();
    thread.updated_at = chat.updated_at.to_rfc3339();
    thread.revision = 1;
    let messages = chat.messages.into_iter().map(|message| ChatMessage {
        message_id: crate::chat_store::new_id("message"),
        role: match message.role {
            ImportedRole::User => ChatMessageRole::User,
            ImportedRole::Assistant => ChatMessageRole::Assistant,
        },
        text: message.text,
        reasoning: None,
        run_id: None,
        artifact_ids: vec![],
        attachments: vec![],
        imported: Some(ChatMessageOrigin {
            source_id: message.source_id,
            attachments: message.attachments,
        }),
        status: Some(ChatMessageStatus::Completed),
        client_request_id: None,
        created_at: message.created_at.to_rfc3339(),
        completed_at: Some(message.created_at.to_rfc3339()),
    });
    thread.set_messages(messages.collect());
    Ok(())
}

pub(crate) fn list(store: &ChatStore) -> Vec<ChatImportView> {
    let mut imports: BTreeMap<&str, ChatImportView> = BTreeMap::new();
    for thread in store.threads() {
        let Some(origin) = &thread.imported else {
            continue;
        };
        imports
            .entry(&origin.import_id)
            .or_insert_with(|| ChatImportView {
                import_id: origin.import_id.clone(),
                source: origin.source,
                file_name: origin.file_name.clone(),
                imported_at: origin.imported_at.clone(),
                chats: Vec::new(),
            })
            .chats
            .push(ImportedChatView {
                source_id: origin.source_id.clone(),
                message_count: origin.message_count,
                last_message_id: origin.last_message_id.clone(),
                continued: thread.is_continued(),
            });
    }
    let mut imports: Vec<_> = imports.into_values().collect();
    imports.sort_by(|left, right| right.imported_at.cmp(&left.imported_at));
    imports
}

fn threads_of<'a>(
    store: &'a ChatStore,
    import_id: &'a str,
) -> impl Iterator<Item = &'a ChatThread> {
    store.threads().iter().filter(move |thread| {
        thread
            .imported
            .as_ref()
            .is_some_and(|origin| origin.import_id == import_id)
    })
}

/// Deletes the chats of an import that nobody continued.
pub(crate) async fn undo(
    host: &Arc<ChatHost>,
    import_id: String,
) -> Result<ChatImportUndone, String> {
    let threads: Vec<String> = threads_of(&*host.store()?, &import_id)
        .map(|thread| thread.id.clone())
        .collect();
    // Reserved first, so that nothing continues a chat between check and deletion.
    let reservations: BTreeMap<&String, _> = threads
        .iter()
        .filter_map(|id| Some((id, host.chat_operations.reserve_delete(id).ok()?)))
        .collect();
    let (deleting, resources): (BTreeSet<String>, Vec<(String, u64)>) =
        threads_of(&*host.store()?, &import_id)
            .filter(|thread| reservations.contains_key(&thread.id) && !thread.is_continued())
            .map(|thread| {
                (
                    thread.id.clone(),
                    (thread.resource_id.clone(), thread.revision),
                )
            })
            .unzip();
    let revoked = resources.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        for (resource_id, _) in &revoked {
            kernel
                .revoke_grants_for_resource(&ResourceId::new(resource_id.clone()))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await?;
    host.store()?.delete_threads(&deleting)?;
    for thread_id in &deleting {
        host.usage.unlink_thread(thread_id);
    }
    publish(host, resources, AppDataChangeKind::Deleted).await;
    Ok(ChatImportUndone {
        deleted: deleting.len(),
        kept: threads.len() - deleting.len(),
    })
}

async fn publish(host: &Arc<ChatHost>, resources: Vec<(String, u64)>, kind: AppDataChangeKind) {
    for (resource_id, revision) in resources {
        crate::chat_threads::publish_chat_thread_change(host, resource_id, revision, kind).await;
    }
}

#[cfg(test)]
mod tests;
