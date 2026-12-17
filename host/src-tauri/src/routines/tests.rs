use super::*;
use crate::test_app::{test_app_install_parts, test_capability_ref};
use crate::tests::{build_test_host, startup_test_dir};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::services::ledger::LedgerEvent;
use app_host_kernel::services::registry::APP_DATA_CHANGED_TOPIC;
use app_host_kernel::services::router::AppDataChangeKind;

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
        if history.iter().any(|m| m == message) {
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

    let history = wait_for_history(&host, &id, "Completed · 0 artifacts");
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

    wait_for_history(&host, &id, "Completed · 0 artifacts");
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
