use super::*;
use crate::test_app::{test_app_install_parts, test_capability_ref};
use crate::tests::{build_test_host, startup_test_dir};
use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
use std::path::Path;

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
