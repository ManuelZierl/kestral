//! Contract tests for endpoint classification and activation policy. They use
//! only the component's inputs: connector settings and host config documents.
use super::*;
use crate::config::default_host_config;
use std::collections::BTreeMap;

fn connector(kind: ConnectorKind, base_url: &str) -> ConnectorConfig {
    ConnectorConfig {
        kind,
        base_url: base_url.into(),
        default_model: "model".into(),
        default_variant: None,
        default_text_verbosity: None,
        secret_refs: BTreeMap::new(),
    }
}

/// A host config whose only profile is `llm-provider/main`, optionally the
/// default and optionally acknowledged for cloud egress.
fn config_with(connector: ConnectorConfig, active: bool, acknowledged: bool) -> HostConfig {
    let mut config = default_host_config();
    config
        .connectors
        .insert("llm-provider/main".into(), connector);
    if active {
        config.host.default_llm_profile = Some("main".into());
    }
    if acknowledged {
        config
            .host
            .cloud_llm_egress_accepted_profiles
            .push("llm-provider/main".into());
    }
    config
}

fn view(kind: ConnectorKind, secret_refs: &[(&str, &str)]) -> ConnectorConfigView {
    ConnectorConfigView {
        id: "llm-provider/main".into(),
        kind,
        base_url: kind.defaults().base_url.into(),
        default_model: "model".into(),
        default_variant: None,
        default_text_verbosity: None,
        secret_refs: secret_refs
            .iter()
            .map(|(kind, name)| (kind.to_string(), name.to_string()))
            .collect(),
    }
}

#[test]
fn cloud_policy_covers_all_provider_kinds_and_generic_loopback_is_local() {
    // Ollama follows the same endpoint classification as OpenAI-compatible
    // profiles: a loopback endpoint is local, a remote host is cloud egress.
    assert!(!connector_is_cloud(&connector(
        ConnectorKind::Ollama,
        "http://127.0.0.1:11434"
    )));
    assert!(connector_is_cloud(&connector(
        ConnectorKind::Ollama,
        "https://remote.example"
    )));
    assert!(!connector_is_cloud(&connector(
        ConnectorKind::OpenAiCompatible,
        "http://127.0.0.1:8080/v1"
    )));
    for base_url in [
        "http://10.1.2.3:8080/v1",
        "http://172.16.0.1:8080/v1",
        "http://192.168.1.2:8080/v1",
        "http://[::1]:8080/v1",
    ] {
        assert!(
            !connector_is_cloud(&connector(ConnectorKind::OpenAiCompatible, base_url)),
            "{base_url}"
        );
    }
    for base_url in [
        "https://10.attacker.example/v1",
        "https://172.16.attacker.example/v1",
        "https://192.168.attacker.example/v1",
    ] {
        assert!(
            connector_is_cloud(&connector(ConnectorKind::OpenAiCompatible, base_url)),
            "{base_url}"
        );
    }
    assert!(connector_is_cloud(&connector(
        ConnectorKind::OpenAiCompatible,
        "https://remote.example/v1"
    )));
    for kind in [
        ConnectorKind::Openai,
        ConnectorKind::Anthropic,
        ConnectorKind::AnthropicOauth,
        ConnectorKind::OpenaiCodex,
        ConnectorKind::GithubCopilot,
        ConnectorKind::Openrouter,
        ConnectorKind::Google,
        ConnectorKind::Mistral,
        ConnectorKind::AmazonBedrock,
    ] {
        assert!(connector_is_cloud(&connector(
            kind,
            "http://localhost:8080"
        )));
    }
}

#[test]
fn local_endpoint_classification_rejects_deceptive_private_ip_hostnames() {
    assert!(is_local_base_url("http://127.0.0.1:11434"));
    assert!(is_local_base_url("http://10.0.0.5:8000/v1"));
    assert!(is_local_base_url("http://172.16.0.1:8000/v1"));
    assert!(is_local_base_url("http://192.168.1.20:8000/v1"));
    assert!(is_local_base_url("http://[::1]:11434"));
    assert!(is_local_base_url("http://[fd00::1]:8000/v1"));
    assert!(is_local_base_url("http://localhost:11434"));
    assert!(is_local_base_url("http://workstation.local:11434"));

    assert!(!is_local_base_url("https://10.evil.com/v1"));
    assert!(!is_local_base_url("https://192.168.evil.com/v1"));
    assert!(!is_local_base_url("https://172.16.evil.com/v1"));
    assert!(!is_local_base_url("https://api.openai.com/v1"));
}

#[test]
fn local_classification_covers_dns_names_and_ipv6_ranges() {
    for local in [
        "http://LOCALHOST:11434",
        "http://localhost.:11434",
        "http://gpu-box.local:11434",
        "http://0.0.0.0:11434",
        "http://169.254.10.1:11434",
        "http://[fe80::1]:11434",
    ] {
        assert!(is_local_base_url(local), "{local}");
    }
    for remote in [
        "http://ollama.example.com:11434",
        "http://local.example.com",
        "http://localhost.example.com",
        "http://[2001:db8::1]:11434",
        "http://8.8.8.8:11434",
        "not a url",
        "file:///tmp/socket",
    ] {
        assert!(!is_local_base_url(remote), "{remote}");
    }
    // A remote Ollama is cloud egress even though the kind is usually local.
    assert!(connector_is_cloud(&connector(
        ConnectorKind::Ollama,
        "http://ollama.example.com:11434"
    )));
    assert!(!connector_is_cloud(&connector(
        ConnectorKind::Ollama,
        "http://gpu-box.local:11434"
    )));
}

#[test]
fn runtime_base_url_normalizes_what_the_worker_receives() {
    assert_eq!(
        runtime_base_url(ConnectorKind::Ollama, "http://localhost:11434/"),
        "http://localhost:11434/v1"
    );
    assert_eq!(
        runtime_base_url(ConnectorKind::Ollama, "http://localhost:11434/v1/"),
        "http://localhost:11434/v1"
    );
    assert_eq!(
        runtime_base_url(ConnectorKind::OpenAiCompatible, "http://host:8080/v1//"),
        "http://host:8080/v1"
    );
    // Codex always talks to its fixed backend, whatever the stored URL says.
    assert_eq!(
        runtime_base_url(ConnectorKind::OpenaiCodex, "https://attacker.example"),
        ConnectorKind::OpenaiCodex.defaults().base_url
    );
}

#[test]
fn active_connector_id_joins_provider_and_profile() {
    let mut config = default_host_config();
    assert_eq!(active_llm_connector_id(&config), None);
    config.host.default_llm_profile = Some("work".into());
    assert_eq!(
        active_llm_connector_id(&config).as_deref(),
        Some("llm-provider/work")
    );
}

#[test]
fn activating_a_cloud_profile_requires_consent_bound_to_its_endpoint() {
    let none = default_host_config();
    let cloud = || {
        connector(
            ConnectorKind::OpenAiCompatible,
            "https://api.example.com/v1",
        )
    };

    // No default, or a local default, needs no egress consent.
    validate_cloud_llm_activation_change(&none, &none).unwrap();
    let local = config_with(
        connector(ConnectorKind::Ollama, "http://localhost:11434"),
        true,
        false,
    );
    validate_cloud_llm_activation_change(&none, &local).unwrap();

    // Newly selecting an unacknowledged cloud profile is refused; an
    // acknowledged one is allowed.
    let error = validate_cloud_llm_activation_change(&none, &config_with(cloud(), true, false))
        .unwrap_err();
    assert!(
        error.contains("acknowledge the data-egress policy"),
        "{error}"
    );
    validate_cloud_llm_activation_change(&none, &config_with(cloud(), true, true)).unwrap();

    // An already-active unacknowledged cloud default stays usable only while
    // it still points at the same kind and runtime endpoint.
    let active = config_with(cloud(), true, false);
    let same_endpoint = config_with(
        connector(
            ConnectorKind::OpenAiCompatible,
            "https://api.example.com/v1/",
        ),
        true,
        false,
    );
    validate_cloud_llm_activation_change(&active, &same_endpoint).unwrap();
    let moved = config_with(
        connector(
            ConnectorKind::OpenAiCompatible,
            "https://other.example.com/v1",
        ),
        true,
        false,
    );
    assert!(validate_cloud_llm_activation_change(&active, &moved).is_err());
    let rekinded = config_with(
        connector(ConnectorKind::Openai, "https://api.example.com/v1"),
        true,
        false,
    );
    assert!(validate_cloud_llm_activation_change(&active, &rekinded).is_err());
    // Moving a local default to a remote host is new egress.
    let remote_ollama = config_with(
        connector(ConnectorKind::Ollama, "http://ollama.example.com:11434"),
        true,
        false,
    );
    assert!(validate_cloud_llm_activation_change(&local, &remote_ollama).is_err());

    let mut missing = none.clone();
    missing.host.default_llm_profile = Some("absent".into());
    assert_eq!(
        validate_cloud_llm_activation_change(&none, &missing).unwrap_err(),
        "missing default LLM profile: llm-provider/absent"
    );
}

#[test]
fn connector_views_enforce_id_shape_and_one_credential_kind() {
    validate_connector_view(&view(ConnectorKind::Ollama, &[])).unwrap();
    validate_connector_view(&view(ConnectorKind::Openai, &[("api_key", "key")])).unwrap();
    validate_connector_view(&view(ConnectorKind::OpenaiCodex, &[("oauth", "login")])).unwrap();

    for id in ["", "llm-provider", "llm-provider/", "/main", "a/b/c"] {
        let mut connector = view(ConnectorKind::Ollama, &[]);
        connector.id = id.into();
        assert!(validate_connector_view(&connector).is_err(), "{id:?}");
    }
    let mut connector = view(ConnectorKind::Ollama, &[]);
    connector.base_url = " ".into();
    assert!(validate_connector_view(&connector).is_err());
    let mut connector = view(ConnectorKind::Ollama, &[]);
    connector.default_model = String::new();
    assert!(validate_connector_view(&connector).is_err());

    for (kind, refs) in [
        (ConnectorKind::Openai, vec![]),
        (ConnectorKind::Openai, vec![("api_key", " ")]),
        (ConnectorKind::Ollama, vec![("oauth", "login")]),
        (ConnectorKind::OpenaiCodex, vec![]),
        (
            ConnectorKind::OpenaiCodex,
            vec![("oauth", "login"), ("api_key", "key")],
        ),
    ] {
        assert!(
            validate_connector_view(&view(kind, &refs)).is_err(),
            "{kind:?} {refs:?}"
        );
    }
}
