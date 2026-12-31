use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;
use std::sync::Arc;

use app_host_kernel::durable::{CommitOutcome, DurableKernelState, KernelStateStore};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

use crate::atomic_json::load_json_document;
use crate::profiles::PROFILE_REGISTRY_LOCK_FILE;

const FORMAT_VERSION: u32 = 1;

mod sqlite;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KernelStateDocument<T> {
    format_version: u32,
    state_sha256: String,
    state: T,
}

/// Closing the file is not enough: a child process that is just being started
/// holds a copy of it for a moment, and with it the lock.
struct HeldLock(File);

impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

pub(crate) struct ProfileRegistryLock {
    _file: HeldLock,
}

impl ProfileRegistryLock {
    pub(crate) fn acquire(default_root: &std::path::Path) -> Result<Arc<Self>, String> {
        fs::create_dir_all(default_root)
            .map_err(|error| format!("create Kestral data directory failed: {error}"))?;
        let lock_path = default_root.join(PROFILE_REGISTRY_LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| format!("open profile registry lock failed: {error}"))?;
        file.try_lock_exclusive().map_err(|error| {
            format!(
                "Kestral profiles are locked by another host process ('{}'): {error}",
                lock_path.display()
            )
        })?;
        Ok(Arc::new(Self {
            _file: HeldLock(file),
        }))
    }
}

pub(crate) struct ProfileLock {
    _file: HeldLock,
    _registry_lock: Option<Arc<ProfileRegistryLock>>,
}

impl ProfileLock {
    #[cfg(test)]
    pub(crate) fn acquire(kernel_state_path: PathBuf) -> Result<Arc<Self>, String> {
        Self::acquire_with_registry(kernel_state_path, None)
    }

    pub(crate) fn acquire_for_startup(
        kernel_state_path: PathBuf,
        registry_lock: Arc<ProfileRegistryLock>,
    ) -> Result<Arc<Self>, String> {
        Self::acquire_with_registry(kernel_state_path, Some(registry_lock))
    }

    fn acquire_with_registry(
        kernel_state_path: PathBuf,
        registry_lock: Option<Arc<ProfileRegistryLock>>,
    ) -> Result<Arc<Self>, String> {
        let parent = kernel_state_path
            .parent()
            .ok_or_else(|| "kernel state path has no parent directory".to_string())?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("create profile directory failed: {error}"))?;
        let lock_path = kernel_state_path.with_extension("lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| format!("open profile lock failed: {error}"))?;
        file.try_lock_exclusive().map_err(|error| {
            format!(
                "profile is locked by another host process ('{}'): {error}",
                lock_path.display()
            )
        })?;
        Ok(Arc::new(Self {
            _file: HeldLock(file),
            _registry_lock: registry_lock,
        }))
    }
}

pub struct FileKernelStateStore {
    database: std::sync::Mutex<Option<sqlite::Database>>,
    path: PathBuf,
    _profile_lock: Arc<ProfileLock>,
}

impl FileKernelStateStore {
    #[cfg(test)]
    pub fn open(path: PathBuf) -> Result<Arc<Self>, String> {
        let profile_lock = ProfileLock::acquire(path.clone())?;
        Ok(Self::open_with_lock(path, profile_lock))
    }

    pub(crate) fn open_with_lock(path: PathBuf, profile_lock: Arc<ProfileLock>) -> Arc<Self> {
        Arc::new(Self {
            database: std::sync::Mutex::new(None),
            path,
            _profile_lock: profile_lock,
        })
    }

    #[cfg(test)]
    fn checksum_serializable(state: &impl Serialize) -> Result<String, String> {
        let bytes = serde_json::to_vec(state)
            .map_err(|error| format!("serialize kernel state checksum input failed: {error}"))?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    fn checksum_raw(state: &RawValue) -> String {
        let mut compact = Vec::with_capacity(state.get().len());
        let mut in_string = false;
        let mut escaped = false;
        for byte in state.get().bytes() {
            if in_string {
                compact.push(byte);
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
            } else if byte == b'"' {
                in_string = true;
                compact.push(byte);
            } else if !byte.is_ascii_whitespace() {
                compact.push(byte);
            }
        }
        format!("{:x}", Sha256::digest(compact))
    }

    pub(crate) fn validate_persisted(path: &std::path::Path) -> Result<(), String> {
        Self::read_persisted(path).map(|_| ())
    }

    /// Called only after the kernel has replayed and validated the old state.
    /// Interruption recovery may already have converted it in one commit.
    pub(crate) fn finish_migration(&self) -> Result<(), String> {
        if self
            .database
            .lock()
            .map_err(|_| "kernel store lock poisoned")?
            .is_some()
        {
            return Ok(());
        }
        if let Some(state) = Self::read_persisted(&self.path)? {
            match self.commit(&state) {
                CommitOutcome::Committed => (),
                CommitOutcome::NotCommitted(e) | CommitOutcome::Indeterminate(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub(crate) fn read_persisted(
        path: &std::path::Path,
    ) -> Result<Option<DurableKernelState>, String> {
        if sqlite::is_database(path)? {
            return sqlite::Database::open(path)?.read().map(Some);
        }
        let Some(document) =
            load_json_document::<KernelStateDocument<Box<RawValue>>>(path, "durable kernel state")?
        else {
            return Ok(None);
        };
        if document.format_version != FORMAT_VERSION {
            return Err(format!(
                "unsupported durable kernel state version: {}",
                document.format_version
            ));
        }
        let actual = Self::checksum_raw(&document.state);
        if actual != document.state_sha256 {
            return Err(format!(
                "durable kernel state checksum mismatch; preserved '{}'",
                path.display()
            ));
        }
        serde_json::from_str::<DurableKernelState>(document.state.get())
            .map(Some)
            .map_err(|error| format!("parse durable kernel state failed: {error}"))
    }

    fn sync_committed_file(&self) -> Result<(), String> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.path)
            .and_then(|file| file.sync_all())
            .map_err(|error| format!("sync committed kernel state failed: {error}"))?;
        #[cfg(unix)]
        if let Some(parent) = self.path.parent() {
            File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| format!("sync kernel state directory failed: {error}"))?;
        }
        Ok(())
    }
}

impl KernelStateStore for FileKernelStateStore {
    fn load(&self) -> Result<Option<DurableKernelState>, String> {
        let mut db = self
            .database
            .lock()
            .map_err(|_| "kernel store lock poisoned")?;
        sqlite::discard_abandoned_candidates(&self.path)?;
        if sqlite::is_database(&self.path)? {
            let mut opened = sqlite::Database::open(&self.path)?;
            let state = opened.read()?;
            *db = Some(opened);
            return Ok(Some(state));
        }
        Self::read_persisted(&self.path)
    }

    fn commit(&self, state: &DurableKernelState) -> CommitOutcome {
        self.commit_transition(&[], state.clone())
    }

    fn append(
        &self,
        prior_len: usize,
        batch: &[app_host_kernel::services::ledger::LedgerRecord],
        produced: &[app_host_kernel::primitives::artifact::Artifact],
    ) -> Option<CommitOutcome> {
        let Ok(mut guard) = self.database.lock() else {
            return Some(CommitOutcome::Indeterminate(
                "kernel store lock poisoned".into(),
            ));
        };
        let db = guard.as_mut()?;
        if db.has_approvals {
            return None;
        }
        Some(db.write(prior_len, batch, produced, None))
    }

    fn commit_transition(
        &self,
        prefix: &[app_host_kernel::services::ledger::LedgerRecord],
        mut state: DurableKernelState,
    ) -> CommitOutcome {
        let Ok(mut guard) = self.database.lock() else {
            return CommitOutcome::Indeterminate("kernel store lock poisoned".into());
        };
        if let Some(db) = guard.as_mut() {
            let batch = std::mem::take(&mut state.ledger_records);
            let artifacts = std::mem::take(&mut state.artifacts);
            return db.write(prefix.len(), &batch, &artifacts, Some(&state));
        }
        state.ledger_records.splice(..0, prefix.iter().cloned());
        if let Err(error) = sqlite::stage_and_replace(&self.path, state) {
            return CommitOutcome::NotCommitted(error);
        }
        match self
            .sync_committed_file()
            .and_then(|_| sqlite::Database::open(&self.path))
        {
            Ok(db) => {
                *guard = Some(db);
                CommitOutcome::Committed
            }
            Err(error) => CommitOutcome::Indeterminate(error),
        }
    }
}

#[cfg(test)]
mod tests;
