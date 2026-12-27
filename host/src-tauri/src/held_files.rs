//! Files on their way to the host, collected in memory from bounded parts.
//!
//! A single message is smaller than most files. The sender therefore hands a
//! file over in parts and then names it by its SHA-256. A held file is never
//! stored and is forgotten after ten minutes.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const MAX_PART_BYTES: usize = 512 * 1024;
pub(crate) const KEPT_FOR: Duration = Duration::from_secs(10 * 60);

/// What the sender learns about the file it hands over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HeldFileStatus {
    pub(crate) received_bytes: usize,
    pub(crate) total_bytes: usize,
    /// Set once the file is complete. It names the file from then on.
    pub(crate) sha256: Option<String>,
}

/// One part of a file. The part at offset 0 starts a new file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FilePart {
    pub(crate) offset_bytes: usize,
    pub(crate) total_bytes: usize,
    pub(crate) content_base64: String,
}

pub(crate) struct HeldFile {
    total: usize,
    bytes: Arc<Vec<u8>>,
    sha256: Option<String>,
    touched: Instant,
}

/// One file per key; another key's file is never pushed out to make room.
pub(crate) struct HeldFiles<K> {
    held: Mutex<BTreeMap<K, HeldFile>>,
    max_bytes: usize,
    max_files: usize,
    full: &'static str,
}

impl<K: Ord + Clone> HeldFiles<K> {
    /// `full` tells the sender what to do when `max_files` are held already.
    pub(crate) fn new(max_bytes: usize, max_files: usize, full: &'static str) -> Self {
        Self {
            held: Mutex::default(),
            max_bytes,
            max_files,
            full,
        }
    }

    fn slots(&self) -> MutexGuard<'_, BTreeMap<K, HeldFile>> {
        self.slots_at(Instant::now())
    }

    pub(crate) fn slots_at(&self, now: Instant) -> MutexGuard<'_, BTreeMap<K, HeldFile>> {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.retain(|_, file| now.saturating_duration_since(file.touched) < KEPT_FOR);
        held
    }

    pub(crate) fn append(&self, key: &K, part: &FilePart) -> Result<HeldFileStatus, String> {
        if part.total_bytes == 0 {
            return Err("The file is empty.".into());
        }
        if part.total_bytes > self.max_bytes {
            return Err(format!(
                "The file is larger than {} MiB.",
                self.max_bytes / (1024 * 1024)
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
            self.make_room(&mut held, key)?;
            held.insert(
                key.clone(),
                HeldFile {
                    total: part.total_bytes,
                    bytes: Arc::default(),
                    sha256: None,
                    touched: Instant::now(),
                },
            );
        }
        let fits = held.get(key).is_some_and(|file| {
            file.sha256.is_none()
                && file.total == part.total_bytes
                && file.bytes.len() == part.offset_bytes
                && !content.is_empty()
                && content.len() <= part.total_bytes - part.offset_bytes
        });
        if !fits {
            held.remove(key);
            return Err(
                "The parts of the file did not fit together. Choose the file again.".into(),
            );
        }
        let file = held.get_mut(key).expect("checked above");
        Arc::make_mut(&mut file.bytes).extend_from_slice(&content);
        file.touched = Instant::now();
        if file.bytes.len() == file.total {
            file.sha256 = Some(sha256(&file.bytes));
        }
        Ok(HeldFileStatus {
            received_bytes: file.bytes.len(),
            total_bytes: file.total,
            sha256: file.sha256.clone(),
        })
    }

    /// Hold a complete file and return its SHA-256.
    pub(crate) fn hold(&self, key: &K, bytes: Vec<u8>) -> Result<String, String> {
        let sha256 = sha256(&bytes);
        let mut held = self.slots();
        self.make_room(&mut held, key)?;
        held.insert(
            key.clone(),
            HeldFile {
                total: bytes.len(),
                sha256: Some(sha256.clone()),
                bytes: Arc::new(bytes),
                touched: Instant::now(),
            },
        );
        Ok(sha256)
    }

    fn make_room(&self, held: &mut BTreeMap<K, HeldFile>, key: &K) -> Result<(), String> {
        held.remove(key);
        if held.len() >= self.max_files {
            return Err(self.full.into());
        }
        Ok(())
    }

    pub(crate) fn release(&self, key: &K) {
        self.slots().remove(key);
    }

    pub(crate) fn release_where(&self, released: impl Fn(&K) -> bool) {
        self.slots().retain(|key, _| !released(key));
    }

    /// A complete file of one of the keys that `may_name` accepts.
    pub(crate) fn find(&self, sha256: &str, may_name: impl Fn(&K) -> bool) -> Option<Arc<Vec<u8>>> {
        self.slots()
            .iter()
            .find(|(key, file)| may_name(key) && file.sha256.as_deref() == Some(sha256))
            .map(|(_, file)| file.bytes.clone())
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
