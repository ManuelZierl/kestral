use super::*;
use crate::startup::install_bundled_apps_phased;
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;
use crate::{list_installed_apps, HostState};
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
            .prepare_activation_with_invoker(&record.id, host.lifecycle.kernel_invoker.clone())
            .unwrap();
        (record, prepared)
    };

    tauri::async_runtime::block_on(activate_managed_app(
        host.lifecycle.clone(),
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

const APP: &str = "com.example.lifecycle";

fn write_package(root: &std::path::Path, version: &str) {
    std::fs::create_dir_all(root).unwrap();
    let document = serde_json::json!({
        "format_version": 1,
        "id": APP,
        "version": version,
        "display_name": "Lifecycle",
        "description": "Lifecycle fixture",
        "min_host_version": "0.0.1",
        "manifest": {},
        "backend": {"kind": "none"},
        "data": {"kind": "none"},
        "integrity": {"algorithm": "sha256", "assets": {}},
    });
    std::fs::write(
        root.join("app.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
}

/// A host running version 1.0.0 with a planned update to 1.1.0.
fn host_with_planned_update(path: &std::path::Path) -> (Arc<Host>, ManagedAppTransitionPlan) {
    let host = build_test_host(path.to_path_buf()).unwrap();
    let (current, target) = (path.join("current"), path.join("target"));
    write_package(&current, "1.0.0");
    write_package(&target, "1.1.0");
    let inspection = host.app_manager.lock().unwrap().inspect(&current).unwrap();
    tauri::async_runtime::block_on(install_app(
        &host.lifecycle,
        inspection.staged_id,
        inspection.package_digest,
    ))
    .unwrap();
    assert_eq!(live_version(&host), "1.0.0");
    let inspection = host.app_manager.lock().unwrap().inspect(&target).unwrap();
    let plan = plan_transition(
        &host.lifecycle,
        ManagedAppTransitionRequest {
            operation: ManagedAppOperation::Update,
            staged_id: Some(inspection.staged_id),
            package_digest: Some(inspection.package_digest),
            app_id: None,
            revision_id: None,
            acknowledge_downgrade: false,
            acknowledge_revert_data_caveat: false,
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.message));
    (host, plan)
}

fn live_version(host: &Host) -> String {
    let kernel = host.kernel.lock().unwrap();
    assert!(kernel.is_app_live(&AppId::new(APP)));
    kernel
        .installed_app(&AppId::new(APP))
        .unwrap()
        .manifest
        .version
        .clone()
}

/// The version the durable install record would activate next.
fn recorded_version(host: &Host) -> String {
    let manager = host.app_manager.lock().unwrap();
    let record = manager.records().find(|record| record.id == APP).unwrap();
    record
        .revisions
        .iter()
        .find(|revision| revision.revision_id == record.active_revision_id)
        .unwrap()
        .version
        .clone()
}

/// Journal the update without running it, as if the host had stopped there.
fn begin_update(host: &Host, plan: &ManagedAppTransitionPlan) -> UpdateJournal {
    let mut manager = host.app_manager.lock().unwrap();
    let plan = manager
        .take_managed_app_transition_plan(&plan.transition_id)
        .unwrap();
    manager.begin_journaled_transition(plan).unwrap().unwrap()
}

/// Make the target revision fail verification, so it can never activate.
fn break_target(journal: &UpdateJournal) {
    let manifest = std::path::Path::new(&journal.target_revision.payload_dir).join("app.json");
    let mut permissions = std::fs::metadata(&manifest).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&manifest, permissions).unwrap();
    std::fs::write(&manifest, "{}").unwrap();
}

#[test]
fn applying_an_update_activates_and_records_the_target_revision() {
    let path = startup_test_dir("lifecycle-update");
    let (host, plan) = host_with_planned_update(&path);

    tauri::async_runtime::block_on(apply_transition(&host.lifecycle, plan.transition_id)).unwrap();

    assert_eq!(live_version(&host), "1.1.0");
    assert_eq!(recorded_version(&host), "1.1.0");
    assert!(!host.paths.update_journal_path().exists());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn startup_recovery_completes_an_update_that_was_only_journaled() {
    let path = startup_test_dir("lifecycle-recovery");
    let (host, plan) = host_with_planned_update(&path);
    assert_eq!(begin_update(&host, &plan).phase, UpdatePhase::Prepared);
    drop(host);

    let host = build_test_host(path.clone()).unwrap();
    assert!(host.paths.update_journal_path().exists());
    tauri::async_runtime::block_on(recover_transition(&host.lifecycle)).unwrap();

    assert_eq!(live_version(&host), "1.1.0");
    assert_eq!(recorded_version(&host), "1.1.0");
    assert!(!host.paths.update_journal_path().exists());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn a_target_that_cannot_activate_is_rolled_back_to_the_previous_revision() {
    let path = startup_test_dir("lifecycle-rollback");
    let (host, plan) = host_with_planned_update(&path);
    let journal = begin_update(&host, &plan);
    break_target(&journal);

    let error = tauri::async_runtime::block_on(continue_journaled_transition(
        &host.lifecycle,
        journal,
        true,
    ))
    .unwrap_err();

    assert!(
        error.starts_with("update activation failed and was rolled back to the previous revision"),
        "{error}"
    );
    assert_eq!(live_version(&host), "1.0.0");
    assert_eq!(recorded_version(&host), "1.0.0");
    assert!(!host.paths.update_journal_path().exists());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn startup_recovery_finishes_an_interrupted_rollback() {
    let path = startup_test_dir("lifecycle-rollback-recovery");
    let (host, plan) = host_with_planned_update(&path);
    let mut journal = begin_update(&host, &plan);
    host.app_manager
        .lock()
        .unwrap()
        .begin_journaled_rollback(&mut journal)
        .unwrap();
    assert_eq!(journal.phase, UpdatePhase::RollingBack);
    drop(host);

    let host = build_test_host(path.clone()).unwrap();
    let error = tauri::async_runtime::block_on(recover_transition(&host.lifecycle)).unwrap_err();

    assert!(error.contains("interrupted target activation"), "{error}");
    assert_eq!(live_version(&host), "1.0.0");
    assert_eq!(recorded_version(&host), "1.0.0");
    assert!(!host.paths.update_journal_path().exists());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}
