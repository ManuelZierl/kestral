use super::*;

fn temp_secrets_path() -> PathBuf {
    std::env::temp_dir().join(format!("host-secrets-{}.json", uuid::Uuid::new_v4()))
}

fn owner_ref(local_name: &str) -> SecretRef {
    SecretRef {
        owner: AppId::new("llm-provider"),
        name: SecretName::new(local_name),
    }
}

#[test]
fn secret_namespace_survives_secret_store_path_moves() {
    let path1 = temp_secrets_path();
    let path2 = temp_secrets_path();
    let ref_ = owner_ref("api-key");
    let mut store1 =
        OsProtectedSecretStore::with_namespace(path1.clone(), "stable-profile-id".into()).unwrap();
    store1.write(&ref_, "secret-value".into()).unwrap();

    std::fs::copy(&path1, &path2).unwrap();
    let store2 =
        OsProtectedSecretStore::with_namespace(path2.clone(), "stable-profile-id".into()).unwrap();

    assert_eq!(store2.read(&ref_).unwrap(), Some("secret-value".into()));
}

#[test]
fn clearing_all_indexed_secrets_removes_the_protected_credentials() {
    let secrets_path = temp_secrets_path();
    let namespace = format!("reset-test-{}", uuid::Uuid::new_v4());
    let ref_ = owner_ref("reset-secret");
    let account = {
        let mut store =
            OsProtectedSecretStore::with_namespace(secrets_path.clone(), namespace.clone())
                .unwrap();
        store.write(&ref_, "sensitive".into()).unwrap();
        let account = store.account(&ref_);
        assert_eq!(
            store.backend.read(&account).unwrap().as_deref(),
            Some("sensitive")
        );
        account
    };

    clear_all_indexed_secrets(secrets_path.clone(), namespace).unwrap();

    assert!(OsCredentialBackend.read(&account).unwrap().is_none());
    let raw = std::fs::read_to_string(&secrets_path).unwrap();
    assert!(raw.contains("\"secrets\": []"));
    std::fs::remove_file(secrets_path).unwrap();
}

struct NoCredentialStore;

impl CredentialBackend for NoCredentialStore {
    fn read(&self, _account: &str) -> Result<Option<String>, String> {
        Err("no store".into())
    }
    fn write(&self, _account: &str, _value: &str) -> Result<(), String> {
        Err("no store".into())
    }
    fn clear(&self, _account: &str) -> Result<(), String> {
        Err("no store".into())
    }
}

/// An app that never stored a key is removable on a computer without a
/// credential store, but a key that is stored must not be reported as gone.
#[test]
fn clearing_needs_the_credential_store_only_for_a_stored_secret() {
    let directory = std::env::temp_dir().join(format!("secret-clear-{}", uuid::Uuid::new_v4()));
    let mut store = OsProtectedSecretStore::with_backend(
        directory.join("secrets.json"),
        "clear-test".into(),
        Box::new(NoCredentialStore),
    )
    .unwrap();
    let ref_ = SecretRef {
        owner: AppId::new("com.example.app"),
        name: SecretName::new("api_key"),
    };
    store.clear(&ref_).unwrap();
    store.refs.insert(ref_.clone());
    assert!(store.clear(&ref_).is_err());
    assert!(store.refs.contains(&ref_));
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn a_value_too_long_for_one_entry_is_kept_in_pieces() {
    let account = uuid::Uuid::new_v4().to_string();
    let entries = || -> Vec<String> {
        let all = test_credentials().lock().unwrap();
        all.iter()
            .filter(|(name, _)| name.starts_with(&account))
            .map(|(_, value)| value.clone())
            .collect()
    };
    let store = LongValues {
        backend: OsCredentialBackend,
        max_units: 10,
    };
    let long = "0123456789-ä😀-".repeat(4);
    for (value, count) in [
        ("short", 1),
        (long.as_str(), 7),
        (&long[..13], 3),
        ("0123456789", 1),
    ] {
        store.write(&account, value).unwrap();
        assert_eq!(store.read(&account).unwrap().as_deref(), Some(value));
        assert_eq!(entries().len(), count, "{value}");
    }
    store.write(&account, &long).unwrap();
    let units = |entry: &String| entry.encode_utf16().count();
    assert!(entries().iter().filter(|entry| units(entry) <= 10).count() == 6);
    store.clear(&account).unwrap();
    assert!(entries().is_empty());
    assert_eq!(store.read(&account).unwrap(), None);
}
