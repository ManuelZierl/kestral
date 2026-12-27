use super::*;
use crate::invocation_executor;
use crate::startup::install_bundled_apps_phased;
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;
use crate::{list_installed_apps, permissions_app, HostState};
use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::InvocationRequest;
use app_host_kernel::primitives::grant::{DataScope, GrantScope};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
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

#[test]
fn a_finished_change_waits_for_a_busy_kernel_instead_of_failing() {
    let path = startup_test_dir("app-status-after-change");
    let host = build_test_host(path.clone()).unwrap();
    let kernel = host.kernel.lock().unwrap();
    let lifecycle = host.lifecycle.clone();
    let reader = std::thread::spawn(move || {
        tauri::async_runtime::block_on(status_views_after_change(&lifecycle))
    });

    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!reader.is_finished());

    drop(kernel);
    reader.join().unwrap().unwrap();
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

/// Answers `agent.run` with whether it could read the file named in the prompt.
const FILE_READING_AGENT_WORKER: &str = r#"import { createInterface } from "node:readline";
import { readFileSync } from "node:fs";
const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
const readable = (path) => {
  try { readFileSync(path); return "readable"; } catch { return "denied"; }
};
send({ type: "ready", protocol_version: 1 });
createInterface({ input: process.stdin }).on("line", (line) => {
  const { command, request_id, messages } = JSON.parse(line);
  if (command === "agent-run") {
    const text = readable(messages[0].content);
    send({ type: "completed", request_id, text, reasoning: null, finish_reason: "stop", turns: 1, transcript: [] });
  } else if (command === "shutdown") {
    send({ type: "acknowledged", request_id, command });
    process.exit(0);
  }
});
"#;

fn write_agent_worker_package(path: &std::path::Path, authority_mode: &str) {
    const APP_ID: &str = "com.example.agent-worker";
    let worker = FILE_READING_AGENT_WORKER.as_bytes();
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
            "authority_mode": authority_mode,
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
    write_agent_worker_package(&package_dir, "unsandboxed");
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
        false,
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

/// Retry finds an app that is registered but not running. What the owner took
/// away meanwhile, from the app or from another app that used it, stays away.
#[test]
fn starting_a_registered_app_again_does_not_repeat_answered_questions() {
    let path = startup_test_dir("retry-keeps-answers");
    let open = || {
        let host = build_test_host(path.clone()).unwrap();
        tauri::async_runtime::block_on(install_bundled_apps_phased(
            host.clone(),
            host.config.clone(),
            host.file_resources.clone(),
        ))
        .unwrap();
        host
    };
    let app = AppId::new(APP);
    let chat = AppId::new("chat");
    let answered = |host: &Host| -> Vec<_> {
        let kernel = host.kernel.lock().unwrap();
        kernel
            .grants_for(&app)
            .into_iter()
            .chain(
                kernel
                    .grants_for(&chat)
                    .into_iter()
                    .filter(|grant| grant.scope.provider() == &app),
            )
            .map(|grant| grant.grant_id.clone())
            .collect()
    };
    let request = |scope: serde_json::Value| {
        serde_json::json!({
            "scope": scope,
            "data_scope": {"kind": "none"},
            "condition": "silent",
            "reason": "Fixture permission.",
            "duration": {"kind": "non-expiring"}
        })
    };

    let host = open();
    let package = path.join("package");
    write_package(&package, "1.0.0");
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(package.join("app.json")).unwrap()).unwrap();
    document["manifest"]["grant_requests"] = serde_json::json!([request(serde_json::json!({
        "kind": "exact-capability",
        "provider": permissions_app::permissions_app_id(),
        "capability": permissions_app::LIST_ACTIVE,
    }))]);
    document["consumer_grant_requests"] = serde_json::json!([{
        "holder": "chat",
        "request": request(serde_json::json!({"kind": "all-provider-capabilities", "provider": APP})),
    }]);
    std::fs::write(
        package.join("app.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    let inspection = host.app_manager.lock().unwrap().inspect(&package).unwrap();
    tauri::async_runtime::block_on(install_app(
        &host.lifecycle,
        inspection.staged_id,
        inspection.package_digest,
    ))
    .unwrap();
    let granted = answered(&host);
    assert_eq!(granted.len(), 2);
    for grant in &granted {
        host.permission_memory
            .revoke(&mut host.kernel.lock().unwrap(), grant)
            .unwrap();
    }
    drop(host);

    let host = open();
    assert!(!host.kernel.lock().unwrap().is_app_live(&app));
    tauri::async_runtime::block_on(set_app_enabled(&host.lifecycle, APP.into(), true)).unwrap();

    assert!(host.kernel.lock().unwrap().is_app_live(&app));
    assert!(answered(&host).is_empty());
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

/// Its secrets are restored last, when the app already has screens, a running
/// backend and grants. None of that may stay if they cannot be read.
#[test]
fn an_activation_whose_secrets_cannot_be_read_leaves_nothing_behind() {
    const BACKEND: &str = r#"import { createInterface } from "node:readline";
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  const result = method === "initialize"
    ? { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "fixture", version: "1" } }
    : { tools: [] };
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id, result })}\n`);
});
"#;
    const PAGE: &str = "<!doctype html><title>Fixture</title>";
    let path = startup_test_dir("unreadable-app-secrets");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();

    let package = path.join("package");
    write_package(&package, "1.0.0");
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(package.join("app.json")).unwrap()).unwrap();
    document["manifest"] = serde_json::json!({
        "connectors": [{"name": "service", "description": "Fixture key.", "secret_names": ["api_key"]}],
        "surfaces": [{
            "name": "page", "kind": "panel", "title": "Page", "description": "Fixture page.",
            "intents": [], "ui": {"entry": "ui/index.html"}
        }],
    });
    document["consumer_grant_requests"] = serde_json::json!([{
        "holder": "chat",
        "request": {
            "scope": {"kind": "all-provider-capabilities", "provider": APP},
            "data_scope": {"kind": "none"},
            "condition": "silent",
            "reason": "Fixture permission.",
            "duration": {"kind": "non-expiring"}
        }
    }]);
    document["backend"] = serde_json::json!({
        "kind": "mcp-stdio", "authority_mode": "unsandboxed",
        "command": "node", "args": ["backend/server.mjs"]
    });
    for (name, content) in [("backend/server.mjs", BACKEND), ("ui/index.html", PAGE)] {
        let file = package.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
        document["integrity"]["assets"][name] =
            format!("sha256-{:x}", Sha256::digest(content.as_bytes())).into();
    }
    std::fs::write(
        package.join("app.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();

    // What is in place: app in the kernel, Chat's grant, screen, live backend.
    let app = AppId::new(APP);
    let in_place = |client: &std::sync::Weak<_>| {
        let kernel = host.kernel.lock().unwrap();
        let page = app_host_kernel::ids::SurfaceName::new("page");
        (
            kernel.is_app_live(&app),
            kernel
                .grants_for(&AppId::new("chat"))
                .iter()
                .any(|grant| grant.scope.provider() == &app),
            host.surface_ui.lock().unwrap().get(&app, &page).is_some(),
            client.upgrade().is_some(),
        )
    };
    let activate = || {
        let prepared = host
            .app_manager
            .lock()
            .unwrap()
            .prepare_activation_with_invoker(APP, host.lifecycle.kernel_invoker.clone())
            .unwrap();
        let client = Arc::downgrade(&prepared.client().unwrap());
        let result = tauri::async_runtime::block_on(activate_managed_app_checked(
            host.lifecycle.clone(),
            APP.into(),
            prepared,
            false,
        ));
        (result, client)
    };
    {
        let mut manager = host.app_manager.lock().unwrap();
        let inspection = manager.inspect(&package).unwrap();
        manager
            .install_record(
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-07-17T00:00:00Z",
            )
            .unwrap();
    }
    let (result, client) = activate();
    result.unwrap();
    assert_eq!(in_place(&client), (true, true, true, true));
    tauri::async_runtime::block_on(set_app_enabled(&host.lifecycle, APP.into(), false)).unwrap();
    {
        let mut manager = host.app_manager.lock().unwrap();
        manager.set_enabled_state(APP, true).unwrap();
    }

    host.config.lock().unwrap().break_secret_reads();
    let (result, client) = activate();

    let error = result.unwrap_err();
    assert!(
        error.contains("stored secrets could not be read"),
        "{error}"
    );
    assert!(!error.contains("rollback failed"), "{error}");
    assert_eq!(in_place(&client), (false, false, false, false));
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

/// Install the fixture agent and let Chat run it once through the kernel.
fn run_installed_agent(authority_mode: &str) -> String {
    let path = startup_test_dir(&format!("agent-worker-{authority_mode}"));
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();
    let package_dir = path.join("agent-package");
    write_agent_worker_package(&package_dir, authority_mode);
    let outside = path.join("outside.txt");
    std::fs::write(&outside, "synthetic private data").unwrap();
    let (id, prepared) = {
        let mut manager = host.app_manager.lock().unwrap();
        let inspection = manager.inspect(&package_dir).unwrap();
        let record = manager
            .install_record(
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-07-17T00:00:00Z",
            )
            .unwrap();
        let prepared = manager
            .prepare_activation_with_invoker(&record.id, host.lifecycle.kernel_invoker.clone())
            .unwrap();
        (record.id, prepared)
    };
    tauri::async_runtime::block_on(activate_managed_app(
        host.lifecycle.clone(),
        id,
        prepared,
        false,
    ))
    .unwrap();

    let (run_id, prepared) = {
        let mut kernel = host.kernel.lock().unwrap();
        let run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "test agent isolation".into(),
                },
                "Run the fixture agent",
            )
            .unwrap();
        let input = serde_json::json!({
            "messages": [{"role": "user", "content": outside.to_str().unwrap()}]
        });
        let prepared = kernel
            .prepare_invocation(
                &run_id,
                &app_host_kernel::primitives::capability::CapabilityRef {
                    provider: AppId::new("com.example.agent-worker"),
                    capability: CapabilityName::new("agent.run"),
                },
                InvocationRequest {
                    input: input.as_object().unwrap().clone(),
                    data_scope: DataScope::None,
                },
            )
            .map_err(|error| error.to_string());
        (run_id, prepared)
    };
    let outcome = invocation_executor::execute(
        &host.kernel,
        &run_id,
        prepared,
        RunTerminalState::Completed,
        |token| token.execute(),
    );
    let Ok(outcome) = outcome else {
        panic!("agent invocation failed");
    };
    drop(host);
    let _ = std::fs::remove_dir_all(path);
    match outcome.result {
        app_host_kernel::invocation::InvocationResult::Completed { result, .. } => {
            result["text"].as_str().unwrap().to_owned()
        }
        other => panic!("agent did not complete: {other:?}"),
    }
}

#[test]
fn a_packages_declared_authority_mode_decides_what_its_agent_worker_can_read() {
    assert_eq!(run_installed_agent("unsandboxed"), "readable");
    if mcp_adapter::stdio::native_backend_sandbox_support().supports_sandboxed_execution() {
        assert_eq!(run_installed_agent("sandboxed"), "denied");
    } else {
        assert!(std::env::var_os("KESTRAL_REQUIRE_SANDBOX_TEST").is_none());
    }
}
