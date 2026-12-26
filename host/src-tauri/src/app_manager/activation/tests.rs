use super::*;
use app_host_kernel::manifest::ConnectorDeclaration;
use serde_json::json;

fn connector(names: &[&str]) -> ConnectorDeclaration {
    ConnectorDeclaration {
        name: "service".into(),
        description: "Test service".into(),
        secret_names: names.iter().map(|name| SecretName::new(*name)).collect(),
        secret_prefixes: vec!["dynamic:".into()],
        config_schema: None,
    }
}

#[test]
fn only_a_host_started_stdio_backend_receives_exact_declared_names() {
    let connectors = [connector(&["first"]), connector(&["second"])];
    let stdio = Backend::McpStdio {
        authority_mode: package::BackendAuthorityMode::Unsandboxed,
        command: "node".into(),
        args: Vec::new(),
    };
    assert_eq!(
        deliverable_secrets(&stdio, &connectors),
        [SecretName::new("first"), SecretName::new("second")]
    );
    let http = Backend::McpStreamableHttp {
        url: "https://backend.example/mcp".into(),
    };
    assert!(deliverable_secrets(&http, &connectors).is_empty());
    assert!(deliverable_secrets(&Backend::None, &connectors).is_empty());
}

#[test]
fn verbatim_secret_copies_are_removed_from_every_string() {
    let secrets = ["key-12345-long", "key-12345"];
    assert_eq!(
        redact_text("GET /?k=key-12345-long failed; key-12345".into(), &secrets),
        "GET /?k=[redacted] failed; [redacted]"
    );
    assert_eq!(
        redact_value(
            json!({"a": ["x key-12345", 1, null], "key-12345": {"ok": true}}),
            &secrets
        ),
        json!({"a": ["x [redacted]", 1, null], "[redacted]": {"ok": true}})
    );
}
