//! What one stored entry of an app contains, for the owner who decides about
//! access to it. Read-only, bounded, and never served to an app.

use std::path::{Component, Path};

use app_host_kernel::ids::AppId;
use app_host_kernel::JsonObject;
use serde::Serialize;
use serde_json::Value;

use super::{ManagedDataStore, ManagedDataV2Envelope, STORE_VERSION, V2_STORE_VERSION};
use crate::atomic_json::load_json_document;

const MAX_FIELDS: usize = 8;
const MAX_NAME_CHARS: usize = 64;
const MAX_VALUE_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub(crate) enum StoredEntry {
    Found {
        fields: Vec<StoredField>,
        /// Fields that are not shown: beyond the bound, or nested values.
        omitted: usize,
        /// Size of a document's content, which is not shown.
        content_bytes: Option<u64>,
    },
    /// The host stores no such entry now.
    Missing,
    /// The host cannot tell now: the store is in use or unreadable, or the id
    /// does not name an entry.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct StoredField {
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) truncated: bool,
}

struct EntryId<'a> {
    app_id: AppId,
    collection: &'a str,
    document: bool,
    key: &'a str,
}

impl ManagedDataStore {
    /// Describe the entry behind an `app-data:<app>:<collection>:record:<key>`
    /// or `…:document:<key>` resource. Never waits for another operation.
    pub(crate) fn describe_entry(&self, resource_id: &str) -> StoredEntry {
        parse(resource_id)
            .and_then(|entry| self.read_entry(&entry).ok())
            .unwrap_or(StoredEntry::Unavailable)
    }

    fn read_entry(&self, entry: &EntryId<'_>) -> Result<StoredEntry, String> {
        let app_id = &entry.app_id;
        let operation_lock = self.operation_lock(app_id)?;
        let _operation = operation_lock
            .try_lock()
            .map_err(|_| "managed data is in use".to_string())?;
        self.reject_linked_app_path(app_id)?;
        self.reject_v2_links(app_id)?;
        let v2: Option<ManagedDataV2Envelope> =
            load_json_document(&self.v2_path(app_id), "managed data v2")?;
        let (collections, documents) = if let Some(state) = v2 {
            require_version(state.version, V2_STORE_VERSION)?;
            (state.collections, state.documents)
        } else if let Some(state) = self.load_document(&self.path(app_id), "managed data")? {
            require_version(state.version, STORE_VERSION)?;
            (state.collections, Default::default())
        } else {
            return Ok(StoredEntry::Missing);
        };
        let found = if entry.document {
            documents
                .get(entry.collection)
                .and_then(|documents| documents.get(entry.key))
                .map(|document| describe(&document.metadata, Some(document.content_length)))
        } else {
            collections
                .get(entry.collection)
                .and_then(|records| records.get(entry.key))
                .map(|record| describe(&record.value, None))
        };
        Ok(found.unwrap_or(StoredEntry::Missing))
    }
}

/// The id may come from an app's input, and its app id becomes a directory.
fn parse(resource_id: &str) -> Option<EntryId<'_>> {
    let mut parts = resource_id.strip_prefix("app-data:")?.split(':');
    let (app, collection, kind, key) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let mut components = Path::new(app).components();
    let plain = matches!(components.next(), Some(Component::Normal(name)) if name == app)
        && components.next().is_none()
        && !app.contains(['/', '\\']);
    if !plain || parts.next().is_some() {
        return None;
    }
    let document = match kind {
        "record" => false,
        "document" => true,
        _ => return None,
    };
    Some(EntryId {
        app_id: AppId::new(app),
        collection,
        document,
        key,
    })
}

fn require_version(found: u32, expected: u32) -> Result<(), String> {
    (found == expected)
        .then_some(())
        .ok_or_else(|| format!("unsupported managed-data store version {found}"))
}

fn describe(value: &JsonObject, content_bytes: Option<u64>) -> StoredEntry {
    let fields: Vec<StoredField> = value
        .iter()
        .filter_map(|(name, value)| {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                Value::Bool(true) => "yes".into(),
                Value::Bool(false) => "no".into(),
                Value::Null => "not set".into(),
                Value::Array(_) | Value::Object(_) => return None,
            };
            let (value, truncated) = one_line(&text, MAX_VALUE_CHARS);
            let (mut name, cut) = one_line(name, MAX_NAME_CHARS);
            if cut {
                name.push('…');
            }
            Some(StoredField {
                name,
                value,
                truncated,
            })
        })
        .take(MAX_FIELDS)
        .collect();
    StoredEntry::Found {
        omitted: value.len() - fields.len(),
        fields,
        content_bytes,
    }
}

/// Stored text must not be able to imitate the dialog around it: line breaks
/// become spaces, and characters that hide or reorder text become visible.
fn one_line(text: &str, limit: usize) -> (String, bool) {
    let mut chars = text.chars();
    let shown = chars
        .by_ref()
        .take(limit)
        .map(|c| match c {
            '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' => ' ',
            '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect();
    (shown, chars.next().is_some())
}

#[cfg(test)]
mod tests;
