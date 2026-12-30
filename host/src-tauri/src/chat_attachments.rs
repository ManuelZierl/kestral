//! Images the owner attaches to a Chat message.
//!
//! The composer uploads an image in parts. The complete file is checked and
//! stored once by its SHA-256; messages, drafts and agent engines only carry a
//! reference. The bytes are added in one place, right before the model call
//! ([`ImageSource::resolve`]), so they never reach a Run record, an artifact or
//! an agent worker.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_host_kernel::services::router::AppDataChangeKind;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};

use crate::chat_documents::MAX_MESSAGE_DOCUMENTS;
use crate::chat_runtime::ChatHost;
use crate::chat_store::{ChatAttachment, ChatMessage, ChatThread};
use crate::llm_client::{ChatImage, ChatMessage as LlmChatMessage, ImageInput};
use crate::stored_files::StoredFiles;

/// What every provider that accepts images can read.
pub(crate) const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];
/// Base64 of this many bytes stays below the 5 MB some providers accept.
pub(crate) const MAX_IMAGE_BYTES: usize = 3_750_000;
const MAX_IMAGE_SIDE: usize = 8_000;
pub(crate) const MAX_MESSAGE_IMAGES: usize = 8;
/// Images of one model request, including those of earlier messages.
pub(crate) const MAX_REQUEST_IMAGES: usize = 16;
const MAX_REQUEST_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_PART_BYTES: usize = 512 * 1024;
const MAX_UPLOADS: usize = 16;
const KEPT_FOR: Duration = Duration::from_secs(10 * 60);
const MAX_NAME_CHARS: usize = 120;
const REFERENCE: &str = "kestral-image:";

/// The provider worker's code for a model that is known not to accept images.
pub(crate) const MODEL_WITHOUT_IMAGES: &str = "provider_images_unsupported";
pub(crate) const MODEL_WITHOUT_IMAGES_SENTENCE: &str = "The selected model cannot read images, so nothing was sent to it. Choose a model that accepts images and send again, or edit the message to remove them.";

/// Why an agent engine did not answer a message with images, if that is why.
pub(crate) fn agent_failure(error: &str) -> Option<&'static str> {
    if error.contains(crate::agent_worker_protocol::IMAGES_UNSUPPORTED) {
        return Some("The selected agent engine cannot read images. Update it, choose another engine for this chat, or send the message without images.");
    }
    error
        .contains(&format!("LLM request failed: {MODEL_WITHOUT_IMAGES}: "))
        .then_some(MODEL_WITHOUT_IMAGES_SENTENCE)
}

/// One part of an image. The part at offset 0 starts the upload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ChatImagePart {
    pub(crate) name: String,
    pub(crate) offset_bytes: usize,
    pub(crate) total_bytes: usize,
    pub(crate) content_base64: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatImageUpload {
    pub(crate) received_bytes: usize,
    /// Set once the image is complete and part of the draft.
    pub(crate) thread: Option<ChatThread>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatAttachmentContent {
    pub(crate) mime_type: String,
    pub(crate) content_base64: String,
}

/// Whether the model a thread uses next accepts images.
#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatImageInput {
    pub(crate) model: String,
    pub(crate) image_input: ImageInput,
}

struct Upload {
    thread_id: String,
    total: usize,
    bytes: Vec<u8>,
    touched: Instant,
}

/// Incomplete uploads, kept only in memory.
#[derive(Default)]
pub(crate) struct ImageUploads(Mutex<BTreeMap<String, Upload>>);

impl ImageUploads {
    /// Add one part. Returns the whole file once it is complete.
    fn append(
        &self,
        thread_id: &str,
        upload_id: &str,
        part: &ChatImagePart,
        now: Instant,
    ) -> Result<(usize, Option<Vec<u8>>), String> {
        if upload_id.is_empty() || upload_id.len() > 128 {
            return Err("invalid upload id".into());
        }
        if part.total_bytes == 0 {
            return Err("This image is empty.".into());
        }
        if part.total_bytes > MAX_IMAGE_BYTES {
            return Err(format!(
                "This image is too large. Kestral accepts images up to {:.1} MB.",
                MAX_IMAGE_BYTES as f64 / 1e6
            ));
        }
        let content = STANDARD
            .decode(&part.content_base64)
            .map_err(|_| "The image part is not valid base64.".to_string())?;
        if content.is_empty() || content.len() > MAX_PART_BYTES {
            return Err("An image part must hold 1 byte to 512 KiB.".into());
        }
        let mut uploads = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        uploads.retain(|_, upload| now.saturating_duration_since(upload.touched) < KEPT_FOR);
        if part.offset_bytes == 0 {
            uploads.remove(upload_id);
            if uploads.len() >= MAX_UPLOADS {
                return Err("Too many images are uploading. Try again in a moment.".into());
            }
            uploads.insert(
                upload_id.into(),
                Upload {
                    thread_id: thread_id.into(),
                    total: part.total_bytes,
                    bytes: Vec::with_capacity(part.total_bytes),
                    touched: now,
                },
            );
        }
        let Some(upload) = uploads.get_mut(upload_id).filter(|upload| {
            upload.thread_id == thread_id
                && upload.total == part.total_bytes
                && upload.bytes.len() == part.offset_bytes
                && content.len() <= part.total_bytes - part.offset_bytes
        }) else {
            uploads.remove(upload_id);
            return Err("The upload was interrupted. Attach the image again.".into());
        };
        upload.bytes.extend_from_slice(&content);
        upload.touched = now;
        let received = upload.bytes.len();
        if received < upload.total {
            return Ok((received, None));
        }
        let complete = uploads.remove(upload_id).map(|upload| upload.bytes);
        Ok((received, complete))
    }

    fn discard(&self, upload_id: &str) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(upload_id);
    }
}

/// Describe an image from its content. The name and type a client claims
/// decide nothing.
fn inspect(bytes: &[u8]) -> Result<(&'static str, u32, u32), String> {
    const UNSUPPORTED: &str = "Kestral accepts PNG, JPEG, WebP and GIF images.";
    let mime_type = match imagesize::image_type(bytes) {
        Ok(imagesize::ImageType::Png) => IMAGE_TYPES[0],
        Ok(imagesize::ImageType::Jpeg) => IMAGE_TYPES[1],
        Ok(imagesize::ImageType::Webp) => IMAGE_TYPES[2],
        Ok(imagesize::ImageType::Gif) => IMAGE_TYPES[3],
        _ => return Err(UNSUPPORTED.into()),
    };
    let size = imagesize::blob_size(bytes).map_err(|_| "This image is damaged.".to_string())?;
    if size.width == 0 || size.height == 0 {
        return Err("This image is damaged.".into());
    }
    if size.width > MAX_IMAGE_SIDE || size.height > MAX_IMAGE_SIDE {
        return Err(format!(
            "This image is {} × {} pixels. Kestral accepts up to {MAX_IMAGE_SIDE} pixels per side.",
            size.width, size.height
        ));
    }
    Ok((mime_type, size.width as u32, size.height as u32))
}

pub(crate) fn display_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    match name.trim() {
        "" => "Image".into(),
        name => name.into(),
    }
}

pub(crate) fn add_to_draft(
    draft: &mut Vec<ChatAttachment>,
    attachment: ChatAttachment,
) -> Result<(), String> {
    if draft
        .iter()
        .any(|existing| existing.sha256() == attachment.sha256())
    {
        return Ok(());
    }
    draft.push(attachment);
    let images = || draft.iter().filter(|attachment| attachment.is_image());
    if images().count() > MAX_MESSAGE_IMAGES {
        return Err(format!(
            "A message can hold up to {MAX_MESSAGE_IMAGES} images."
        ));
    }
    if draft.len() - images().count() > MAX_MESSAGE_DOCUMENTS {
        return Err(format!(
            "A message can hold up to {MAX_MESSAGE_DOCUMENTS} documents."
        ));
    }
    if images().map(ChatAttachment::byte_length).sum::<u64>() > MAX_REQUEST_IMAGE_BYTES {
        return Err(format!(
            "The images of one message can be up to {} MB together.",
            MAX_REQUEST_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    host: &Arc<ChatHost>,
    work: impl FnOnce(&ChatHost) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let host = host.clone();
    tauri::async_runtime::spawn_blocking(move || work(&host))
        .await
        .map_err(|error| format!("attachment task failed: {error}"))?
}

async fn changed(host: &Arc<ChatHost>, thread: &ChatThread) {
    crate::chat_threads::publish_chat_thread_change(
        host,
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
}

pub(crate) async fn put_image_part(
    host: &Arc<ChatHost>,
    thread_id: String,
    upload_id: String,
    part: ChatImagePart,
) -> Result<ChatImageUpload, String> {
    let upload = blocking(host, move |host| {
        let (received_bytes, complete) =
            host.image_uploads
                .append(&thread_id, &upload_id, &part, Instant::now())?;
        let thread = complete
            .map(|bytes| {
                let (mime_type, width, height) = inspect(&bytes)?;
                host.files.keep(&bytes, |sha256| {
                    let attachment = ChatAttachment::Image {
                        sha256: sha256.into(),
                        name: display_name(&part.name),
                        mime_type: mime_type.into(),
                        byte_length: bytes.len() as u64,
                        width,
                        height,
                    };
                    host.store()?.update_draft_attachments(&thread_id, |draft| {
                        add_to_draft(draft, attachment)
                    })
                })
            })
            .transpose()?;
        Ok(ChatImageUpload {
            received_bytes,
            thread,
        })
    })
    .await?;
    if let Some(thread) = &upload.thread {
        changed(host, thread).await;
    }
    Ok(upload)
}

pub(crate) fn cancel_upload(host: &ChatHost, upload_id: &str) {
    host.image_uploads.discard(upload_id);
}

pub(crate) async fn remove(
    host: &Arc<ChatHost>,
    thread_id: String,
    sha256: String,
) -> Result<ChatThread, String> {
    let holder = crate::chat_documents::holder_id(host, &thread_id)?;
    let (thread, removed) = blocking(host, move |host| {
        let mut removed = vec![];
        let thread = host
            .store()?
            .update_draft_attachments(&thread_id, |draft| {
                removed.extend(draft.extract_if(.., |attachment| attachment.sha256() == sha256));
                Ok(())
            })?;
        Ok((thread, removed))
    })
    .await?;
    changed(host, &thread).await;
    collect_unused(host).await;
    crate::chat_documents::forget_unused(host, &holder, removed).await;
    Ok(thread)
}

/// Put the attachments of a sent message back into the composer, to send or
/// edit that message again.
pub(crate) async fn restore(
    host: &Arc<ChatHost>,
    thread_id: String,
    message_id: String,
) -> Result<ChatThread, String> {
    let thread = blocking(host, move |host| {
        let mut store = host.store()?;
        let attachments = store
            .get_thread(&thread_id)?
            .messages()
            .into_iter()
            .find(|message| message.message_id == message_id)
            .ok_or_else(|| format!("unknown chat message: {message_id}"))?
            .attachments;
        store.update_draft_attachments(&thread_id, |draft| {
            for attachment in attachments {
                add_to_draft(draft, attachment)?;
            }
            Ok(())
        })
    })
    .await?;
    changed(host, &thread).await;
    Ok(thread)
}

/// The content of an attachment this thread shows.
pub(crate) async fn read(
    host: &Arc<ChatHost>,
    thread_id: String,
    sha256: String,
) -> Result<ChatAttachmentContent, String> {
    blocking(host, move |host| {
        let thread = host.store()?.get_thread(&thread_id)?;
        let mime_type = thread
            .attachments()
            .find_map(|attachment| match attachment {
                ChatAttachment::Image {
                    sha256: stored,
                    mime_type,
                    ..
                } if *stored == sha256 => Some(mime_type.clone()),
                _ => None,
            })
            .ok_or("This chat has no such attachment.")?;
        Ok(ChatAttachmentContent {
            mime_type,
            content_base64: STANDARD.encode(host.files.read(&sha256)?),
        })
    })
    .await
}

/// Delete stored files that no message or draft shows any more. A failure only
/// delays this to the next change or start.
pub(crate) async fn collect_unused(host: &Arc<ChatHost>) {
    let collected = blocking(host, |host| {
        host.files.collect(|| Ok(host.store()?.attached_files()))
    })
    .await;
    if let Err(error) = collected {
        eprintln!("could not delete unused stored files: {error}");
    }
}

/// How many attachments of each message the next request still carries: the
/// newest ones first, within what is left after `current`.
pub(crate) fn within_budget(transcript: &[ChatMessage], current: &[ChatAttachment]) -> Vec<usize> {
    let size = |attachments: &[ChatAttachment]| {
        let images = || {
            attachments
                .iter()
                .filter(|attachment| attachment.is_image())
        };
        (
            images().count(),
            images().map(ChatAttachment::byte_length).sum::<u64>(),
        )
    };
    let (used, used_bytes) = size(current);
    let mut count = MAX_REQUEST_IMAGES.saturating_sub(used);
    let mut bytes = MAX_REQUEST_IMAGE_BYTES.saturating_sub(used_bytes);
    let mut kept = vec![0; transcript.len()];
    for (index, message) in transcript.iter().enumerate().rev() {
        let (images, image_bytes) = size(&message.attachments);
        // A message keeps all of its images or none, so "the first picture"
        // never means another one than before.
        if images > count || image_bytes > bytes {
            break;
        }
        count -= images;
        bytes -= image_bytes;
        kept[index] = images;
    }
    kept
}

pub(crate) fn references(attachments: &[ChatAttachment]) -> Vec<ChatImage> {
    attachments
        .iter()
        .filter_map(|attachment| match attachment {
            ChatAttachment::Image {
                sha256, mime_type, ..
            } => Some(ChatImage {
                mime_type: mime_type.clone(),
                data: format!("{REFERENCE}{sha256}"),
            }),
            ChatAttachment::Document { .. } | ChatAttachment::File { .. } => None,
        })
        .collect()
}

/// The text of a message as the model reads it. It names the documents, whose
/// passages arrive separately, and the files that only a tool can use.
pub(crate) fn with_document_names(text: &str, attachments: &[ChatAttachment]) -> String {
    let names = |wanted: fn(&ChatAttachment) -> bool| {
        let names: Vec<_> = attachments
            .iter()
            .filter(|attachment| wanted(attachment))
            .map(ChatAttachment::name)
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    let mut text = text.to_owned();
    if let Some(names) = names(|attachment| matches!(attachment, ChatAttachment::Document { .. })) {
        text += &format!(
            "\n\n[attached documents: {names}. The host supplies their text; no tool is needed to read them.]"
        );
    }
    if let Some(names) = names(|attachment| matches!(attachment, ChatAttachment::File { .. })) {
        text += &format!(
            "\n\n[attached files: {names}. You do not see their content. A tool that takes attached files gets them by these names.]"
        );
    }
    text.trim_start().to_owned()
}

/// Told to the model, which would otherwise answer as if it still saw them.
pub(crate) fn omitted_note(attachments: &[ChatAttachment]) -> String {
    let names: Vec<_> = attachments
        .iter()
        .filter(|attachment| attachment.is_image())
        .map(ChatAttachment::name)
        .collect();
    format!(
        "[host status: images attached here earlier are no longer sent: {}]",
        names.join(", ")
    )
}

/// The images one Chat request may send to its model.
#[derive(Clone)]
pub(crate) struct ImageSource {
    files: StoredFiles,
    allowed: Arc<BTreeSet<String>>,
}

impl ImageSource {
    pub(crate) fn new(files: StoredFiles, messages: &[LlmChatMessage]) -> Self {
        let allowed = messages
            .iter()
            .flat_map(|message| &message.images)
            .filter_map(|image| image.data.strip_prefix(REFERENCE))
            .map(str::to_string)
            .collect();
        Self {
            files,
            allowed: Arc::new(allowed),
        }
    }

    /// Replace each reference by the image. An image that is gone leaves a
    /// note, so that neither the model nor the answer pretends it was seen.
    pub(crate) fn resolve(&self, messages: &mut [LlmChatMessage]) -> Result<(), String> {
        for message in messages {
            let mut missing = 0;
            let mut images = Vec::with_capacity(message.images.len());
            for mut image in std::mem::take(&mut message.images) {
                if let Some(sha256) = image.data.strip_prefix(REFERENCE) {
                    if !self.allowed.contains(sha256) {
                        return Err("the request names an image that is not part of it".into());
                    }
                    match self.files.read(sha256) {
                        Ok(bytes) => image.data = STANDARD.encode(bytes),
                        Err(_) => {
                            missing += 1;
                            continue;
                        }
                    }
                }
                images.push(image);
            }
            message.images = images;
            if missing > 0 {
                message.content = format!(
                    "{}\n\n[host status: {missing} attached image(s) are no longer stored and could not be sent]",
                    message.content
                )
                .trim_start()
                .to_string();
            }
        }
        Ok(())
    }
}

/// For a request without a Chat thread behind it.
pub(crate) fn require_no_references(messages: &[LlmChatMessage]) -> Result<(), String> {
    if messages
        .iter()
        .flat_map(|message| &message.images)
        .any(|image| image.data.starts_with(REFERENCE))
    {
        return Err("only Chat can refer to a stored image".into());
    }
    Ok(())
}

/// Whether the model this thread uses next accepts images.
pub(crate) async fn image_input(
    host: &Arc<ChatHost>,
    thread_id: String,
) -> Result<ChatImageInput, String> {
    let (receipt, identity_id) = {
        let thread = host.store()?.get_thread(&thread_id)?;
        (thread.model_profile_receipt, thread.identity_id)
    };
    let (profile, model) = match identity_id {
        Some(id) => {
            let identity = crate::identities::get(&host.identities, &id)?;
            let profile = host
                .config
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?
                .llm_profile(&identity.spec.profile_id)?;
            let model = profile.default_model.clone();
            (Some(profile), model)
        }
        None => {
            let (profile, model, _) =
                crate::chat_threads::thread_model_selection(host, receipt).await?;
            (profile, model)
        }
    };
    let Some(profile) = profile else {
        return Ok(ChatImageInput {
            model,
            image_input: ImageInput::Unknown,
        });
    };
    let key = (profile.kind, profile.base_url.clone(), model.clone());
    let known = host.model_images.lock().ok().and_then(|known| {
        known
            .iter()
            .find(|(described, _)| described == &key)
            .map(|(_, image_input)| *image_input)
    });
    let image_input = match known {
        Some(image_input) => image_input,
        None => {
            let (kind, base_url, described) = key.clone();
            let image_input = blocking(host, move |_| {
                Ok(
                    crate::llm_client::describe_image_input(kind, base_url, &described)
                        .unwrap_or_default(),
                )
            })
            .await?;
            // A server that did not answer may do so next time.
            if image_input != ImageInput::Unknown {
                if let Ok(mut known) = host.model_images.lock() {
                    known.push((key, image_input));
                }
            }
            image_input
        }
    };
    Ok(ChatImageInput { model, image_input })
}

/// Models whose image support is already known, by kind, address and name.
pub(crate) type ModelImages =
    Mutex<Vec<((crate::config::ConnectorKind, String, String), ImageInput)>>;

#[cfg(test)]
mod tests;
