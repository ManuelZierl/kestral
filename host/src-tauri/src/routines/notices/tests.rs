use std::sync::atomic::{AtomicUsize, Ordering};

use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, HandlerFailure};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{GrantDuration, GrantScope};
use serde_json::Value;

use super::super::tests::{create_routine, grant_target, open, spec};
use super::*;
use crate::tests::startup_test_dir;
use crate::Host;

const APP: &str = "com.example.notify";

/// Installs an app that records what it is asked to send and answers in turn,
/// then with "accepted".
fn install(
    host: &Host,
    condition: GrantCondition,
    answers: Vec<Result<Value, String>>,
) -> Arc<Mutex<Vec<JsonObject>>> {
    let sent = Arc::new(Mutex::new(vec![]));
    let step = AtomicUsize::new(0);
    let recorded = sent.clone();
    let handler: CapabilityHandler = Box::new(move |input, _| {
        recorded.lock().unwrap().push(input.clone());
        answers
            .get(step.fetch_add(1, Ordering::SeqCst))
            .cloned()
            .unwrap_or_else(|| Ok(json!({"status": "accepted", "detail": "1 device"})))
            .map(|result| CapabilityOutcome {
                result,
                artifacts: vec![],
            })
            .map_err(HandlerFailure)
    });
    let mut app = crate::llm_provider::llm_provider_manifest();
    app.app_id = AppId::new(APP);
    app.display_name = "Notify".into();
    app.connectors.clear();
    app.config_declarations.clear();
    app.capabilities.truncate(1);
    app.capabilities[0].name = CapabilityName::new(SEND);
    app.capabilities[0].input_schema = json!({"type": "object"}).as_object().unwrap().clone();
    app.capabilities[0].output_schema = None;
    let mut kernel = kernel(&host.routines).unwrap();
    for (app, handlers) in [
        (
            seal(app),
            BTreeMap::from([(CapabilityName::new(SEND), handler)]),
        ),
        (seal(manifest()), BTreeMap::new()),
    ] {
        let prepared = kernel.prepare_install(app, handlers).unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    kernel
        .issue_grant(
            &holder(),
            &GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: AppId::new(APP),
                    capability: CapabilityName::new(SEND),
                },
                data_scope: DataScope::None,
                condition,
                reason: "test".into(),
                duration: GrantDuration::NonExpiring,
            },
        )
        .unwrap();
    sent
}

fn ask_for(host: &Host, id: &str, events: &[NoticeEvent], show_name: bool) {
    let notify = Notify {
        events: events.iter().copied().collect(),
        show_name,
    };
    store(&host.routines)
        .unwrap()
        .update(id, |r| {
            r.spec.notify = Some(notify);
            Ok(())
        })
        .unwrap();
}

/// One pass of the scheduler at `now`, without its threads.
fn send_due(host: &Host, now: DateTime<Utc>) -> usize {
    let due = claim(&host.routines, now).unwrap();
    for (routine, id, app) in &due {
        attempt(&host.routines, routine, id, app).unwrap();
    }
    due.len()
}

fn notices(host: &Host, id: &str) -> Vec<Notice> {
    store(&host.routines)
        .unwrap()
        .get(id)
        .unwrap()
        .notices
        .clone()
}

fn setup(label: &str) -> (std::path::PathBuf, Arc<Host>, String) {
    let path = startup_test_dir(label);
    let host = open(&path);
    let id = create_routine(&host, Trigger::Interval { seconds: 60 });
    (path, host, id)
}

const ALL: [NoticeEvent; 3] = [
    NoticeEvent::Completed,
    NoticeEvent::Failed,
    NoticeEvent::ApprovalNeeded,
];

#[test]
fn a_result_is_announced_once_and_without_private_content() {
    let (path, host, id) = setup("notice-completed");
    let sent = install(&host, GrantCondition::Silent, vec![]);
    grant_target(&host, GrantCondition::Silent);

    fire(&host.routines, &id, true).unwrap();
    assert!(notices(&host, &id).is_empty(), "nobody asked for it");

    ask_for(&host, &id, &[NoticeEvent::Completed], false);
    fire(&host.routines, &id, true).unwrap();
    assert_eq!(send_due(&host, Utc::now()), 1);
    assert_eq!(send_due(&host, Utc::now()), 0);
    let first = notices(&host, &id).remove(0);
    let run_id = first.run_id.clone().unwrap();
    assert!(matches!(&first.state, NoticeState::Accepted { detail, .. } if detail == "1 device"));
    let sent = sent.lock().unwrap();
    assert_eq!(
        Value::Object(sent[0].clone()),
        json!({
            "id": format!("completed:{run_id}"), "event": "completed", "title": "Kestral",
            "body": "A routine finished.", "link": format!("#/run/{run_id}"),
            "expires_at": first.expires_at
        })
    );
    // The routine's holder does not send; and no routine reacts to the sender.
    let kernel = kernel(&host.routines).unwrap();
    let mut senders = kernel
        .records()
        .iter()
        .filter_map(|record| match &record.event {
            LedgerEvent::RunStarted { initiator, .. } => Some(initiator.app_id().clone()),
            _ => None,
        });
    assert!(senders.any(|sender| sender == holder()));
    let ended = AppEventEnvelope::RunEvent {
        topic: EventTopic::new("run-ended"),
        run_id,
        actor: holder(),
        capability: None,
        artifact_id: None,
        terminal_state: None,
    };
    let trigger = Trigger::Event {
        topic: "run-ended".into(),
        resource_ref: None,
        change_kinds: None,
    };
    assert!(!trigger.accepts(&app_id(), &ended));
    drop(kernel);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn an_unreachable_service_is_tried_again_with_the_same_id_until_it_is_too_late() {
    let (path, host, id) = setup("notice-retry");
    let down = Err("connection refused".to_string());
    let sent = install(
        &host,
        GrantCondition::Notify,
        vec![down.clone(), down.clone(), down],
    );
    ask_for(&host, &id, &ALL, true);
    // No permission for the target: the routine fails.
    fire(&host.routines, &id, true).unwrap();
    let start = Utc::now();
    assert_eq!(send_due(&host, start), 1);
    let waiting = |host: &Host| match notices(host, &id).remove(0).state {
        NoticeState::Waiting {
            next_at,
            attempts,
            problem,
        } => (next_at - start, attempts, problem.unwrap()),
        other => panic!("{other:?}"),
    };
    let (delay, attempts, problem) = waiting(&host);
    assert!((25..=35).contains(&delay.num_seconds()), "{delay}");
    assert_eq!(attempts, 1);
    assert!(problem.contains("connection refused"));
    assert_eq!(send_due(&host, start), 0);
    assert_eq!(send_due(&host, start + chrono::Duration::minutes(2)), 1);
    assert!(waiting(&host).0.num_seconds() >= 115);

    // The queue survives a restart, and an interrupted attempt is repeated.
    assert_eq!(
        claim(&host.routines, start + chrono::Duration::hours(1))
            .unwrap()
            .len(),
        1
    );
    let stored = Store::open(&path).unwrap();
    assert!(matches!(
        stored.get(&id).unwrap().notices[0].state,
        NoticeState::Waiting { attempts: 2, .. }
    ));

    store(&host.routines)
        .unwrap()
        .update(&id, |r| {
            r.notices[0].expires_at = start;
            Ok(())
        })
        .unwrap();
    send_due(&host, start + chrono::Duration::hours(2));
    assert!(matches!(
        &notices(&host, &id)[0].state,
        NoticeState::NotSent { reason } if reason.contains("connection refused")
    ));
    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["id"], sent[1]["id"]);
    assert_eq!(
        sent[0]["title"], "Daily review",
        "the owner allowed the name"
    );
    drop(sent);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn an_approval_is_announced_until_it_is_answered() {
    let (path, host, id) = setup("notice-approval");
    let sent = install(&host, GrantCondition::Silent, vec![]);
    grant_target(&host, GrantCondition::RequiresApproval);
    ask_for(&host, &id, &ALL, false);
    fire(&host.routines, &id, true).unwrap();
    let waiting = approvals(&host.routines).unwrap().remove(0);
    let asked = notices(&host, &id).remove(0);
    assert_eq!(asked.event, NoticeEvent::ApprovalNeeded);
    assert_eq!(asked.run_id.as_ref(), Some(&waiting.run_id));
    assert_eq!(asked.expires_at, waiting.expires_at);

    // Answered before it was sent: it is not sent, and refusing needs no news.
    let decided = decide(&host.routines, waiting.run_id, false)
        .unwrap()
        .unwrap();
    decided.settle(&host.routines).unwrap();
    send_due(&host, Utc::now());
    assert!(sent.lock().unwrap().is_empty());
    let stored = notices(&host, &id);
    assert_eq!(stored.len(), 1);
    assert!(
        matches!(&stored[0].state, NoticeState::NotSent { reason } if reason.contains("answered"))
    );
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn nothing_claims_to_be_sent_without_an_app_that_may_send() {
    let (path, host, id) = setup("notice-no-app");
    grant_target(&host, GrantCondition::Silent);
    ask_for(&host, &id, &ALL, false);
    fire(&host.routines, &id, true).unwrap();
    let reason = |host: &Host| match notices(host, &id).remove(0).state {
        NoticeState::NotSent { reason } => reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(reason(&host), "No app may send notifications.");

    // A permission that asks each time would need the owner to be there.
    let sent = install(&host, GrantCondition::RequiresApproval, vec![]);
    let channel = channels(&host.routines).unwrap().remove(0);
    assert!(!channel.allowed && !channel.push);
    fire(&host.routines, &id, true).unwrap();
    assert_eq!(notices(&host, &id).len(), 2);
    assert_eq!(send_due(&host, Utc::now()), 0);
    assert!(sent.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn the_app_can_say_that_nobody_receives_it() {
    let (path, host, id) = setup("notice-nobody");
    let nobody = json!({"status": "not-sent", "reason": "No browser is registered."});
    install(
        &host,
        GrantCondition::Silent,
        vec![Ok(nobody.clone()), Ok(nobody)],
    );
    grant_target(&host, GrantCondition::Silent);
    ask_for(&host, &id, &ALL, false);
    fire(&host.routines, &id, true).unwrap();
    send_due(&host, Utc::now());
    assert!(matches!(
        &notices(&host, &id)[0].state,
        NoticeState::NotSent { reason } if reason == "No browser is registered."
    ));
    let error = test(&host.routines, AppId::new(APP)).unwrap_err();
    assert_eq!(error, "No browser is registered.");
    assert_eq!(test(&host.routines, AppId::new(APP)).unwrap(), "1 device");
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn a_busy_routine_does_not_flood_the_owner() {
    let mut routine = Routine::new(spec()).unwrap();
    routine.spec.notify = Some(Notify {
        events: ALL.into(),
        show_name: false,
    });
    let apps = [AppId::new(APP), AppId::new("com.example.other")];
    for number in 0..100 {
        let run_id = RunId::new(format!("run-{number}"));
        routine.announce(NoticeEvent::Failed, Some(&run_id), None, &apps);
        routine.announce(NoticeEvent::Failed, Some(&run_id), None, &apps);
    }
    assert_eq!(routine.notices.len(), (MAX_PER_HOUR - 1) * 2 + 1);
    assert!(
        matches!(&routine.notices[0].state, NoticeState::NotSent { reason } if reason.contains("in an hour"))
    );
    assert!(
        matches!(&routine.notices[1].state, NoticeState::Waiting { .. }),
        "each of the first ones goes to both apps"
    );
}

#[test]
fn routines_stored_without_notifications_keep_their_form() {
    let routine = Routine::new(spec()).unwrap();
    let stored = serde_json::to_string(&routine).unwrap();
    assert!(!stored.contains("notify") && !stored.contains("notices"));
    assert!(serde_json::from_str::<Routine>(&stored).is_ok());
    let mut request = spec();
    request.notify = Some(Notify {
        events: BTreeSet::new(),
        show_name: false,
    });
    assert!(request.validate().is_err());
}
