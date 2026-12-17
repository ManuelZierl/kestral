//! Contract tests for the provider credential component. Each operation gets
//! only a secret backend, resolved profiles or connector settings, and (for
//! broker projection) a kernel.
use super::*;
use crate::config::tests::SilentChrome;
use crate::config::{ConnectorKind, HostConfigService, InMemorySecretStore, LlmEgressZone};

fn profile(id: &str, api_key: Option<&str>, oauth: Option<&str>) -> LlmProfileRuntime {
    LlmProfileRuntime {
        connector_id: id.into(),
        kind: if oauth.is_some() {
            ConnectorKind::OpenaiCodex
        } else {
            ConnectorKind::Openai
        },
        base_url: "https://api.example.com/v1".into(),
        egress_zone: LlmEgressZone::Cloud,
        default_model: "model".into(),
        default_variant: None,
        default_text_verbosity: None,
        api_key_secret_ref: api_key.map(Into::into),
        oauth_secret_ref: oauth.map(Into::into),
    }
}

fn connector(kind: ConnectorKind, refs: &[(&str, &str)]) -> ConnectorConfig {
    ConnectorConfig {
        kind,
        base_url: kind.defaults().base_url.into(),
        default_model: "model".into(),
        default_variant: None,
        default_text_verbosity: None,
        secret_refs: refs
            .iter()
            .map(|(kind, name)| (kind.to_string(), name.to_string()))
            .collect(),
    }
}

fn store(entries: &[(&str, &str)]) -> InMemorySecretStore {
    let mut store = InMemorySecretStore::new();
    for (name, value) in entries {
        store.write(&stored_ref(name), value.to_string()).unwrap();
    }
    store
}

fn oauth(access: &str) -> String {
    format!(r#"{{"type":"oauth","access":"{access}","refresh":"r","expires":1}}"#)
}

fn provider_kernel() -> Kernel {
    let mut kernel = Kernel::new(Arc::new(SilentChrome));
    crate::llm_provider::install_llm_provider(
        &mut kernel,
        Arc::new(Mutex::new(HostConfigService::default())),
    )
    .unwrap();
    kernel
}

fn brokered(kernel: &Kernel, name: SecretName) -> Option<String> {
    kernel
        .secret_resolver_for(&provider_owner())
        .unwrap()
        .resolve(&name)
        .ok()
        .map(str::to_string)
}

#[test]
fn rotation_locks_are_shared_per_profile_and_released_when_unused() {
    let mut locks = OAuthRotationLocks::default();
    let first = locks.lock("llm-provider/a");
    let same = locks.lock("llm-provider/a");
    let other = locks.lock("llm-provider/b");
    assert!(Arc::ptr_eq(&first, &same));
    let held = first.lock().unwrap();
    assert!(same.try_lock().is_err());
    assert!(other.try_lock().is_ok());
    drop(held);
    drop((first, same, other));
    locks.lock("llm-provider/c");
    assert_eq!(locks.0.len(), 1);
}

#[test]
fn require_current_fails_closed_on_profile_or_credential_change() {
    let captured = profile("llm-provider/a", Some("key-a"), None);
    let secrets = store(&[("key-a", "k1")]);
    require_current(&secrets, &captured, &captured, Some("k1")).unwrap();
    assert_eq!(
        require_current(&secrets, &captured, &captured, Some("k0")).unwrap_err(),
        "provider credential changed during operation"
    );
    assert_eq!(
        require_current(&secrets, &captured, &captured, None).unwrap_err(),
        "provider credential changed during operation"
    );
    let moved = LlmProfileRuntime {
        base_url: "https://other.example.com/v1".into(),
        ..captured.clone()
    };
    assert_eq!(
        require_current(&secrets, &moved, &captured, Some("k1")).unwrap_err(),
        "provider profile changed during operation"
    );
    // A keyless profile has no stored credential to compare.
    let keyless = profile("llm-provider/local", None, None);
    require_current(&secrets, &keyless, &keyless, None).unwrap();
}

#[test]
fn oauth_credentials_round_trip_canonically_and_need_an_oauth_reference() {
    let codex = profile("llm-provider/codex", None, Some("codex-login"));
    let mut secrets = store(&[]);
    assert_eq!(read_oauth(&secrets, &codex).unwrap(), None);

    let spaced = r#"{ "expires": 1, "refresh": "r", "access": "a1", "type": "oauth" }"#;
    write_oauth(&mut secrets, &codex, spaced).unwrap();
    let canonical = OAuthCredential::parse_serialized(spaced)
        .unwrap()
        .serialize()
        .unwrap();
    assert_eq!(
        read_oauth(&secrets, &codex).unwrap(),
        Some(canonical.clone())
    );

    assert!(write_oauth(&mut secrets, &codex, "not a credential").is_err());
    assert_eq!(read_oauth(&secrets, &codex).unwrap(), Some(canonical));

    let keyed = profile("llm-provider/a", Some("key-a"), None);
    let expected = "LLM profile 'llm-provider/a' has no OAuth secret reference";
    assert_eq!(read_oauth(&secrets, &keyed).unwrap_err(), expected);
    assert_eq!(
        write_oauth(&mut secrets, &keyed, &oauth("a")).unwrap_err(),
        expected
    );
}

#[test]
fn oauth_login_is_required_only_for_oauth_kinds() {
    let id = "llm-provider/codex";
    let codex = connector(ConnectorKind::OpenaiCodex, &[("oauth", "codex-login")]);
    let local = connector(ConnectorKind::Ollama, &[]);
    require_oauth_login(&store(&[]), id, &local).unwrap();
    assert!(require_oauth_login(&store(&[]), id, &codex)
        .unwrap_err()
        .contains("cannot be selected until login completes"));
    assert!(
        require_oauth_login(&store(&[("codex-login", "garbage")]), id, &codex)
            .unwrap_err()
            .contains("has an invalid credential")
    );
    require_oauth_login(&store(&[("codex-login", &oauth("a"))]), id, &codex).unwrap();
}

#[test]
fn broker_projection_publishes_present_credentials_and_clears_stale_ones() {
    let mut kernel = provider_kernel();
    let connectors = BTreeMap::from([
        (
            "llm-provider/a".to_string(),
            connector(ConnectorKind::Openai, &[("api_key", "key-a")]),
        ),
        (
            "llm-provider/b".to_string(),
            connector(ConnectorKind::Openai, &[("api_key", "key-b")]),
        ),
    ]);
    let mut secrets = store(&[("key-a", "sk-a"), ("key-b", "sk-b")]);
    project_profiles(&secrets, &mut kernel, &connectors);
    let key = llm_profile_api_key_secret;
    assert_eq!(
        brokered(&kernel, key("llm-provider/a")).as_deref(),
        Some("sk-a")
    );
    assert_eq!(
        brokered(&kernel, key("llm-provider/b")).as_deref(),
        Some("sk-b")
    );

    // A credential removed from storage must not linger in the broker.
    secrets.clear(&stored_ref("key-b")).unwrap();
    project_profiles(&secrets, &mut kernel, &connectors);
    assert_eq!(brokered(&kernel, key("llm-provider/b")), None);

    clear_profile(&mut kernel, "llm-provider/a");
    assert_eq!(brokered(&kernel, key("llm-provider/a")), None);
}

#[test]
fn active_alias_follows_the_active_profile_credential() {
    let mut kernel = provider_kernel();
    let alias = |kernel: &Kernel| brokered(kernel, active_llm_api_key_secret());
    let keyed = profile("llm-provider/a", Some("key-a"), None);
    let keyless = profile("llm-provider/local", None, None);
    let secrets = store(&[("key-a", "sk-a")]);

    refresh_active_alias(&secrets, &mut kernel, Some(&keyed));
    assert_eq!(alias(&kernel).as_deref(), Some("sk-a"));
    refresh_active_alias(&secrets, &mut kernel, Some(&keyless));
    assert_eq!(alias(&kernel), None);

    sync_active_alias(&secrets, &mut kernel, Some(&keyed)).unwrap();
    assert_eq!(alias(&kernel).as_deref(), Some("sk-a"));
    // A keyless active profile leaves the alias as it was.
    sync_active_alias(&secrets, &mut kernel, Some(&keyless)).unwrap();
    assert_eq!(alias(&kernel).as_deref(), Some("sk-a"));
    // A credential-bearing profile without its credential is an error.
    let missing = profile("llm-provider/b", Some("key-b"), None);
    assert_eq!(
        sync_active_alias(&secrets, &mut kernel, Some(&missing)).unwrap_err(),
        "active LLM profile 'llm-provider/b' requires stored secret 'key-b'"
    );
    sync_active_alias(&secrets, &mut kernel, None).unwrap();
    assert_eq!(alias(&kernel), None);

    refresh_active_alias(&store(&[]), &mut kernel, Some(&keyed));
    assert_eq!(alias(&kernel), None);
}
