use super::*;

fn backend(kind: &str, authority_mode: &str) -> package::Backend {
    let mut document = serde_json::json!({"kind": kind, "authority_mode": authority_mode});
    let fields = match kind {
        "mcp-stdio" => serde_json::json!({"command": "node"}),
        "executable" => serde_json::json!({"protocol": "mcp-stdio", "platforms": {}}),
        "agent-worker" => serde_json::json!({"protocol_version": 1, "entry": "worker.mjs"}),
        other => panic!("unknown backend {other}"),
    };
    document
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    serde_json::from_value(document).unwrap()
}

#[test]
fn every_native_backend_kind_follows_the_same_isolation_policy() {
    let supported = native_backend_sandbox_support().supports_sandboxed_execution();
    for kind in ["mcp-stdio", "executable", "agent-worker"] {
        for opted_in in [false, true] {
            // The unsafe opt-in never stands in for a missing sandbox.
            let sandboxed = backend_policy_error(opted_in, &backend(kind, "sandboxed"));
            assert_eq!(sandboxed.is_none(), supported, "{kind}: {sandboxed:?}");
            let unsandboxed = backend_policy_error(opted_in, &backend(kind, "unsandboxed"));
            assert_eq!(unsandboxed.is_none(), opted_in, "{kind}: {unsandboxed:?}");
        }
    }
}
