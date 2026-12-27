//! Images the owner attached to Chat messages.
//!
//! The bytes stay in `chat-images/` beside the stored chats, one file per
//! content, named by its SHA-256. A chat message only names them. A file is
//! removed with the last chat message that names it.
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};

use crate::atomic_json::{temporary_path, AtomicFileWriter, StandardAtomicFileWriter};
use crate::chat_store::{ChatImage, ChatImageType};
use crate::held_files::{sha256, HeldFiles};
use crate::llm_client::ImageInput;

const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGES_PER_MESSAGE: usize = 4;
/// Images of one model request together, the new message's ones first.
pub(crate) const MAX_SENT_IMAGE_BYTES: usize = MAX_IMAGE_BYTES * MAX_IMAGES_PER_MESSAGE;
const MAX_NAME_CHARS: usize = 200;

/// Images on their way to a message, by the send's request id and position.
pub(crate) type ImageUploads = HeldFiles<(String, usize)>;

pub(crate) fn image_uploads() -> ImageUploads {
    HeldFiles::new(
        MAX_IMAGE_BYTES,
        4 * MAX_IMAGES_PER_MESSAGE,
        "Too many images are being sent at once. Try again in a moment.",
    )
}

/// An image a send names: just uploaded, or already part of a chat.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatImageRef {
    pub(crate) sha256: String,
    pub(crate) name: String,
}

/// An image together with its bytes.
#[derive(Debug, Clone)]
pub(crate) struct LoadedImage {
    pub(crate) image: ChatImage,
    pub(crate) bytes: Arc<Vec<u8>>,
}

impl LoadedImage {
    pub(crate) fn to_model(&self) -> ImageInput {
        ImageInput {
            media_type: self.image.media_type,
            data: STANDARD.encode(self.bytes.as_slice()),
        }
    }
}

/// What the page needs to show a stored image.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChatImageContent {
    media_type: ChatImageType,
    content_base64: String,
}

/// The directory of one profile's chat images.
#[derive(Debug, Clone)]
pub(crate) struct ChatImageFiles(PathBuf);

impl ChatImageFiles {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self(directory)
    }

    fn path(&self, sha256: &str) -> Result<PathBuf, String> {
        let is_name = sha256.len() == 64
            && sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !is_name {
            return Err("An image is named by its SHA-256.".into());
        }
        Ok(self.0.join(sha256))
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let bytes = std::fs::read(self.path(name)?)
            .map_err(|error| format!("The image could not be read: {error}"))?;
        if sha256(&bytes) != name {
            return Err("The stored image is damaged.".into());
        }
        Ok(bytes)
    }

    pub(crate) fn load(&self, image: &ChatImage) -> Result<LoadedImage, String> {
        Ok(LoadedImage {
            image: image.clone(),
            bytes: Arc::new(self.read(&image.sha256)?),
        })
    }

    pub(crate) fn content(&self, sha256: &str) -> Result<ChatImageContent, String> {
        let bytes = self.read(sha256)?;
        Ok(ChatImageContent {
            media_type: image_type(&bytes)?,
            content_base64: STANDARD.encode(bytes),
        })
    }

    /// Find the images a send names and take its uploads out of memory.
    pub(crate) fn resolve(
        &self,
        uploads: &ImageUploads,
        request_id: &str,
        images: &[ChatImageRef],
    ) -> Result<Vec<LoadedImage>, String> {
        let load = || {
            if images.len() > MAX_IMAGES_PER_MESSAGE {
                return Err(format!(
                    "A message can hold at most {MAX_IMAGES_PER_MESSAGE} images."
                ));
            }
            images
                .iter()
                .map(|image| {
                    let bytes = match uploads.find(&image.sha256, |(id, _)| id == request_id) {
                        Some(bytes) => bytes,
                        None => Arc::new(self.read(&image.sha256)?),
                    };
                    Ok(LoadedImage {
                        image: ChatImage {
                            sha256: image.sha256.clone(),
                            media_type: image_type(&bytes)?,
                            name: image.name.chars().take(MAX_NAME_CHARS).collect(),
                        },
                        bytes,
                    })
                })
                .collect()
        };
        let loaded = load();
        uploads.release_where(|(id, _)| id == request_id);
        loaded
    }

    pub(crate) fn store(&self, image: &LoadedImage) -> Result<(), String> {
        let path = self.path(&image.image.sha256)?;
        if path.exists() {
            return Ok(());
        }
        let writer = StandardAtomicFileWriter;
        let temporary = temporary_path(&path);
        std::fs::create_dir_all(&self.0)
            .and_then(|()| writer.write_and_sync(&temporary, &image.bytes))
            .and_then(|()| writer.rename(&temporary, &path))
            .and_then(|()| writer.sync_parent_dir(&path))
            .map_err(|error| {
                let _ = std::fs::remove_file(&temporary);
                format!("The image could not be saved: {error}")
            })
    }

    /// Remove every file that no chat message names any more.
    pub(crate) fn keep_only(&self, used: &BTreeSet<&str>) -> std::io::Result<()> {
        let entries = match std::fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let named = entry
                .file_name()
                .to_str()
                .is_some_and(|name| used.contains(name));
            if !named {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

/// The content decides the type, never the name.
fn image_type(bytes: &[u8]) -> Result<ChatImageType, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(ChatImageType::Png)
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Ok(ChatImageType::Jpeg)
    } else {
        Err("Only PNG and JPEG images can be sent.".into())
    }
}

#[cfg(test)]
mod tests;
