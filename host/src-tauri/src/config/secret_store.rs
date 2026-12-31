//! Host secret storage: the OS-protected store behind a status-only index,
//! and the in-memory store used by tests and `HostConfigService::default()`.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;

use app_host_kernel::ids::{AppId, SecretName, SecretRef};

use crate::atomic_json::{persist_json_document, standard_writer, AtomicJsonError};

#[cfg(all(not(test), not(target_os = "linux")))]
use keyring::{Entry, Error};
#[cfg(all(not(test), target_os = "linux"))]
use keyring_core::{api::CredentialStoreApi, Entry, Error};

/// Port for host secret storage, designed for a future OS keyring adapter.
/// Every operation is keyed by `SecretRef` (owner app + local name).
/// Mutation failures must leave the stored value unchanged.
pub trait SecretStorage: Send {
    fn read(&self, ref_: &SecretRef) -> Result<Option<String>, String>;
    fn write(&mut self, ref_: &SecretRef, value: String) -> Result<(), String>;
    fn check(&self, ref_: &SecretRef) -> Result<bool, String>;
    fn clear(&mut self, ref_: &SecretRef) -> Result<(), String>;
    /// Return all stored entries for bootstrap/rehydration.
    fn all(&self) -> Result<Vec<(SecretRef, String)>, String>;
    /// Fail when no value could be stored, without storing one.
    fn probe(&self) -> Result<(), String> {
        Ok(())
    }
}

pub(super) fn restore_secret_values(
    secrets: &mut dyn SecretStorage,
    cleared: Vec<(SecretRef, Option<String>)>,
) -> Vec<String> {
    cleared
        .into_iter()
        .filter_map(|(ref_, value)| {
            value.and_then(|value| {
                secrets
                    .write(&ref_, value)
                    .err()
                    .map(|error| format!("{}/{}: {error}", ref_.owner, ref_.name))
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretReferenceEntry {
    owner: String,
    name: String,
    status: SecretReferenceStatus,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SecretReferenceStatus {
    Stored,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretReferenceDocument {
    version: u32,
    secrets: Vec<SecretReferenceEntry>,
}

trait CredentialBackend: Send + Sync {
    fn read(&self, account: &str) -> Result<Option<String>, String>;
    fn write(&self, account: &str, value: &str) -> Result<(), String>;
    fn clear(&self, account: &str) -> Result<(), String>;
}

#[cfg(not(test))]
struct OsCredentialBackend;

#[cfg(not(test))]
impl OsCredentialBackend {
    fn entry(account: &str) -> Result<Entry, String> {
        #[cfg(target_os = "linux")]
        let entry = dbus_secret_service_keyring_store::Store::new()
            .and_then(|store| store.build("ai-app-host", account, None));
        #[cfg(not(target_os = "linux"))]
        let entry = Entry::new("ai-app-host", account);
        entry.map_err(|error| format!("open OS credential failed: {error}"))
    }
}

#[cfg(not(test))]
impl CredentialBackend for OsCredentialBackend {
    fn read(&self, account: &str) -> Result<Option<String>, String> {
        match Self::entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(format!("read OS credential failed: {error}")),
        }
    }

    fn write(&self, account: &str, value: &str) -> Result<(), String> {
        Self::entry(account)?
            .set_password(value)
            .map_err(|error| format!("write OS credential failed: {error}"))
    }

    fn clear(&self, account: &str) -> Result<(), String> {
        match Self::entry(account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("delete OS credential failed: {error}")),
        }
    }
}

/// Splits a value that the credential store takes only in pieces. Windows
/// refuses more than 2560 bytes, and a sign-in is often longer. The entry then
/// names the set of pieces, so a write cut off halfway leaves the old value.
#[cfg(any(windows, test))]
struct LongValues<B> {
    backend: B,
    max_units: usize,
}

#[cfg(any(windows, test))]
const PIECES: char = '\u{1}';

#[cfg(any(windows, test))]
impl<B: CredentialBackend> LongValues<B> {
    /// The entries behind `entry`, when it names pieces.
    fn pieces(account: &str, entry: &str) -> Option<Vec<String>> {
        let (set, count) = entry.strip_prefix(PIECES)?.split_once(' ')?;
        let count: usize = count.parse().ok()?;
        Some(
            (0..count)
                .map(|index| format!("{account}-{set}-{index}"))
                .collect(),
        )
    }

    fn clear_pieces(&self, account: &str, entry: Option<&str>) -> Result<(), String> {
        entry
            .and_then(|entry| Self::pieces(account, entry))
            .into_iter()
            .flatten()
            .try_for_each(|piece| self.backend.clear(&piece))
    }
}

#[cfg(any(windows, test))]
impl<B: CredentialBackend> CredentialBackend for LongValues<B> {
    fn read(&self, account: &str) -> Result<Option<String>, String> {
        let Some(entry) = self.backend.read(account)? else {
            return Ok(None);
        };
        match Self::pieces(account, &entry) {
            // A missing piece makes the whole value useless.
            Some(pieces) => pieces
                .iter()
                .map(|piece| self.backend.read(piece))
                .collect(),
            None => Ok(Some(entry)),
        }
    }

    fn write(&self, account: &str, value: &str) -> Result<(), String> {
        let old = self.backend.read(account)?;
        if value.encode_utf16().count() <= self.max_units {
            self.backend.write(account, value)?;
        } else {
            let mut pieces = vec![String::new()];
            let mut units = 0;
            for character in value.chars() {
                units += character.len_utf16();
                if units > self.max_units {
                    pieces.push(String::new());
                    units = character.len_utf16();
                }
                pieces.last_mut().expect("never empty").push(character);
            }
            let entry = format!("{PIECES}{} {}", uuid::Uuid::new_v4().simple(), pieces.len());
            let accounts = Self::pieces(account, &entry).expect("written above");
            let written = accounts
                .iter()
                .zip(&pieces)
                .try_for_each(|(piece, text)| self.backend.write(piece, text))
                .and_then(|()| self.backend.write(account, &entry));
            if let Err(error) = written {
                let _ = self.clear_pieces(account, Some(&entry));
                return Err(error);
            }
        }
        if let Err(error) = self.clear_pieces(account, old.as_deref()) {
            eprintln!("could not remove a replaced credential: {error}");
        }
        Ok(())
    }

    fn clear(&self, account: &str) -> Result<(), String> {
        let old = self.backend.read(account)?;
        self.clear_pieces(account, old.as_deref())?;
        self.backend.clear(account)
    }
}

#[cfg(test)]
struct OsCredentialBackend;

#[cfg(test)]
impl CredentialBackend for OsCredentialBackend {
    fn read(&self, account: &str) -> Result<Option<String>, String> {
        Ok(test_credentials().lock().unwrap().get(account).cloned())
    }

    fn write(&self, account: &str, value: &str) -> Result<(), String> {
        test_credentials()
            .lock()
            .unwrap()
            .insert(account.to_string(), value.to_string());
        Ok(())
    }

    fn clear(&self, account: &str) -> Result<(), String> {
        test_credentials().lock().unwrap().remove(account);
        Ok(())
    }
}

#[cfg(test)]
fn test_credentials() -> &'static std::sync::Mutex<BTreeMap<String, String>> {
    static CREDENTIALS: std::sync::OnceLock<std::sync::Mutex<BTreeMap<String, String>>> =
        std::sync::OnceLock::new();
    CREDENTIALS.get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
}

/// Status-only JSON index backed by Windows Credential Manager, macOS
/// Keychain, or Linux Secret Service. No secret value is serialized here.
pub struct OsProtectedSecretStore {
    path: PathBuf,
    namespace: String,
    refs: BTreeSet<SecretRef>,
    backend: Box<dyn CredentialBackend>,
}

impl OsProtectedSecretStore {
    pub fn new(path: PathBuf) -> Result<Self, String> {
        let namespace = path.display().to_string();
        Self::with_namespace(path, namespace)
    }

    pub fn with_namespace(path: PathBuf, namespace: String) -> Result<Self, String> {
        #[cfg(windows)]
        let backend = LongValues {
            backend: OsCredentialBackend,
            // 2560 bytes of UTF-16, less some room.
            max_units: 1200,
        };
        #[cfg(not(windows))]
        let backend = OsCredentialBackend;
        Self::with_backend(path, namespace, Box::new(backend))
    }

    fn with_backend(
        path: PathBuf,
        namespace: String,
        backend: Box<dyn CredentialBackend>,
    ) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create secret store directory failed: {error}"))?;
        }
        let mut store = Self {
            path: path.clone(),
            namespace,
            refs: BTreeSet::new(),
            backend,
        };
        if !path.exists() {
            store.persist().map_err(AtomicJsonError::into_message)?;
            return Ok(store);
        }
        let raw = fs::read_to_string(&path)
            .map_err(|error| format!("read secret reference store failed: {error}"))?;
        let value: Value = serde_json::from_str(&raw).map_err(|error| {
            format!(
                "parse secret reference store failed; preserved '{}': {error}",
                path.display()
            )
        })?;
        match value.get("version").and_then(Value::as_u64) {
            Some(2) => {
                let document: SecretReferenceDocument = serde_json::from_value(value)
                    .map_err(|error| format!("parse secret reference store failed: {error}"))?;
                for entry in document.secrets {
                    store.refs.insert(SecretRef {
                        owner: AppId::new(entry.owner),
                        name: SecretName::new(entry.name),
                    });
                }
            }
            other => {
                return Err(format!(
                    "unsupported secret reference store version: {other:?}"
                ))
            }
        }
        Ok(store)
    }

    fn persist(&self) -> Result<(), AtomicJsonError> {
        let entries: Vec<SecretReferenceEntry> = self
            .refs
            .iter()
            .map(|ref_| SecretReferenceEntry {
                owner: ref_.owner.as_str().to_string(),
                name: ref_.name.as_str().to_string(),
                status: SecretReferenceStatus::Stored,
            })
            .collect();
        persist_json_document(
            &self.path,
            &SecretReferenceDocument {
                version: 2,
                secrets: entries,
            },
            "secret store",
            standard_writer().as_ref(),
        )
    }

    fn account(&self, ref_: &SecretRef) -> String {
        let identity = format!("{}\0{}\0{}", self.namespace, ref_.owner, ref_.name);
        format!("secret-{:x}", sha2::Sha256::digest(identity.as_bytes()))
    }
}

impl SecretStorage for OsProtectedSecretStore {
    fn probe(&self) -> Result<(), String> {
        self.backend
            .read(&format!("{}:availability-probe", self.namespace))
            .map(|_| ())
    }

    fn read(&self, ref_: &SecretRef) -> Result<Option<String>, String> {
        if !self.refs.contains(ref_) {
            return Ok(None);
        }
        self.backend.read(&self.account(ref_))
    }

    fn write(&mut self, ref_: &SecretRef, value: String) -> Result<(), String> {
        let account = self.account(ref_);
        let previous = self.backend.read(&account)?;
        let was_indexed = self.refs.contains(ref_);
        self.backend.write(&account, &value)?;
        self.refs.insert(ref_.clone());
        if let Err(error) = self.persist() {
            if error.is_indeterminate() {
                return Err(error.into_message());
            }
            // Compensation is best effort. Propagating its failure with `?`
            // discarded the original persist error and returned before the
            // index was put back, leaving the on-disk index and the OS keyring
            // disagreeing about whether the secret exists.
            if !was_indexed {
                self.refs.remove(ref_);
            }
            let rollback = match previous {
                Some(previous) => self.backend.write(&account, &previous),
                None => self.backend.clear(&account),
            };
            let message = error.into_message();
            return Err(match rollback {
                Ok(()) => message,
                Err(rollback_error) => format!(
                    "{message}; restoring the previous credential also failed: {rollback_error}"
                ),
            });
        }
        Ok(())
    }

    fn check(&self, ref_: &SecretRef) -> Result<bool, String> {
        Ok(self.refs.contains(ref_) && self.backend.read(&self.account(ref_))?.is_some())
    }

    fn clear(&mut self, ref_: &SecretRef) -> Result<(), String> {
        let account = self.account(ref_);
        if !self.refs.contains(ref_) {
            // Nothing was stored under this name as far as Kestral knows. A
            // computer without a credential store must still be able to remove
            // an app that never had a key; an orphan of an interrupted write
            // is removed where the store answers.
            if let Err(error) = self.backend.clear(&account) {
                eprintln!("clearing a credential that is not stored: {error}");
            }
            return Ok(());
        }
        let previous = self.backend.read(&account)?;
        self.backend.clear(&account)?;
        self.refs.remove(ref_);
        if let Err(error) = self.persist() {
            if error.is_indeterminate() {
                return Err(error.into_message());
            }
            // Restore the index first, then the credential: a `?` on the
            // credential write used to skip the index restore entirely, so a
            // failed rollback left the index claiming the secret was gone
            // while the keyring still held it.
            self.refs.insert(ref_.clone());
            let rollback = match previous {
                Some(value) => self.backend.write(&account, &value),
                None => Ok(()),
            };
            let message = error.into_message();
            return Err(match rollback {
                Ok(()) => message,
                Err(rollback_error) => format!(
                    "{message}; restoring the cleared credential also failed: {rollback_error}"
                ),
            });
        }
        Ok(())
    }

    fn all(&self) -> Result<Vec<(SecretRef, String)>, String> {
        // A ref can be indexed without a live OS credential — e.g. a connector
        // whose key was cleared while its index entry lingered, or a
        // credential the OS store lost. Skip those rather than failing the
        // whole rehydration: one stale entry must not block bootstrap of every
        // other secret (which in turn gates third-party app reactivation). A
        // genuine backend read error still propagates.
        let mut entries = Vec::new();
        for ref_ in &self.refs {
            if let Some(value) = self.backend.read(&self.account(ref_))? {
                entries.push((ref_.clone(), value));
            }
        }
        Ok(entries)
    }
}

pub(crate) fn clear_all_indexed_secrets(path: PathBuf, namespace: String) -> Result<(), String> {
    let mut store = OsProtectedSecretStore::with_namespace(path, namespace)?;
    let refs: Vec<SecretRef> = store.refs.iter().cloned().collect();
    for ref_ in refs {
        store.clear(&ref_).map_err(|error| {
            format!(
                "clear protected secret '{}/{}' failed: {error}",
                ref_.owner, ref_.name
            )
        })?;
    }
    Ok(())
}

/// In-memory secret store for tests and `HostConfigService::default()`.
#[derive(Debug)]
pub struct InMemorySecretStore {
    secrets: BTreeMap<SecretRef, String>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self {
            secrets: BTreeMap::new(),
        }
    }
}

impl Default for InMemorySecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStorage for InMemorySecretStore {
    fn read(&self, ref_: &SecretRef) -> Result<Option<String>, String> {
        Ok(self.secrets.get(ref_).cloned())
    }

    fn write(&mut self, ref_: &SecretRef, value: String) -> Result<(), String> {
        self.secrets.insert(ref_.clone(), value);
        Ok(())
    }

    fn check(&self, ref_: &SecretRef) -> Result<bool, String> {
        Ok(self.secrets.contains_key(ref_))
    }

    fn clear(&mut self, ref_: &SecretRef) -> Result<(), String> {
        self.secrets.remove(ref_);
        Ok(())
    }

    fn all(&self) -> Result<Vec<(SecretRef, String)>, String> {
        Ok(self
            .secrets
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }
}

pub(super) fn secret_store_path(config_path: &Path) -> PathBuf {
    if config_path.file_name().and_then(|name| name.to_str()) == Some("host-config.json") {
        return config_path.with_file_name("host-secrets.json");
    }
    let stem = config_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("host-config");
    config_path.with_file_name(format!("{stem}-secrets.json"))
}

/// Validate a persisted secret reference index without opening OS credentials.
pub(super) fn validate_reference_document(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let document: SecretReferenceDocument =
        serde_json::from_slice(&fs::read(path).map_err(|error| {
            format!(
                "read secret reference store '{}' failed: {error}",
                path.display()
            )
        })?)
        .map_err(|error| format!("parse secret reference store failed: {error}"))?;
    if document.version != 2 {
        return Err(format!(
            "unsupported secret reference store version: {}",
            document.version
        ));
    }
    let mut identities = BTreeSet::new();
    for secret in document.secrets {
        if secret.owner.is_empty() || secret.name.is_empty() {
            return Err("secret reference identity cannot be empty".into());
        }
        if !identities.insert((secret.owner, secret.name)) {
            return Err("secret reference store contains a duplicate identity".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
