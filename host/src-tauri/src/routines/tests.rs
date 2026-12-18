use super::*;
use crate::test_app::{test_app_install_parts, test_capability_ref};
use crate::tests::{build_test_host, startup_test_dir};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::services::router::AppDataChangeKind;
use std::time::Instant;

fn spec() -> RoutineSpec {
    RoutineSpec {
        name: "Daily review".into(),
        identity_id: None,
        capability: test_capability_ref("list"),
        input: JsonObject::new(),
        data_scope: DataScope::None,
        trigger: Trigger::Interval { seconds: 60 },
        budget: store::Budget {
            max_runs: 2,
            window_seconds: 300,
            max_concurrent: 1,
            max_children: 1,
            max_failures: 2,
        },
        approval_ttl_seconds: 3600,
    }
}

fn open(path: &std::path::Path) -> Arc<Host> {
    let host = build_test_host(path.into()).unwrap();
    let mut k = kernel(&host).unwrap();
    let provider = test_app_install_parts(Default::default());
    for (app, handlers) in [provider, (seal(manifest(None)), BTreeMap::new())] {
        let token = k.prepare_install(app, handlers).unwrap();
        k.commit_install(token.await_approval()).unwrap();
    }
    drop(k);
    host
}

fn grant_target(host: &Host, condition: GrantCondition) {
    let target = spec().capability;
    kernel(host)
        .unwrap()
        .issue_grant(
            &app_id(),
            &GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: target.provider,
                    capability: target.capability,
                },
                data_scope: DataScope::None,
                condition,
                reason: "test".into(),
                duration: GrantDuration::NonExpiring,
            },
        )
        .unwrap();
}

fn folder_trigger(resource_ref: &str, change_kinds: Option<Vec<AppDataChangeKind>>) -> Trigger {
    Trigger::Event {
        topic: "app-data-changed".into(),
        resource_ref: Some(resource_ref.into()),
        change_kinds,
    }
}

fn data_change(resource_ref: &str, change_kind: AppDataChangeKind) -> AppEventEnvelope {
    AppEventEnvelope::AppDataChanged {
        provider_app_id: crate::file_resources::file_broker_app_id(),
        resource_ref: resource_ref.into(),
        revision: 1,
        change_kind,
    }
}

#[test]
fn event_trigger_filters_resource_and_change_kind() {
    let holder = app_id();
    let created_only = folder_trigger("folder", Some(vec![AppDataChangeKind::Created]));
    assert!(created_only.accepts(&holder, &data_change("folder", AppDataChangeKind::Created)));
    assert!(!created_only.accepts(&holder, &data_change("folder", AppDataChangeKind::Deleted)));
    assert!(!created_only.accepts(&holder, &data_change("other", AppDataChangeKind::Created)));
    // Without a change-kind filter, deletions trigger the routine too.
    let any_kind = folder_trigger("folder", None);
    assert!(any_kind.accepts(&holder, &data_change("folder", AppDataChangeKind::Deleted)));
    assert!(folder_trigger("folder", Some(vec![]))
        .next(Utc::now())
        .is_err());
    assert!(Trigger::Event {
        topic: "run-ended".into(),
        resource_ref: None,
        change_kinds: Some(vec![AppDataChangeKind::Created]),
    }
    .next(Utc::now())
    .is_err());
}

#[test]
fn stored_event_trigger_without_change_kinds_accepts_every_kind() {
    let stored: Trigger = serde_json::from_value(serde_json::json!({
        "kind": "event",
        "topic": "app-data-changed",
        "resource_ref": "folder"
    }))
    .unwrap();
    assert!(stored.accepts(
        &app_id(),
        &data_change("folder", AppDataChangeKind::Updated)
    ));
}

#[test]
fn file_dropped_in_watched_folder_fires_routine_without_file_grant() {
    let path = startup_test_dir("routine-watched-folder");
    // The registered folder lives outside the profile root.
    let outside = startup_test_dir("routine-watched-exports");
    let folder = outside.join("exports");
    std::fs::create_dir_all(&folder).unwrap();
    let host = open(&path);
    {
        let mut k = kernel(&host).unwrap();
        let token = k
            .prepare_install(
                seal(crate::file_resources::file_broker_manifest()),
                crate::file_resources::file_broker_handlers(host.file_resources.clone()),
            )
            .unwrap();
        k.commit_install(token.await_approval()).unwrap();
    }
    let resource_id = {
        let mut registry = host.file_resources.lock().unwrap();
        let id = registry
            .register_resource(&folder)
            .unwrap()
            .resource
            .resource_id;
        registry.set_watch_enabled(&id, true).unwrap();
        id
    };
    grant_target(&host, GrantCondition::Silent);
    let request = RoutineSpec {
        trigger: folder_trigger(resource_id.as_str(), Some(vec![AppDataChangeKind::Created])),
        ..spec()
    };
    tauri::async_runtime::block_on(create(host.clone(), request)).unwrap();
    let grants_before = kernel(&host).unwrap().grants_for(&app_id()).len();
    let watcher = crate::file_resources::FileResourceWatcher::start(
        host.kernel.clone(),
        host.file_resources.clone(),
    );

    // The watcher's first scan is a baseline, so keep dropping new exports
    // until one lands after it.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut drops = 0;
    loop {
        let fired = list(&host).unwrap()[0]
            .history
            .iter()
            .any(|e| e.message == "Completed · 0 artifacts");
        if fired {
            break;
        }
        assert!(Instant::now() < deadline, "routine never fired");
        std::fs::write(folder.join(format!("export-{drops}.csv")), "date,amount\n").unwrap();
        drops += 1;
        std::thread::sleep(Duration::from_millis(500));
        tick(&host).unwrap();
    }

    let k = kernel(&host).unwrap();
    assert_eq!(k.grants_for(&app_id()).len(), grants_before);
    assert!(k
        .grants_for(&app_id())
        .iter()
        .all(|grant| grant.scope.provider() != &crate::file_resources::file_broker_app_id()));
    assert!(k.grants_for(&feed_id("app-data-changed")).is_empty());
    drop(k);
    drop(watcher);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
    let _ = std::fs::remove_dir_all(outside);
}

#[test]
fn routine_approval_survives_restart_and_runs_once() {
    let path = startup_test_dir("routine-restart");
    let host = open(&path);
    grant_target(&host, GrantCondition::RequiresApproval);
    tauri::async_runtime::block_on(create(host.clone(), spec())).unwrap();
    let id = list(&host).unwrap().remove(0).id;
    fire(&host, &id, true).unwrap();
    let run = approvals(&host).unwrap().remove(0).run_id;
    drop(host);
    let host = open(&path);
    assert_eq!(approvals(&host).unwrap()[0].run_id, run);
    resolve(&host, run.clone(), true).unwrap();
    assert!(resolve(&host, run.clone(), true).is_err());
    assert_eq!(
        kernel(&host)
            .unwrap()
            .run_view(&run)
            .unwrap()
            .terminal_state,
        Some(RunTerminalState::Completed)
    );
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn routine_failure_breaker_persists_across_restart() {
    let path = startup_test_dir("routine-breaker");
    let host = open(&path);
    tauri::async_runtime::block_on(create(host.clone(), spec())).unwrap();
    let id = list(&host).unwrap().remove(0).id;
    fire(&host, &id, true).unwrap();
    drop(host);
    let host = open(&path);
    fire(&host, &id, true).unwrap();
    assert!(fire(&host, &id, true).is_err());
    let r = list(&host).unwrap().remove(0);
    assert!(r.paused && r.pause_reason.unwrap().contains("consecutive"));
    pause(&host, &id, false).unwrap();
    assert!(fire(&host, &id, true).unwrap_err().contains("rolling"));
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn cron_uses_five_utc_fields_and_skips_missed_ticks() {
    let now = "2026-03-01T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
    let trigger = Trigger::Cron {
        expression: "0 10 * * *".into(),
    };
    assert_eq!(
        trigger.next(now).unwrap(),
        Some(now + chrono::Duration::days(1))
    );
    assert!(Trigger::Cron {
        expression: "* * * * * *".into()
    }
    .next(now)
    .is_err());
}

#[test]
fn concurrent_trigger_is_skipped_without_pausing_or_charging_budget() {
    let mut routine = Routine::new(spec()).unwrap();
    let active = RunId::new("already-running");
    routine.active.insert(active);
    let before = routine.starts.len();
    let now = Utc::now();

    assert!(!routine.reserve(now, false).unwrap());
    assert!(!routine.paused);
    assert_eq!(routine.starts.len(), before);
}
