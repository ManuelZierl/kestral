use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use mcp_adapter::{McpClient, McpError, McpTransport, RequestOptions};
use serde_json::{json, Value};

use super::{HttpCredential, McpConnections, Slot};
use crate::config::{McpHttpAuthentication, McpServerConfig, McpTransportConfig};

struct TestTransport;

impl McpTransport for TestTransport {
    fn request(
        &self,
        method: &str,
        _params: Value,
        _options: &RequestOptions,
    ) -> Result<Value, McpError> {
        assert_eq!(method, "initialize");
        Ok(json!({
            "protocolVersion": "2025-06-18",
            "serverInfo": {"name": "test", "version": "1"},
            "capabilities": {"tools": {}}
        }))
    }

    fn notify(&self, _method: &str, _params: Value) -> Result<(), McpError> {
        Ok(())
    }

    fn shutdown(&self) {}
}

fn client() -> Arc<McpClient> {
    Arc::new(McpClient::connect(Box::new(TestTransport)).expect("test client connects"))
}

fn ready_connections(server_id: &str, client: Arc<McpClient>) -> McpConnections {
    let connections = McpConnections::default();
    connections.begin(server_id).expect("connect begins");
    connections
        .complete(server_id, client)
        .expect("connect completes");
    connections
}

#[test]
fn connect_is_blocked_while_disconnect_is_in_flight() {
    let connections = ready_connections("one", client());
    let _transition = connections
        .begin_disconnect("one")
        .expect("disconnect begins");

    let error = connections
        .begin("one")
        .expect_err("connect must be blocked");

    assert!(error.contains("already connected"));
}

#[test]
fn successful_disconnect_removes_exact_slot() {
    let original = client();
    let connections = ready_connections("one", original.clone());
    let transition = connections
        .begin_disconnect("one")
        .expect("disconnect begins");

    let removed = connections
        .complete_disconnect(&transition)
        .expect("disconnect completes");

    assert!(Arc::ptr_eq(&removed, &original));
    assert!(!connections.is_active("one").expect("state is readable"));
}

#[test]
fn failed_disconnect_restores_exact_client() {
    let original = client();
    let connections = ready_connections("one", original.clone());
    let transition = connections
        .begin_disconnect("one")
        .expect("disconnect begins");

    connections
        .rollback_disconnect(&transition)
        .expect("disconnect rolls back");

    let state = connections.state.lock().expect("state is readable");
    let Some(Slot::Ready(restored)) = state.clients.get("one") else {
        panic!("ready client was not restored");
    };
    assert!(Arc::ptr_eq(restored, &original));
}

#[test]
fn stale_disconnect_cannot_replace_newer_client() {
    let original = client();
    let connections = ready_connections("one", original);
    let stale = connections
        .begin_disconnect("one")
        .expect("first disconnect begins");
    connections
        .complete_disconnect(&stale)
        .expect("first disconnect completes");

    let newer = client();
    connections.begin("one").expect("reconnect begins");
    connections
        .complete("one", newer.clone())
        .expect("reconnect completes");

    connections
        .rollback_disconnect(&stale)
        .expect_err("stale rollback must fail");

    let state = connections.state.lock().expect("state is readable");
    let Some(Slot::Ready(current)) = state.clients.get("one") else {
        panic!("newer client was replaced");
    };
    assert!(Arc::ptr_eq(current, &newer));
}

#[test]
fn poisoned_connection_state_is_reported() {
    let connections = McpConnections::default();
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _state = connections.state.lock().expect("state initially locks");
        panic!("poison test state");
    }));

    assert_eq!(
        connections
            .is_active("one")
            .expect_err("poison is surfaced"),
        "MCP state poisoned"
    );
    assert_eq!(
        connections.begin("one").expect_err("poison is surfaced"),
        "MCP state poisoned"
    );
}

#[test]
fn stdio_data_dirs_stay_inside_the_profile_and_never_collide() {
    let root = std::path::Path::new("/profile");
    let dotted = super::stdio_data_dir(root, "a.b");
    let underscored = super::stdio_data_dir(root, "a_b");
    let traversal = super::stdio_data_dir(root, "../../etc");
    assert_ne!(dotted, underscored);
    for dir in [&dotted, &underscored, &traversal] {
        assert_eq!(dir.parent(), Some(root.join("mcp-stdio-data").as_path()));
        assert!(dir
            .components()
            .all(|part| part != std::path::Component::ParentDir));
    }
}

#[test]
fn a_rejected_http_credential_has_a_stable_code() {
    let refused = |authentication, credential| {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", server.server_addr().to_ip().unwrap());
        let respond = std::thread::spawn(move || {
            let request = server.recv().unwrap();
            request.respond(tiny_http::Response::empty(401)).unwrap();
        });
        let config = McpServerConfig {
            display_name: "Test".into(),
            transport: McpTransportConfig::StreamableHttp {
                url,
                authentication,
            },
        };
        let failure = dial_failure_with(&config, credential, false);
        respond.join().unwrap();
        failure
    };
    let failure = refused(
        McpHttpAuthentication::StaticHeader {
            header_name: "X-Key".into(),
            value_prefix: String::new(),
        },
        HttpCredential::Header("X-Key".into(), "wrong".into()),
    );
    assert_eq!(failure["code"], "mcp_authentication_failed");
    assert_eq!(failure["retryable"], false);
    assert_eq!(
        failure["message"],
        "The server rejected the credential (HTTP 401 Unauthorized). Add or update it, then retry."
    );
    // Without a credential there is none to update.
    let failure = refused(McpHttpAuthentication::None, HttpCredential::None);
    assert_eq!(failure["code"], "mcp_sign_in_required");
}

fn stdio_config(command: &str, args: Vec<String>) -> McpServerConfig {
    McpServerConfig {
        display_name: "Local".into(),
        transport: McpTransportConfig::Stdio {
            command: command.into(),
            args,
        },
    }
}

fn dial_failure(config: &McpServerConfig, without_isolation: bool) -> Value {
    dial_failure_with(config, HttpCredential::None, without_isolation)
}

fn dial_failure_with(
    config: &McpServerConfig,
    credential: HttpCredential,
    without_isolation: bool,
) -> Value {
    let data = crate::tests::startup_test_dir("mcp-dial");
    let error = super::dial_server(
        &data,
        config,
        credential,
        without_isolation,
        Arc::new(|| false),
    )
    .err()
    .expect("dial fails");
    let _ = std::fs::remove_dir_all(data);
    json!(error)
}

fn dial_error(config: &McpServerConfig, without_isolation: bool) -> String {
    let failure = dial_failure(config, without_isolation);
    failure["message"].as_str().unwrap().to_string()
}

#[test]
fn a_missing_command_is_not_reported_as_missing_isolation() {
    for command in ["kestral-no-such-program", "/nowhere/server"] {
        let error = dial_error(&stdio_config(command, vec![]), false);

        assert!(error.contains("was not found"), "{error}");
        assert!(!error.contains(super::SANDBOX_UNAVAILABLE), "{error}");
        assert!(!error.contains("isolat"), "{error}");
    }
}

#[cfg(unix)]
#[test]
fn a_failing_server_is_reported_with_its_last_output() {
    let error = dial_error(
        &stdio_config("sh", vec!["-c".into(), "echo boom >&2; exit 3".into()]),
        true,
    );

    assert!(error.contains("ran without isolation"), "{error}");
    assert!(error.contains("boom"), "{error}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_failing_isolated_server_says_that_it_ran_isolated() {
    if !mcp_adapter::stdio::native_backend_sandbox_support().supports_sandboxed_execution() {
        return;
    }
    let dir = crate::tests::startup_test_dir("mcp-script");
    let script = dir.join("crash.sh");
    std::fs::write(&script, "echo cannot reach the network >&2\nexit 1\n").unwrap();

    let failure = dial_failure(
        &stdio_config("/bin/sh", vec![script.to_string_lossy().into_owned()]),
        false,
    );

    assert_eq!(failure["code"], "mcp_isolated_start_failed");
    let error = failure["message"].as_str().unwrap();
    assert!(error.starts_with(super::FAILED_ISOLATED), "{error}");
    assert!(error.contains("cannot reach the network"), "{error}");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn a_connect_to_a_silent_server_can_be_cancelled() {
    let connections = Arc::new(McpConnections::default());
    let reservation = connections.reserve("silent").unwrap();
    let probe = reservation.cancel_probe();
    let canceller = connections.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        canceller.cancel_connect("silent").unwrap();
    });
    let data = crate::tests::startup_test_dir("mcp-cancel");
    let started = std::time::Instant::now();

    let error = super::dial_server(
        &data,
        &stdio_config("sleep", vec!["30".into()]),
        HttpCredential::None,
        true,
        probe,
    )
    .err()
    .expect("cancelled");

    assert_eq!(error.message, super::CANCELLED);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(data);
}
