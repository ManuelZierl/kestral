//! Files the host keeps for the owner, stored once under their SHA-256.
//!
//! The directory only holds bytes. Name, type and meaning belong to the record
//! that refers to a file, for example a Chat message. A file that no record
//! refers to any more is deleted.
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use sha2::{Digest, Sha256};

use crate::atomic_json::{standard_writer, temporary_path};

pub(crate) const DIRECTORY: &str = "stored-files";

#[derive(Clone)]
pub(crate) struct StoredFiles {
    root: Arc<PathBuf>,
    /// Held while a new file has no reference yet, so that it is not collected.
    changing: Arc<Mutex<()>>,
}

impl StoredFiles {
    pub(crate) fn new(profile_root: &Path) -> Self {
        Self {
            root: Arc::new(profile_root.join(DIRECTORY)),
            changing: Arc::default(),
        }
    }

    /// Files that apps created, which belong to artifacts.
    pub(crate) fn of_artifacts(profile_root: &Path) -> Self {
        Self {
            root: Arc::new(profile_root.join(DIRECTORY).join("artifacts")),
            changing: Arc::default(),
        }
    }

    fn change(&self) -> MutexGuard<'_, ()> {
        self.changing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Store a file and let `refer` record its SHA-256.
    pub(crate) fn keep<T>(
        &self,
        bytes: &[u8],
        refer: impl FnOnce(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        let _changing = self.change();
        let sha256 = sha256(bytes);
        self.write(&sha256, bytes)
            .map_err(|error| format!("The file could not be stored: {error}"))?;
        refer(&sha256)
    }

    fn write(&self, sha256: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.root.join(sha256);
        if fs::read(&path).is_ok_and(|stored| stored == bytes) {
            return Ok(());
        }
        create_private_directory(&self.root)?;
        let writer = standard_writer();
        let temporary = temporary_path(&path);
        let written = writer
            .write_and_sync(&temporary, bytes)
            .and_then(|()| writer.rename(&temporary, &path))
            .and_then(|()| writer.sync_parent_dir(&path));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written
    }

    /// The bytes of a stored file, unless it is missing or damaged.
    pub(crate) fn read(&self, sha256: &str) -> Result<Vec<u8>, String> {
        if !is_sha256(sha256) {
            return Err("invalid stored file reference".into());
        }
        let bytes = fs::read(self.root.join(sha256))
            .map_err(|_| "The file is no longer stored in this workspace.".to_string())?;
        if self::sha256(&bytes) != sha256 {
            return Err("The stored file is damaged.".into());
        }
        Ok(bytes)
    }

    /// Delete everything that is not in the set `referenced` returns.
    pub(crate) fn collect(
        &self,
        referenced: impl FnOnce() -> Result<BTreeSet<String>, String>,
    ) -> Result<(), String> {
        let _changing = self.change();
        let entries = match fs::read_dir(self.root.as_path()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("read stored files failed: {error}")),
        };
        let referenced = referenced()?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("read stored file failed: {error}"))?;
            let kept = entry
                .file_name()
                .to_str()
                .is_some_and(|name| referenced.contains(name));
            if !kept && entry.file_type().is_ok_and(|kind| kind.is_file()) {
                fs::remove_file(entry.path())
                    .map_err(|error| format!("delete unused stored file failed: {error}"))?;
            }
        }
        Ok(())
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

#[cfg(test)]
mod tests;
