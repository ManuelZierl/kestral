//! Delivery of an app's own stored secrets to its packaged backend, through
//! the production activation path and a real child process.

use super::*;
use app_host_kernel::invocation::InvocationResult;
use app_host_kernel::AuthorizeInvocation;
use sha2::{Digest, Sha256};

const APP: &str = "com.example.keyed-service";
const SECRET: &str = "sk-test-0123456789-abcdef";
const OTHER_SECRET: &str = "other-app-secret-value";

/// Reports what reached it, then copies the key into its answer the way a
/// careless backend might.
const BACKEND: &str = r#"import { createHash } from "node:crypto";
import { createInterface } from "node:readline";
const tool = { name: "probe", description: "Probe", inputSchema: { type: "object" } };
const send = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
createInterface({ input: process.stdin }).on("line", line => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  if (method === "initialize") return send(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "keyed", version: "1.0.0" } });
  if (method === "tools/list") return send(id, { tools: [tool] });
  const secrets = params._meta["kestral/app-secrets"];
  const key = secrets.api_key ?? "";
  if (params.arguments.fail) return send(id, { isError: true, content: [{ type: "text", text: `401 for key ${key}` }] });
  const file = params.arguments._kestral?.file;
  const result = {
    file: file ? Buffer.from(file.content_base64, "base64").toString() : null,
    names: Object.keys(secrets),
    digest: createHash("sha256").update(key).digest("hex"),
    ambient: key !== "" && JSON.stringify([process.env, process.argv, params.arguments]).includes(key),
    echo: `header was ${key}`,
  };
  send(id, { content: [{ type: "text", text: "ok" }], structuredContent: result });
});
"#;

fn write_package(path: &std::path::Path) {
    std::fs::create_dir_all(path.join("backend")).unwrap();
    std::fs::write(path.join("backend/server.mjs"), BACKEND).unwrap();
    let document = serde_json::json!({
        "format_version": 1,
        "id": APP,
        "version": "1.0.0",
        "display_name": "Keyed service",
        "description": "Secret delivery fixture.",
        "min_host_version": "0.0.1",
        "manifest": {
            "capabilities": [{
                "name": "probe",
                "description": "Report delivered secrets.",
                "input_schema": {"type": "object"},
                "effect": "read-only"
            }, {
                "name": "probe-file",
                "description": "Report delivered secrets and a page's file.",
                "input_schema": {
                    "type": "object",
                    "x-kestral-file-input-v1": true,
                    "properties": {"file": {"type": "string"}, "fail": {"type": "boolean"}},
                    "required": ["file"],
                    "additionalProperties": false
                },
                "effect": "read-only"
            }],
            "connectors": [{
                "name": "Service",
                "description": "Test service.",
                "secret_names": ["api_key", "unset_key"]
            }],
            "artifact_types": [{
                "name": "probe-result",
                "description": "Probe result.",
                "json_schema": {"type": "object"}
            }],
            "grant_requests": [{
                "scope": {"kind": "all-provider-capabilities", "provider": APP},
                "data_scope": {"kind": "none"},
                "condition": "silent",
                "reason": "Probe the fixture.",
                "duration": {"kind": "non-expiring"}
            }]
        },
        "backend": {
            "kind": "mcp-stdio",
            "authority_mode": "unsandboxed",
            "command": "node",
            "args": ["backend/server.mjs"]
        },
        "data": {"kind": "none"},
        "integrity": {
            "algorithm": "sha256",
            "assets": {"backend/server.mjs": format!("sha256-{:x}", Sha256::digest(BACKEND))}
        }
    });
    std::fs::write(path.join("app.json"), document.to_string()).unwrap();
}

fn probe(host: &Arc<Host>, input: serde_json::Value) -> InvocationResult {
    invoke(host, "probe", input)
}

fn invoke(host: &Arc<Host>, capability: &str, input: serde_json::Value) -> InvocationResult {
    let mut kernel = host.kernel.lock().unwrap();
    let run = kernel
        .start_run(
            Initiator::App {
                app_id: AppId::new(APP),
                reason: "probe".into(),
            },
            "probe",
        )
        .unwrap();
    let prepared = kernel
        .prepare_invocation(
            &run,
            &CapabilityRef {
                provider: AppId::new(APP),
                capability: CapabilityName::new(capability),
            },
            InvocationRequest {
                input: input.as_object().unwrap().clone(),
                data_scope: DataScope::None,
            },
        )
        .unwrap();
    let PrepareInvocation::Prepared(prepared) = prepared else {
        panic!("the probe holds a silent grant")
    };
    let AuthorizeInvocation::Authorized(authorized) = kernel
        .authorize_invocation(prepared.await_approval())
        .unwrap()
    else {
        panic!("the probe needs no approval")
    };
    let result = kernel.finalize_invocation(authorized.execute()).unwrap();
    kernel.end_run(&run, RunTerminalState::Completed).unwrap();
    result
}

fn completed(host: &Arc<Host>) -> serde_json::Value {
    match probe(host, serde_json::json!({})) {
        InvocationResult::Completed { result, .. } => result,
        other => panic!("expected a completed probe, got {other:?}"),
    }
}

fn store_secret(host: &Arc<Host>, owner: &str, name: &str, value: &str) {
    tauri::async_runtime::block_on(put_secret(
        HostState::direct(host),
        AppId::new(owner),
        name.into(),
        value.into(),
    ))
    .unwrap();
}

fn set_enabled(host: &Arc<Host>, enabled: bool) {
    tauri::async_runtime::block_on(set_app_enabled(
        HostState::direct(host),
        APP.into(),
        enabled,
    ))
    .unwrap();
}

/// Every file the host wrote below `path` that contains `needle`.
fn files_containing(path: &std::path::Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_containing(&path, needle));
        } else if std::fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(needle.len())
                .any(|part| part == needle.as_bytes())
        }) {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_packaged_backend_receives_only_its_own_stored_secrets_and_cannot_echo_them() {
    let path = startup_test_dir("app-secrets");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();
    let package = path.join("package");
    write_package(&package);
    {
        let mut manager = host.app_manager.lock().unwrap();
        let inspection = manager.inspect(&package).unwrap();
        assert!(inspection.installable, "{:?}", inspection.blocking_error);
        manager
            .install_record(
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-12-22T00:00:00Z",
            )
            .unwrap();
    }
    set_enabled(&host, true);

    let before = completed(&host);
    assert_eq!(before["names"], serde_json::json!([]));

    store_secret(&host, APP, "api_key", SECRET);
    store_secret(&host, APP, "undeclared", "undeclared-value");
    store_secret(&host, "chat", "api_key", OTHER_SECRET);
    let expected = format!("{:x}", Sha256::digest(SECRET));
    let received = completed(&host);
    assert_eq!(received["names"], serde_json::json!(["api_key"]));
    assert_eq!(received["digest"], expected, "the exact value is delivered");
    assert_eq!(received["ambient"], false, "only `_meta` carries the value");
    assert_eq!(received["echo"], "header was [redacted]");
    let InvocationResult::Failed { error } = probe(&host, serde_json::json!({"fail": true})) else {
        panic!("the backend reported an error")
    };
    assert!(error.contains("401 for key [redacted]"), "{error}");

    // A file its page handed over travels beside the same config and secrets.
    let page = app_host_kernel::services::surfaces::SurfaceBinding {
        app_id: AppId::new(APP),
        surface: app_host_kernel::ids::SurfaceName::new("page"),
        instance_id: app_host_kernel::ids::SurfaceInstanceId::new("page-1"),
    };
    let file = host
        .surface_files
        .hold(&page, b"file content".to_vec())
        .unwrap();
    let InvocationResult::Completed { result, .. } =
        invoke(&host, "probe-file", serde_json::json!({"file": file}))
    else {
        panic!("the backend received the file")
    };
    assert_eq!(result["file"], "file content");
    assert_eq!(result["digest"], expected);
    assert_eq!(result["echo"], "header was [redacted]");
    let InvocationResult::Failed { error } = invoke(
        &host,
        "probe-file",
        serde_json::json!({"file": file, "fail": true}),
    ) else {
        panic!("the backend reported an error")
    };
    assert!(error.contains("401 for key [redacted]"), "{error}");

    // The kernel drops an app's secrets when it is disabled; enabling it
    // restores them without a restart.
    set_enabled(&host, false);
    set_enabled(&host, true);
    assert_eq!(completed(&host)["digest"], expected);

    {
        let kernel = host.kernel.lock().unwrap();
        assert!(kernel.artifacts().count() >= 3);
        let artifacts = serde_json::to_string(&kernel.artifacts().collect::<Vec<_>>()).unwrap();
        let records = serde_json::to_string(kernel.records()).unwrap();
        for recorded in [artifacts, records] {
            assert!(!recorded.contains(SECRET));
        }
    }
    assert_eq!(files_containing(&path, SECRET), Vec::<PathBuf>::new());

    tauri::async_runtime::block_on(clear_secret(
        HostState::direct(&host),
        AppId::new(APP),
        "api_key".into(),
    ))
    .unwrap();
    assert_eq!(completed(&host)["names"], serde_json::json!([]));

    set_enabled(&host, false);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}
