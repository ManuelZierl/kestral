use crate::helpers::*;
use app_host_kernel::ids::{AppId, RunId};

#[test]
#[ignore = "manual in-memory scaling measurement; excludes durable snapshot IO"]
fn measure_run_transitions_at_100k_events() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    for batch in 0..=50 {
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            let id = chat_message_run(&mut kernel, "measure");
            kernel.end_run(&id, RunTerminalState::Completed).unwrap();
        }
        if batch % 10 == 0 {
            eprintln!(
                "{} prior events: 1000 runs in {:?}",
                batch * 2000,
                start.elapsed()
            );
        }
    }
}

#[test]
fn records_are_sequenced() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    let run_id = chat_message_run(&mut kernel, "take a note");
    kernel
        .end_run(&run_id, RunTerminalState::Completed)
        .unwrap();
    let sequences: Vec<u64> = kernel.records().iter().map(|r| r.sequence).collect();
    assert_eq!(sequences, (0..sequences.len() as u64).collect::<Vec<_>>());
}

#[test]
fn unknown_run_has_no_view() {
    let (kernel, _, _) = test_kernel();
    assert!(matches!(
        kernel
            .run_view(&RunId::new("run-never-started"))
            .unwrap_err(),
        KernelError::UnknownRun(_)
    ));
}

// The append guards are ledger invariants; the kernel exposes no way to
// append directly (that privilege gap is the point), so they are tested
// on the service itself.

#[test]
fn ledger_rejects_events_after_run_end() {
    let mut ledger = RunLedger::new(FixedClock::new(start_time()));
    let run_id = new_run_id();
    ledger
        .append(LedgerEvent::RunStarted {
            run_id: run_id.clone(),
            initiator: Initiator::App {
                app_id: chat_app(),
                reason: "chat message".into(),
            },
            goal: "g".into(),
        })
        .unwrap();
    ledger
        .append(LedgerEvent::RunEnded {
            run_id: run_id.clone(),
            terminal_state: RunTerminalState::Completed,
        })
        .unwrap();
    let error = ledger
        .append(LedgerEvent::RunEnded {
            run_id,
            terminal_state: RunTerminalState::Failed,
        })
        .unwrap_err();
    assert!(matches!(error, KernelError::RunAlreadyEnded(_)));
}

#[test]
fn ledger_rejects_a_second_start_for_the_same_run() {
    let mut ledger = RunLedger::new(FixedClock::new(start_time()));
    let run_id = new_run_id();
    let start = |run_id: RunId, goal: &str| LedgerEvent::RunStarted {
        run_id,
        initiator: Initiator::App {
            app_id: chat_app(),
            reason: "chat message".into(),
        },
        goal: goal.into(),
    };
    ledger.append(start(run_id.clone(), "g")).unwrap();
    let error = ledger.append(start(run_id, "fork history")).unwrap_err();
    assert!(matches!(error, KernelError::RunAlreadyStarted(_)));
}

#[test]
fn child_runs_carry_their_parent() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    let parent = chat_message_run(&mut kernel, "parent goal");
    let child = kernel
        .start_run(
            Initiator::Run {
                app_id: chat_app(),
                parent_run_id: parent.clone(),
            },
            "child goal",
        )
        .unwrap();
    let view = kernel.run_view(&child).unwrap();
    assert_eq!(
        view.initiator,
        Initiator::Run {
            app_id: chat_app(),
            parent_run_id: parent,
        }
    );
}

#[test]
fn child_run_cannot_launder_attribution() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    install_notes(&mut kernel, GrantCondition::Silent);
    let parent = chat_message_run(&mut kernel, "g");
    let error = kernel
        .start_run(
            Initiator::Run {
                app_id: notes_app(),
                parent_run_id: parent,
            },
            "pretend to be notes",
        )
        .unwrap_err();
    assert!(matches!(
        error,
        KernelError::ChildRunAttributionMismatch { .. }
    ));
}

#[test]
fn child_run_requires_active_parent() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    let parent = chat_message_run(&mut kernel, "g");
    kernel
        .end_run(&parent, RunTerminalState::Completed)
        .unwrap();
    let error = kernel
        .start_run(
            Initiator::Run {
                app_id: chat_app(),
                parent_run_id: parent,
            },
            "too late",
        )
        .unwrap_err();
    assert!(matches!(error, KernelError::RunAlreadyEnded(_)));
}

#[test]
fn delegated_child_preserves_caller_and_runs_as_target() {
    let (mut kernel, _, _) = test_kernel();
    install_notes(&mut kernel, GrantCondition::Silent);
    install_chat_with_grant_condition(&mut kernel, GrantCondition::RequiresApproval);
    let parent = chat_message_run(&mut kernel, "ask identity");
    let initiator = Initiator::DelegatedRun {
        app_id: notes_app(),
        parent_run_id: parent.clone(),
        delegated_by: chat_app(),
    };
    assert!(matches!(
        kernel.start_run(initiator, "without a grant decision"),
        Err(KernelError::DelegationNotAuthorized)
    ));
    let app_host_kernel::PrepareInvocation::Prepared(token) = kernel
        .prepare_invocation(
            &parent,
            &create_note_ref(),
            InvocationRequest {
                input: obj(json!({"text":"test"})),
                data_scope: DataScope::None,
            },
        )
        .unwrap()
    else {
        panic!("expected preparation")
    };
    let app_host_kernel::AuthorizeInvocation::Authorized(_invocation) =
        kernel.authorize_invocation(token.await_approval()).unwrap()
    else {
        panic!("expected approval")
    };
    let child = kernel
        .start_run(
            Initiator::DelegatedRun {
                app_id: notes_app(),
                parent_run_id: parent.clone(),
                delegated_by: chat_app(),
            },
            "delegated operation",
        )
        .unwrap();
    assert_eq!(
        kernel.run_view(&child).unwrap().initiator,
        Initiator::DelegatedRun {
            app_id: notes_app(),
            parent_run_id: parent,
            delegated_by: chat_app(),
        }
    );
}

#[test]
fn delegated_child_cannot_claim_an_unrelated_caller() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    install_notes(&mut kernel, GrantCondition::Silent);
    let parent = chat_message_run(&mut kernel, "ask identity");
    let error = kernel
        .start_run(
            Initiator::DelegatedRun {
                app_id: notes_app(),
                parent_run_id: parent,
                delegated_by: AppId::new("other-caller"),
            },
            "launder caller",
        )
        .unwrap_err();
    assert!(matches!(
        error,
        KernelError::ChildRunAttributionMismatch { .. }
    ));
}

fn child_of(kernel: &mut Kernel, app_id: AppId, parent: &RunId) -> Result<RunId, KernelError> {
    kernel.start_run(
        Initiator::Run {
            app_id,
            parent_run_id: parent.clone(),
        },
        "child",
    )
}

fn run_count(kernel: &Kernel) -> usize {
    kernel
        .records()
        .iter()
        .filter(|record| matches!(record.event, LedgerEvent::RunStarted { .. }))
        .count()
}

#[test]
fn child_budget_covers_nested_descendants_and_is_never_refilled() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    let root = chat_message_run(&mut kernel, "routine");
    kernel.limit_children(&root, 2).unwrap();
    let child = child_of(&mut kernel, chat_app(), &root).unwrap();
    // A grandchild spends the root's budget, not only its own parent's.
    child_of(&mut kernel, chat_app(), &child).unwrap();
    assert!(!kernel.child_limit_hit(&root));
    // Re-applying the limit (as after an approval resume) never refills it.
    kernel.limit_children(&root, 2).unwrap();
    let started = run_count(&kernel);

    let error = child_of(&mut kernel, chat_app(), &child).unwrap_err();

    assert!(matches!(error, KernelError::ChildBudgetExhausted(ref id) if *id == root));
    assert!(kernel.child_limit_hit(&root));
    assert_eq!(
        run_count(&kernel),
        started,
        "a refused child is not recorded"
    );
    kernel.end_run(&root, RunTerminalState::Failed).unwrap();
    assert!(!kernel.child_limit_hit(&root));
    assert!(matches!(
        kernel.limit_children(&root, 1),
        Err(KernelError::RunAlreadyEnded(_))
    ));
}

#[test]
fn exhausted_outer_budget_does_not_charge_an_inner_budget() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    let root = chat_message_run(&mut kernel, "routine");
    kernel.limit_children(&root, 1).unwrap();
    let child = child_of(&mut kernel, chat_app(), &root).unwrap();
    kernel.limit_children(&child, 1).unwrap();

    assert!(matches!(
        child_of(&mut kernel, chat_app(), &child),
        Err(KernelError::ChildBudgetExhausted(ref id)) if *id == root
    ));
    assert!(!kernel.child_limit_hit(&child));
    kernel.end_run(&root, RunTerminalState::Completed).unwrap();
    // Only the inner limit remains; its single child was never spent.
    child_of(&mut kernel, chat_app(), &child).unwrap();
    assert!(matches!(
        child_of(&mut kernel, chat_app(), &child),
        Err(KernelError::ChildBudgetExhausted(ref id)) if *id == child
    ));
}

#[test]
fn delegated_children_spend_the_callers_root_budget() {
    let (mut kernel, _, _) = test_kernel();
    install_notes(&mut kernel, GrantCondition::Silent);
    install_chat_with_grant_condition(&mut kernel, GrantCondition::RequiresApproval);
    let root = chat_message_run(&mut kernel, "routine");
    kernel.limit_children(&root, 1).unwrap();
    let app_host_kernel::PrepareInvocation::Prepared(token) = kernel
        .prepare_invocation(
            &root,
            &create_note_ref(),
            InvocationRequest {
                input: obj(json!({"text":"test"})),
                data_scope: DataScope::None,
            },
        )
        .unwrap()
    else {
        panic!("expected preparation")
    };
    let app_host_kernel::AuthorizeInvocation::Authorized(_invocation) =
        kernel.authorize_invocation(token.await_approval()).unwrap()
    else {
        panic!("expected approval")
    };
    let delegated = kernel
        .start_run(
            Initiator::DelegatedRun {
                app_id: notes_app(),
                parent_run_id: root.clone(),
                delegated_by: chat_app(),
            },
            "delegated operation",
        )
        .unwrap();

    // The delegated provider's own nested child still counts against the
    // caller's root Run.
    let error = child_of(&mut kernel, notes_app(), &delegated).unwrap_err();

    assert!(matches!(error, KernelError::ChildBudgetExhausted(ref id) if *id == root));
    assert!(kernel.child_limit_hit(&root));
    assert!(matches!(
        kernel.start_run(
            Initiator::DelegatedRun {
                app_id: notes_app(),
                parent_run_id: root.clone(),
                delegated_by: chat_app(),
            },
            "second delegated operation",
        ),
        Err(KernelError::ChildBudgetExhausted(ref id)) if *id == root
    ));
}
