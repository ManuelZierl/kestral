use super::*;
use crate::test_app::{test_app_install_parts, test_capability_ref};
use crate::tests::{build_test_host, startup_test_dir};
use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::services::ledger::LedgerEvent;
use app_host_kernel::services::registry::APP_DATA_CHANGED_TOPIC;
use app_host_kernel::services::router::AppDataChangeKind;
use std::path::Path;
use std::time::Instant;

/// Messages of the durable routine notices, read back from disk.
fn routine_notices(path: &Path) -> Vec<String> {
    crate::TrustedNoticeStore::new(path.join("trusted-notices.json"))
        .unwrap()
        .recent()
        .into_iter()
        .filter_map(|record| match record.notice {
            ChromeNotice::RoutineStatus { message, .. } => Some(message),
            _ => None,
        })
        .collect()
}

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
    open_with(path, |_| None)
}

/// Opens a host whose fixture `list` handler may be replaced, because some
/// handlers need the host's kernel.
fn open_with(
    path: &std::path::Path,
    list: impl FnOnce(&Arc<Host>) -> Option<CapabilityHandler>,
) -> Arc<Host> {
    let host = build_test_host(path.into()).unwrap();
    let (provider, mut provider_handlers) = test_app_install_parts(Default::default());
    if let Some(handler) = list(&host) {
        provider_handlers.insert(CapabilityName::new("list"), handler);
    }
    let mut k = kernel(&host).unwrap();
    for (app, handlers) in [
        (provider, provider_handlers),
        (seal(manifest(None)), BTreeMap::new()),
    ] {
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

fn create_routine(host: &Arc<Host>, trigger: Trigger) -> String {
    let request = RoutineSpec { trigger, ..spec() };
    tauri::async_runtime::block_on(create(host.clone(), request)).unwrap();
    list(host).unwrap().remove(0).id
}

/// Waits for scheduler-spawned work to record `message`.
fn wait_for_history(host: &Host, id: &str, message: &str) -> Vec<String> {
    for _ in 0..200 {
        let history: Vec<_> = store(host)
            .unwrap()
            .get(id)
            .unwrap()
            .history
            .iter()
            .map(|e| e.message.clone())
            .collect();
        if history.iter().any(|m| m.starts_with(message)) {
            return history;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("routine never recorded {message:?}");
}

fn provider() -> AppId {
    test_capability_ref("list").provider
}

#[test]
fn app_data_change_fires_only_a_matching_resource_filter() {
    let path = startup_test_dir("routine-data-event");
    let host = open(&path);
    grant_target(&host, GrantCondition::Silent);
    let id = create_routine(
        &host,
        Trigger::Event {
            topic: APP_DATA_CHANGED_TOPIC.into(),
            resource_ref: Some("folder-a".into()),
            change_kinds: None,
        },
    );
    let publish = |resource: &str| {
        kernel(&host)
            .unwrap()
            .publish_app_data_change(&provider(), resource, 1, AppDataChangeKind::Created)
            .unwrap();
    };

    publish("folder-b");
    assert!(due(&host).unwrap().is_empty());
    publish("folder-a");
    tick(&host).unwrap();

    let history = wait_for_history(&host, &id, "Completed · ");
    assert_eq!(history.iter().filter(|m| *m == "Triggered").count(), 1);
    // The matching event was consumed; nothing fires again without a new one.
    assert!(due(&host).unwrap().is_empty());
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn run_event_fires_for_other_apps_but_not_the_holders_own_runs() {
    let path = startup_test_dir("routine-run-event");
    let host = open(&path);
    let id = create_routine(
        &host,
        Trigger::Event {
            topic: "run-ended".into(),
            resource_ref: None,
            change_kinds: None,
        },
    );
    let run_as = |app_id: AppId| {
        let mut k = kernel(&host).unwrap();
        let run = k
            .start_run(
                Initiator::App {
                    app_id,
                    reason: "test".into(),
                },
                "work",
            )
            .unwrap();
        k.end_run(&run, RunTerminalState::Completed).unwrap();
    };

    run_as(app_id());
    assert!(due(&host).unwrap().is_empty());
    run_as(provider());
    assert_eq!(due(&host).unwrap(), BTreeSet::from([id]));
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn backend_only_server_schedules_routines_without_a_client() {
    let path = startup_test_dir("routine-background");
    std::fs::create_dir_all(path.join("idle")).unwrap();
    std::fs::create_dir_all(path.join("scheduled")).unwrap();
    let idle = build_test_host(path.join("idle")).unwrap();
    tauri::async_runtime::block_on(crate::remote_api::start_background_routines(idle.clone()))
        .unwrap();
    // Without routines the server waits for a client to bootstrap.
    assert!(kernel(&idle).unwrap().installed_app(&app_id()).is_err());
    drop(idle);

    let host = open(&path.join("scheduled"));
    grant_target(&host, GrantCondition::Silent);
    let id = create_routine(&host, Trigger::Interval { seconds: 1 });
    tauri::async_runtime::block_on(crate::remote_api::start_background_routines(host.clone()))
        .unwrap();

    wait_for_history(&host, &id, "Completed · ");
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn surface_event_topics_match_the_kernel_topic_set() {
    let source = include_str!("../../../src/lib/routinesApi.ts");
    let list = source
        .split_once("ROUTINE_EVENT_TOPICS = [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .unwrap()
        .0;
    let surface: BTreeSet<&str> = list.split('"').skip(1).step_by(2).collect();
    let kernel: BTreeSet<&str> = LedgerEvent::ALL_KINDS
        .into_iter()
        .chain([APP_DATA_CHANGED_TOPIC])
        .collect();
    assert_eq!(surface, kernel);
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
            .any(|e| e.message.starts_with("Completed · "));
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
    let notices = routine_notices(&path);
    assert!(notices
        .iter()
        .any(|m| m == "Paused: consecutive failure limit reached"));
    assert!(notices
        .iter()
        .any(|m| m == "Paused: rolling run budget exhausted"));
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

#[test]
fn exhausted_child_budget_pauses_routine_with_durable_notice() {
    let path = startup_test_dir("routine-child-budget");
    let host = open_with(&path, |host| {
        // Stands in for an agent: each step is a child Run of the routine Run.
        let kernel = Arc::downgrade(&host.kernel);
        Some(Box::new(move |_, context| {
            let kernel = kernel.upgrade().unwrap();
            let mut kernel = kernel.lock().unwrap();
            for step in 0..2 {
                let child = Initiator::Run {
                    app_id: app_id(),
                    parent_run_id: context.run_id.clone(),
                };
                match kernel.start_run(child, &format!("step {step}")) {
                    Ok(run) => kernel.end_run(&run, RunTerminalState::Completed).unwrap(),
                    // The agent reports the refused step and still completes.
                    Err(_) => break,
                }
            }
            Ok(CapabilityOutcome {
                result: serde_json::json!({"items": []}),
                artifacts: vec![],
            })
        }))
    });
    grant_target(&host, GrantCondition::Silent);
    tauri::async_runtime::block_on(create(host.clone(), spec())).unwrap();
    let id = list(&host).unwrap().remove(0).id;

    fire(&host, &id, true).unwrap();

    let r = list(&host).unwrap().remove(0);
    assert!(r.paused);
    assert_eq!(
        r.pause_reason.as_deref(),
        Some("Paused: child invocation budget exhausted")
    );
    let run = r.history.iter().find_map(|e| e.run_id.clone()).unwrap();
    assert_eq!(
        kernel(&host)
            .unwrap()
            .run_view(&run)
            .unwrap()
            .terminal_state,
        Some(RunTerminalState::Failed)
    );
    drop(host);
    assert!(routine_notices(&path).contains(&"Paused: child invocation budget exhausted".into()));
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn a_routine_can_be_edited_previewed_and_deleted() {
    let path = startup_test_dir("routine-edit");
    let host = open(&path);
    grant_target(&host, GrantCondition::Silent);
    tauri::async_runtime::block_on(create(host.clone(), spec())).unwrap();
    let id = list(&host).unwrap().remove(0).id;
    fire(&host, &id, true).unwrap();
    fire(&host, &id, true).unwrap();
    assert!(
        routine_notices(&path).is_empty(),
        "success raises no notice"
    );

    let mut changed = spec();
    changed.name = "Weekly review".into();
    changed.budget.max_runs = 1;
    tauri::async_runtime::block_on(update(host.clone(), id.clone(), changed)).unwrap();
    let routine = list(&host).unwrap().remove(0);
    assert_eq!(routine.spec.name, "Weekly review");
    assert_eq!(routine.starts.len(), 1);
    assert!(routine
        .history
        .iter()
        .any(|e| e.message.starts_with("Completed · ")));

    let preview = tauri::async_runtime::block_on(preview(host.clone(), spec())).unwrap();
    assert!(preview.next_at.is_some());
    assert_eq!(preview.data_scope, None);

    delete(&host, &id).unwrap();
    assert!(list(&host).unwrap().is_empty());
    drop(host);
    let host = open(&path);
    assert!(list(&host).unwrap().is_empty());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn a_refused_run_says_what_is_not_permitted() {
    let path = startup_test_dir("routine-refused");
    let host = open(&path);
    tauri::async_runtime::block_on(create(host.clone(), spec())).unwrap();
    let id = list(&host).unwrap().remove(0).id;
    let _ = fire(&host, &id, true);
    let history = list(&host).unwrap().remove(0).history;
    assert!(history
        .iter()
        .any(|e| e.message.starts_with("Not allowed: no permission to use ")));
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn an_unreadable_cron_schedule_is_explained() {
    let trigger = Trigger::Cron {
        expression: "99 * * * *".into(),
    };

    let error = trigger.next(Utc::now()).unwrap_err();

    assert!(error.contains("five fields"), "{error}");
}

#[test]
fn a_run_skipped_while_one_is_open_leaves_one_trace() {
    let path = startup_test_dir("routine-skipped");
    let host = open(&path);
    grant_target(&host, GrantCondition::RequiresApproval);
    tauri::async_runtime::block_on(create(host.clone(), spec())).unwrap();
    let id = list(&host).unwrap().remove(0).id;
    fire(&host, &id, true).unwrap();

    fire(&host, &id, true).unwrap();
    fire(&host, &id, true).unwrap();

    let skipped = store(&host)
        .unwrap()
        .get(&id)
        .unwrap()
        .history
        .iter()
        .filter(|entry| entry.message.starts_with("Skipped:"))
        .count();
    assert_eq!(skipped, 1);
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}
