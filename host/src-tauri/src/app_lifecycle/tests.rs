use super::*;
use crate::tests::{build_test_host, startup_test_dir};
use crate::{install_bundled_apps_phased, list_installed_apps, HostState};
use app_host_kernel::ids::CapabilityName;
use app_host_kernel::primitives::grant::GrantScope;
use sha2::{Digest, Sha256};

#[test]
fn app_status_waits_for_manager_without_owning_kernel() {
    let path = startup_test_dir("app-status-lock-order");
    let host = build_test_host(path.clone()).unwrap();
    let manager = host.app_manager.lock().unwrap();
    let reader_host = host.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        list_installed_apps(HostState::direct(&reader_host))
    });

    started_rx.recv().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(host.kernel.try_lock().is_ok());

    drop(manager);
    reader.join().unwrap().unwrap();
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

fn write_agent_worker_package(path: &std::path::Path) {
    const APP_ID: &str = "com.example.agent-worker";
    let worker = b"// activation-only agent worker fixture\n";
    std::fs::create_dir_all(path.join("backend")).unwrap();
    std::fs::write(path.join("backend/worker.mjs"), worker).unwrap();
    let document = serde_json::json!({
        "format_version": 1,
        "id": APP_ID,
        "version": "1.0.0",
        "display_name": "Agent worker fixture",
        "description": "Host-owned activation fixture.",
        "min_host_version": "0.0.1",
        "manifest": {
            "capabilities": [{
                "name": "agent.run",
                "description": "Run the fixture agent.",
                "input_schema": {
                    "type": "object",
                    "properties": {"messages": {"type": "array", "items": {"type": "object"}}},
                    "required": ["messages"],
                    "additionalProperties": false
                },
                "effect": "external-write"
            }],
            "artifact_types": [{
                "name": "agent-transcript",
                "description": "Fixture agent transcript.",
                "json_schema": {"type": "array", "items": {"type": "object"}}
            }]
        },
        "consumer_grant_requests": [{
            "holder": "chat",
            "request": {
                "scope": {"kind": "exact-capability", "provider": APP_ID, "capability": "agent.run"},
                "data_scope": {"kind": "none"},
                "condition": "silent",
                "reason": "Let Chat use the test agent adapter.",
                "duration": {"kind": "non-expiring"}
            }
        }],
        "backend": {
            "kind": "agent-worker",
            "authority_mode": "unsandboxed",
            "protocol_version": 1,
            "entry": "backend/worker.mjs"
        },
        "data": {"kind": "none"},
        "integrity": {
            "algorithm": "sha256",
            "assets": {"backend/worker.mjs": format!("sha256-{:x}", Sha256::digest(worker))}
        }
    });
    std::fs::write(
        path.join("app.json"),
        serde_json::to_vec_pretty(&document).unwrap(),
    )
    .unwrap();
}

#[test]
fn agent_worker_package_installs_and_grants_chat() {
    let path = startup_test_dir("agent-worker-package");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();
    let package_dir = path.join("agent-package");
    write_agent_worker_package(&package_dir);
    let (record, prepared) = {
        let mut manager = host.app_manager.lock().unwrap();
        let inspection = manager.inspect(&package_dir).unwrap();
        assert!(inspection.installable);
        assert_eq!(inspection.signature.label(), "unsigned");
        let record = manager
            .install_record(
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-07-17T00:00:00Z",
            )
            .unwrap();
        assert_eq!(record.revisions[0].signature_verdict, "unsigned");
        assert!(record.revisions[0].signature_key_id.is_none());
        let prepared = manager
            .prepare_activation_with_invoker(&record.id, host.kernel_invoker.clone())
            .unwrap();
        (record, prepared)
    };

    tauri::async_runtime::block_on(activate_managed_app(
        host.clone(),
        record.id.clone(),
        prepared,
    ))
    .unwrap();

    let kernel = host.kernel.lock().unwrap();
    assert!(kernel
        .installed_app(&AppId::new("com.example.agent-worker"))
        .is_ok());
    assert!(kernel.grants_for(&AppId::new("chat")).iter().any(|grant| {
        grant.scope
            == GrantScope::ExactCapability {
                provider: AppId::new("com.example.agent-worker"),
                capability: CapabilityName::new("agent.run"),
            }
    }));
    drop(kernel);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}
