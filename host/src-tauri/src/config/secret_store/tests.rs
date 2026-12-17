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
