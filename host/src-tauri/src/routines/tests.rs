use super::*;
use crate::test_app::{test_app_install_parts, test_capability_ref};
use crate::tests::{build_test_host, startup_test_dir};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};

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

#[test]
fn routine_approval_survives_restart_and_runs_once() {
    let path = startup_test_dir("routine-restart");
    let host = open(&path);
    let target = spec().capability;
    kernel(&host)
        .unwrap()
        .issue_grant(
            &app_id(),
            &GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: target.provider,
                    capability: target.capability,
                },
                data_scope: DataScope::None,
                condition: GrantCondition::RequiresApproval,
                reason: "test".into(),
                duration: GrantDuration::NonExpiring,
            },
        )
        .unwrap();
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
