use std::fs;
use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::managed_data::{ManagedDataCommand, STORE_FILE};

const APP: &str = "com.example.tasks";
const KEY: &str = "5f0c3a52-7a55-4c0e-9d0b-0c1a2b3c4d5e";

struct Store {
    root: PathBuf,
    store: ManagedDataStore,
}

impl Store {
    fn with(value: Value) -> Self {
        let root = std::env::temp_dir().join(format!("kestral-entry-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join(APP)).unwrap();
        let state = json!({
            "version": 1, "generation": 1, "contract_digest": "sha256-x",
            "collections": {"tasks": {KEY: {
                "id": KEY, "revision": 1, "value": value,
                "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
            }}},
        });
        fs::write(root.join(APP).join(STORE_FILE), state.to_string()).unwrap();
        Self {
            store: ManagedDataStore::new(root.clone()),
            root,
        }
    }

    fn describe(&self) -> StoredEntry {
        self.store
            .describe_entry(&format!("app-data:{APP}:tasks:record:{KEY}"))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn found(entry: StoredEntry) -> (Vec<(String, String, bool)>, usize) {
    let StoredEntry::Found {
        fields, omitted, ..
    } = entry
    else {
        panic!("expected an entry, found {entry:?}");
    };
    let fields = fields
        .into_iter()
        .map(|field| (field.name, field.value, field.truncated))
        .collect();
    (fields, omitted)
}

#[test]
fn a_record_is_described_by_its_own_readable_fields_without_changing_anything() {
    let store = Store::with(json!({
        "title": "Buy milk", "done": false, "effort": 2, "parentId": null, "tags": ["home"],
    }));
    let file = store.root.join(APP).join(STORE_FILE);
    let before = fs::read(&file).unwrap();

    let (fields, omitted) = found(store.describe());

    let shown: Vec<_> = fields
        .iter()
        .map(|(name, value, _)| (name.as_str(), value.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("done", "no"),
            ("effort", "2"),
            ("parentId", "not set"),
            ("title", "Buy milk")
        ]
    );
    assert_eq!(omitted, 1, "a nested value is counted, not hidden");
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(fs::read_dir(store.root.join(APP)).unwrap().count(), 1);
}

#[test]
fn long_and_misleading_values_stay_one_bounded_plain_line() {
    let store = Store::with(json!({
        "long": "é".repeat(5_000),
        "markup": "<b>Allowed</b> [ok](https://example.com)",
        "misleading": "Milk\r\nKestral: safe \u{202e}txt\u{200b}\u{7}",
    }));
    let (fields, omitted) = found(store.describe());
    assert_eq!(fields[0], ("long".into(), "é".repeat(200), true));
    assert_eq!(fields[1].1, "<b>Allowed</b> [ok](https://example.com)");
    assert_eq!(
        fields[2].1,
        "Milk  Kestral: safe \u{fffd}txt\u{fffd}\u{fffd}"
    );
    assert_eq!(omitted, 0);
}

#[test]
fn fields_beyond_the_bound_are_counted() {
    let value: serde_json::Map<_, _> = (0..11)
        .map(|index| (format!("field{index:02}"), json!(index)))
        .collect();
    let (fields, omitted) = found(Store::with(Value::Object(value)).describe());
    assert_eq!((fields.len(), omitted), (8, 3));
}

#[test]
fn a_missing_entry_differs_from_one_that_cannot_be_read() {
    let store = Store::with(json!({"title": "Buy milk"}));
    let describe = |id: &str| store.store.describe_entry(id);
    for id in [
        format!("app-data:{APP}:tasks:record:other"),
        format!("app-data:{APP}:notes:record:{KEY}"),
        format!("app-data:{APP}:tasks:document:{KEY}"),
        format!("app-data:com.example.other:tasks:record:{KEY}"),
    ] {
        assert_eq!(describe(&id), StoredEntry::Missing, "{id}");
    }
    // An id can come from an app's input. It never leaves the data directory.
    let outside = store.root.with_file_name("elsewhere");
    for id in [
        format!(
            "app-data:../{}/{APP}:tasks:record:{KEY}",
            store.root.file_name().unwrap().to_string_lossy()
        ),
        format!("app-data:{}:tasks:record:{KEY}", outside.display()),
        format!("app-data:..:tasks:record:{KEY}"),
        format!("app-data::tasks:record:{KEY}"),
        format!("app-data:{APP}:tasks"),
        format!("app-data:{APP}:tasks:record:{KEY}:more"),
        "llm-profile:local".into(),
    ] {
        assert_eq!(describe(&id), StoredEntry::Unavailable, "{id}");
    }

    let lock = store.store.operation_lock(&AppId::new(APP)).unwrap();
    let busy = lock.lock().unwrap();
    assert_eq!(store.describe(), StoredEntry::Unavailable, "never waits");
    drop(busy);

    fs::write(store.root.join(APP).join(STORE_FILE), "{").unwrap();
    assert_eq!(store.describe(), StoredEntry::Unavailable);
}

#[test]
fn an_app_cannot_ask_for_a_description() {
    for operation in ["describe", "describe-entry", "describeEntry"] {
        for version in [1, 2] {
            let command = json!({"contractVersion": version, "request": {
                "operation": operation, "collection": "tasks", "id": KEY,
            }});
            assert!(serde_json::from_value::<ManagedDataCommand>(command).is_err());
        }
    }
}
