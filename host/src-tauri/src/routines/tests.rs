use super::*;
use crate::agent_worker::{
    agent_worker_handlers, test_agent_app_id, test_agent_sealed_manifest, AgentEngine,
};
use crate::agent_worker_protocol::{
    AgentFinishReason, AgentHostBridge, AgentJob, AgentResult, ToolInvocationOutcome,
};
use crate::test_app::{test_app_install_parts, test_capability_ref};
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;
use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::{
    CancellationHandle, CapabilityHandler, CapabilityOutcome, ProgressReporter,
};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::services::ledger::LedgerEvent;
use app_host_kernel::services::registry::APP_DATA_CHANGED_TOPIC;
use app_host_kernel::services::router::AppDataChangeKind;
use std::path::Path;
use std::sync::Mutex;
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

pub(super) fn spec() -> RoutineSpec {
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
        notify: None,
    }
}

pub(super) fn open(path: &std::path::Path) -> Arc<Host> {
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
    let mut k = kernel(&host.routines).unwrap();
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

pub(super) fn grant_target(host: &Host, condition: GrantCondition) {
    let target = spec().capability;
    kernel(&host.routines)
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

pub(super) fn create_routine(host: &Arc<Host>, trigger: Trigger) -> String {
    let request = RoutineSpec { trigger, ..spec() };
    tauri::async_runtime::block_on(create(host.routines.clone(), request)).unwrap();
    list(&host.routines).unwrap().remove(0).id
}

/// Waits for scheduler-spawned work to record `message`.
fn wait_for_history(host: &Host, id: &str, message: &str) -> Vec<String> {
    for _ in 0..200 {
        let history: Vec<_> = store(&host.routines)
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
        kernel(&host.routines)
            .unwrap()
            .publish_app_data_change(&provider(), resource, 1, AppDataChangeKind::Created)
            .unwrap();
    };

    publish("folder-b");
    assert!(due(&host.routines).unwrap().is_empty());
    publish("folder-a");
    tick(&host.routines).unwrap();

    let history = wait_for_history(&host, &id, "Completed · ");
    assert_eq!(history.iter().filter(|m| *m == "Triggered").count(), 1);
    // The matching event was consumed; nothing fires again without a new one.
    assert!(due(&host.routines).unwrap().is_empty());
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
        let mut k = kernel(&host.routines).unwrap();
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
    assert!(due(&host.routines).unwrap().is_empty());
    run_as(provider());
    assert_eq!(due(&host.routines).unwrap(), BTreeSet::from([id]));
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
    assert!(kernel(&idle.routines)
        .unwrap()
        .installed_app(&app_id())
        .is_err());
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
        let mut k = kernel(&host.routines).unwrap();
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
    tauri::async_runtime::block_on(create(host.routines.clone(), request)).unwrap();
    let grants_before = kernel(&host.routines).unwrap().grants_for(&app_id()).len();
    let watcher = crate::file_resources::FileResourceWatcher::start(
        host.kernel.clone(),
        host.file_resources.clone(),
    );

    // The watcher's first scan is a baseline, so keep dropping new exports
    // until one lands after it.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut drops = 0;
    loop {
        let fired = list(&host.routines).unwrap()[0]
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
        tick(&host.routines).unwrap();
    }

    let k = kernel(&host.routines).unwrap();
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
    tauri::async_runtime::block_on(create(host.routines.clone(), spec())).unwrap();
    let id = list(&host.routines).unwrap().remove(0).id;
    fire(&host.routines, &id, true).unwrap();
    let run = approvals(&host.routines).unwrap().remove(0).run_id;
    drop(host);
    let host = open(&path);
    recover(&host.routines).unwrap();
    assert_eq!(approvals(&host.routines).unwrap()[0].run_id, run);
    resolve(&host.routines, run.clone(), true).unwrap();
    assert!(resolve(&host.routines, run.clone(), true).is_err());
    let history = wait_for_history(&host, &id, "Completed · ");
    assert!(!history.iter().any(|m| m.starts_with("Paused")));
    assert_eq!(
        kernel(&host.routines)
            .unwrap()
            .run_view(&run)
            .unwrap()
            .terminal_state,
        Some(RunTerminalState::Completed)
    );
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn routine_failure_breaker_persists_across_restart() {
    let path = startup_test_dir("routine-breaker");
    let host = open(&path);
    tauri::async_runtime::block_on(create(host.routines.clone(), spec())).unwrap();
    let id = list(&host.routines).unwrap().remove(0).id;
    fire(&host.routines, &id, true).unwrap();
    drop(host);
    let host = open(&path);
    fire(&host.routines, &id, true).unwrap();
    assert!(fire(&host.routines, &id, true).is_err());
    let r = list(&host.routines).unwrap().remove(0);
    assert!(r.paused && r.pause_reason.unwrap().contains("consecutive"));
    pause(&host.routines, &id, false).unwrap();
    assert!(fire(&host.routines, &id, true)
        .unwrap_err()
        .contains("rolling"));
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
    tauri::async_runtime::block_on(create(host.routines.clone(), spec())).unwrap();
    let id = list(&host.routines).unwrap().remove(0).id;

    fire(&host.routines, &id, true).unwrap();

    let r = list(&host.routines).unwrap().remove(0);
    assert!(r.paused);
    assert_eq!(
        r.pause_reason.as_deref(),
        Some("Paused: child invocation budget exhausted")
    );
    let run = r.history.iter().find_map(|e| e.run_id.clone()).unwrap();
    assert_eq!(
        kernel(&host.routines)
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
    tauri::async_runtime::block_on(create(host.routines.clone(), spec())).unwrap();
    let id = list(&host.routines).unwrap().remove(0).id;
    fire(&host.routines, &id, true).unwrap();
    fire(&host.routines, &id, true).unwrap();
    assert!(
        routine_notices(&path).is_empty(),
        "success raises no notice"
    );

    let mut changed = spec();
    changed.name = "Weekly review".into();
    changed.budget.max_runs = 1;
    tauri::async_runtime::block_on(update(host.routines.clone(), id.clone(), changed)).unwrap();
    let routine = list(&host.routines).unwrap().remove(0);
    assert_eq!(routine.spec.name, "Weekly review");
    assert_eq!(routine.starts.len(), 1);
    assert!(routine
        .history
        .iter()
        .any(|e| e.message.starts_with("Completed · ")));

    let preview = tauri::async_runtime::block_on(preview(host.routines.clone(), spec())).unwrap();
    assert!(preview.next_at.is_some());
    assert_eq!(preview.data_scope, None);

    delete(&host.routines, &id).unwrap();
    assert!(list(&host.routines).unwrap().is_empty());
    drop(host);
    let host = open(&path);
    assert!(list(&host.routines).unwrap().is_empty());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn a_refused_run_says_what_is_not_permitted() {
    let path = startup_test_dir("routine-refused");
    let host = open(&path);
    tauri::async_runtime::block_on(create(host.routines.clone(), spec())).unwrap();
    let id = list(&host.routines).unwrap().remove(0).id;
    let _ = fire(&host.routines, &id, true);
    let history = list(&host.routines).unwrap().remove(0).history;
    let action = action_name(&host.kernel.lock().unwrap(), &spec().capability);
    assert!(!action.contains('/'), "{action} names the app, not its id");
    assert!(history
        .iter()
        .any(|e| e.message == format!("Not allowed: no permission to use {action}")));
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
    tauri::async_runtime::block_on(create(host.routines.clone(), spec())).unwrap();
    let id = list(&host.routines).unwrap().remove(0).id;
    fire(&host.routines, &id, true).unwrap();

    fire(&host.routines, &id, true).unwrap();
    fire(&host.routines, &id, true).unwrap();

    let skipped = store(&host.routines)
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

/// What the agent was told about each step, in order.
type Answers = Arc<Mutex<Vec<String>>>;

/// Calls its only tool once per title and fails if a step did not complete.
struct CreatingAgent {
    titles: &'static [&'static str],
    answers: Answers,
}

impl AgentEngine for CreatingAgent {
    fn run(
        &self,
        job: AgentJob,
        bridge: &dyn AgentHostBridge,
        _progress: &ProgressReporter,
        cancellation: &CancellationHandle,
    ) -> Result<AgentResult, String> {
        for title in self.titles {
            let input = serde_json::json!({"title": title, "body": "exact"});
            let outcome = bridge.invoke_tool(
                &job.tools[0].function.name,
                input.as_object().unwrap().clone(),
                Duration::from_secs(5),
                &|| cancellation.is_cancelled(),
            );
            let (answer, completed) = match outcome.map(|invocation| invocation.outcome) {
                Ok(ToolInvocationOutcome::Completed(_)) => ("completed".into(), true),
                Ok(ToolInvocationOutcome::Refused(message)) => (message, false),
                Ok(ToolInvocationOutcome::Failed(message)) | Err(message) => (message, false),
            };
            self.answers.lock().unwrap().push(answer.clone());
            if !completed {
                return Err(answer);
            }
        }
        Ok(AgentResult {
            text: "finished".into(),
            reasoning: None,
            finish_reason: AgentFinishReason::Stop,
            turns: 1,
            transcript: vec![],
        })
    }
}

fn open_with_agent(path: &Path, titles: &'static [&'static str]) -> (Arc<Host>, Answers) {
    let host = open(path);
    let answers = Answers::default();
    let engine = CreatingAgent {
        titles,
        answers: answers.clone(),
    };
    let handlers = agent_worker_handlers(
        test_agent_app_id(),
        host.chat.kernel_invoker.clone(),
        Arc::new(engine),
    );
    let mut k = kernel(&host.routines).unwrap();
    let token = k
        .prepare_install(test_agent_sealed_manifest(), handlers)
        .unwrap();
    k.commit_install(token.await_approval()).unwrap();
    drop(k);
    (host, answers)
}

/// A routine that may run the agent freely but needs approval for each item
/// the agent creates.
fn create_agent_routine(host: &Arc<Host>, approval_ttl_seconds: u64) -> String {
    let agent = CapabilityRef {
        provider: test_agent_app_id(),
        capability: CapabilityName::new("agent.run"),
    };
    for (target, condition) in [
        (agent.clone(), GrantCondition::Silent),
        (
            test_capability_ref("create"),
            GrantCondition::RequiresApproval,
        ),
    ] {
        kernel(&host.routines)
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
    let input = serde_json::json!({
        "messages": [{"role": "user", "content": "create"}],
        "tools": {"allow_capabilities": [
            test_capability_ref("create").qualified_name()
        ]}
    });
    let mut request = RoutineSpec {
        capability: agent,
        input: input.as_object().unwrap().clone(),
        approval_ttl_seconds,
        ..spec()
    };
    request.budget.max_children = 2;
    tauri::async_runtime::block_on(create(host.routines.clone(), request)).unwrap();
    list(&host.routines).unwrap().remove(0).id
}

fn wait_for_approval(host: &Host) -> Pending {
    for _ in 0..200 {
        if let Some(pending) = approvals(&host.routines).unwrap().pop() {
            return pending;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("no step waits for approval");
}

/// Contents of everything the fixture's `create` really produced.
fn created(host: &Host) -> Vec<serde_json::Value> {
    kernel(&host.routines)
        .unwrap()
        .artifacts()
        .filter(|a| a.provenance.capability == test_capability_ref("create"))
        .map(|a| a.content.clone())
        .collect()
}

fn terminal_state(host: &Host, run_id: &RunId) -> Option<RunTerminalState> {
    kernel(&host.routines)
        .unwrap()
        .run_view(run_id)
        .unwrap()
        .terminal_state
}

/// The routine's own Run, recorded with its first history entry.
fn root_run(host: &Host) -> RunId {
    let routine = list(&host.routines).unwrap().remove(0);
    routine
        .history
        .iter()
        .find_map(|e| e.run_id.clone())
        .unwrap()
}

/// Files in use by the running process. A crash releases the locks, and SQLite
/// rebuilds its shared-memory index.
fn belongs_to_process(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with(".lock") || name.ends_with("-shm")
}

fn copy_profile(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let source = entry.unwrap().path();
        let target = to.join(source.file_name().unwrap());
        if source.is_dir() {
            copy_profile(&source, &target);
        } else if !belongs_to_process(&source) {
            std::fs::copy(source, target).unwrap();
        }
    }
}

/// Drops the host and waits until its background work released it too. The
/// kernel keeps the profile files open, and the services share it.
fn stop(host: Arc<Host>) {
    let stopped = Arc::downgrade(&host);
    let kernel = host.kernel.clone();
    drop(host);
    while stopped.strong_count() > 0 || Arc::strong_count(&kernel) > 1 {
        std::thread::sleep(Duration::from_millis(20));
    }
    // The last owner closes the files before this returns.
    drop(kernel);
}

/// Stops the host and puts the profile back to the moment `host` was in when
/// this was called, as if the process had died there.
fn crash(host: Arc<Host>, id: &str, path: &Path) {
    let image = startup_test_dir("routine-crash-image");
    {
        let _store = store(&host.routines).unwrap();
        let _kernel = kernel(&host.routines).unwrap();
        copy_profile(path, &image);
    }
    pause(&host.routines, id, true).unwrap();
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
    copy_profile(&image, path);
    std::fs::remove_dir_all(image).unwrap();
}

#[test]
fn nested_steps_park_and_the_live_agent_continues_after_each_answer() {
    let path = startup_test_dir("routine-nested");
    let (host, answers) = open_with_agent(&path, &["one", "two"]);
    let id = create_agent_routine(&host, 3600);
    super::test(&host.routines, &id).unwrap();

    for (done, title) in ["one", "two"].into_iter().enumerate() {
        let pending = wait_for_approval(&host);
        assert_eq!(pending.origin, Origin::Step);
        assert_eq!(pending.input["title"], title);
        assert_eq!(created(&host).len(), done);
        // The owner has less time than the Run, so the agent can still finish.
        let left = pending.expires_at - Utc::now();
        assert!(left > chrono::Duration::seconds(2900), "{left}");
        assert!(left <= chrono::Duration::seconds(3000), "{left}");
        resolve(&host.routines, pending.run_id.clone(), true).unwrap();
        assert!(resolve(&host.routines, pending.run_id, true).is_err());
    }

    let history = wait_for_history(&host, &id, "Completed · 1 artifact");
    assert!(!history.iter().any(|m| m.starts_with("Paused")));
    assert_eq!(*answers.lock().unwrap(), ["completed", "completed"]);
    assert_eq!(created(&host).len(), 2);
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn denied_nested_step_is_reported_to_the_agent_and_never_runs() {
    let path = startup_test_dir("routine-nested-denied");
    let (host, answers) = open_with_agent(&path, &["one"]);
    let id = create_agent_routine(&host, 3600);
    super::test(&host.routines, &id).unwrap();

    let step = wait_for_approval(&host).run_id;
    resolve(&host.routines, step.clone(), false).unwrap();

    wait_for_history(&host, &id, "Failed: tool refused: ApprovalDenied");
    assert_eq!(*answers.lock().unwrap(), ["tool refused: ApprovalDenied"]);
    assert!(created(&host).is_empty());
    assert_eq!(
        terminal_state(&host, &step),
        Some(RunTerminalState::Refused)
    );
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn nested_step_survives_a_restart_and_runs_exactly_once_without_its_agent() {
    let path = startup_test_dir("routine-nested-restart");
    let (live, _) = open_with_agent(&path, &["one", "two"]);
    let id = create_agent_routine(&live, 3600);
    super::test(&live.routines, &id).unwrap();
    let before = wait_for_approval(&live);
    crash(live, &id, &path);

    let (host, answers) = open_with_agent(&path, &["one", "two"]);
    recover(&host.routines).unwrap();
    // A second start must not pause the routine again.
    recover(&host.routines).unwrap();
    let root = root_run(&host);
    assert_eq!(
        terminal_state(&host, &root),
        Some(RunTerminalState::Interrupted)
    );
    let routine = list(&host.routines).unwrap().remove(0);
    assert_eq!(routine.pause_reason.as_deref(), Some(INTERRUPTED_STEP));
    let pauses = routine
        .history
        .iter()
        .filter(|e| e.message == INTERRUPTED_STEP);
    assert_eq!(pauses.count(), 1);
    let pending = wait_for_approval(&host);
    assert_eq!(pending.origin, Origin::InterruptedStep);
    assert_eq!(
        (&pending.run_id, &pending.input, pending.expires_at),
        (&before.run_id, &before.input, before.expires_at)
    );

    resolve(&host.routines, pending.run_id.clone(), true).unwrap();
    assert!(resolve(&host.routines, pending.run_id.clone(), true).is_err());
    let step = action_name(&host.kernel.lock().unwrap(), &test_capability_ref("create"));
    wait_for_history(
        &host,
        &id,
        &format!("Step {step} completed after a restart; the interrupted Run did not resume"),
    );

    assert_eq!(created(&host).len(), 1);
    assert!(answers.lock().unwrap().is_empty());
    assert_eq!(
        terminal_state(&host, &pending.run_id),
        Some(RunTerminalState::Completed)
    );
    assert_eq!(
        terminal_state(&host, &root),
        Some(RunTerminalState::Interrupted)
    );
    let routine = list(&host.routines).unwrap().remove(0);
    assert!(routine.paused && routine.active.is_empty());
    assert!(approvals(&host.routines).unwrap().is_empty());
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn pausing_withdraws_a_step_left_by_a_restart() {
    let path = startup_test_dir("routine-leftover-pause");
    let (live, _) = open_with_agent(&path, &["one"]);
    let id = create_agent_routine(&live, 3600);
    super::test(&live.routines, &id).unwrap();
    let step = wait_for_approval(&live).run_id;
    crash(live, &id, &path);

    let (host, _) = open_with_agent(&path, &["one"]);
    recover(&host.routines).unwrap();
    pause(&host.routines, &id, true).unwrap();

    assert!(approvals(&host.routines).unwrap().is_empty());
    assert!(resolve(&host.routines, step.clone(), true).is_err());
    assert_eq!(
        terminal_state(&host, &step),
        Some(RunTerminalState::Cancelled)
    );
    assert!(created(&host).is_empty());
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn pausing_withdraws_the_live_nested_step_and_stops_the_agent() {
    let path = startup_test_dir("routine-nested-pause");
    let (host, answers) = open_with_agent(&path, &["one"]);
    let id = create_agent_routine(&host, 3600);
    super::test(&host.routines, &id).unwrap();
    let step = wait_for_approval(&host).run_id;

    pause(&host.routines, &id, true).unwrap();

    for _ in 0..200 {
        if !answers.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(*answers.lock().unwrap(), ["tool refused: Cancelled"]);
    assert!(resolve(&host.routines, step, true).is_err());
    assert!(approvals(&host.routines).unwrap().is_empty());
    assert!(created(&host).is_empty());
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

/// Lets the scheduler run until it records `message`.
fn tick_until(host: &Arc<Host>, id: &str, message: &str) {
    for _ in 0..200 {
        tick(&host.routines).unwrap();
        let routine = store(&host.routines).unwrap().get(id).unwrap().clone();
        if routine.history.iter().any(|e| e.message == message) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("routine never recorded {message:?}");
}

/// Ledger event kinds of one Run, in order.
fn event_kinds(host: &Host, run_id: &RunId) -> Vec<&'static str> {
    kernel(&host.routines)
        .unwrap()
        .records()
        .iter()
        .filter(|r| r.event.run_id() == run_id)
        .map(|r| r.event.kind())
        .collect()
}

#[test]
fn scheduler_expires_an_unanswered_approval_without_counting_a_failure() {
    let path = startup_test_dir("routine-expiry");
    let host = open(&path);
    grant_target(&host, GrantCondition::RequiresApproval);
    let mut request = RoutineSpec {
        approval_ttl_seconds: 1,
        ..spec()
    };
    // One counted failure would pause this routine.
    request.budget.max_failures = 1;
    tauri::async_runtime::block_on(create(host.routines.clone(), request)).unwrap();
    let id = list(&host.routines).unwrap().remove(0).id;
    fire(&host.routines, &id, true).unwrap();
    let run = wait_for_approval(&host).run_id;

    tick_until(&host, &id, "The approval request expired");

    assert_eq!(
        event_kinds(&host, &run),
        [
            "run-started",
            "approval-requested",
            "approval-expired",
            "run-ended"
        ]
    );
    assert_eq!(terminal_state(&host, &run), Some(RunTerminalState::Refused));
    let routine = list(&host.routines).unwrap().remove(0);
    assert!(!routine.paused && routine.active.is_empty());
    assert!(resolve(&host.routines, run, true).is_err());
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn scheduler_expires_a_nested_step_in_time_for_the_agent_to_report_it() {
    let path = startup_test_dir("routine-nested-expiry");
    let (host, answers) = open_with_agent(&path, &["one"]);
    let id = create_agent_routine(&host, 6);
    store(&host.routines)
        .unwrap()
        .update(&id, |r| {
            r.spec.budget.max_failures = 1;
            Ok(())
        })
        .unwrap();
    super::test(&host.routines, &id).unwrap();
    let step = wait_for_approval(&host).run_id;

    tick_until(
        &host,
        &id,
        "A step's approval request expired before the run could finish",
    );

    assert_eq!(*answers.lock().unwrap(), ["tool refused: ApprovalExpired"]);
    assert!(event_kinds(&host, &step).contains(&"approval-expired"));
    assert_eq!(
        terminal_state(&host, &root_run(&host)),
        Some(RunTerminalState::Refused)
    );
    assert!(!list(&host.routines).unwrap()[0].paused);
    assert!(created(&host).is_empty());
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn scheduler_expires_a_step_left_by_a_restart_and_frees_its_slot() {
    let path = startup_test_dir("routine-leftover-expiry");
    let (live, _) = open_with_agent(&path, &["one"]);
    let id = create_agent_routine(&live, 6);
    super::test(&live.routines, &id).unwrap();
    let step = wait_for_approval(&live).run_id;
    crash(live, &id, &path);

    // Settled before startup recovery ran: the routine must still pause.
    let (host, _) = open_with_agent(&path, &["one"]);
    let name = action_name(&host.kernel.lock().unwrap(), &test_capability_ref("create"));
    tick_until(
        &host,
        &id,
        &format!("Step {name} from the interrupted Run: The approval request expired"),
    );

    let routine = list(&host.routines).unwrap().remove(0);
    assert!(routine.active.is_empty());
    assert_eq!(routine.pause_reason.as_deref(), Some(INTERRUPTED_STEP));
    assert_eq!(
        terminal_state(&host, &step),
        Some(RunTerminalState::Refused)
    );
    assert!(created(&host).is_empty());
    stop(host);
    std::fs::remove_dir_all(path).unwrap();
}
