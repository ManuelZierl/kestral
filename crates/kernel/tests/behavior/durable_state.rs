use crate::helpers::*;
use std::sync::atomic::{AtomicU8, Ordering};

struct InjectedStore {
    inner: Arc<MemoryKernelStateStore>,
    failure: AtomicU8,
}

impl InjectedStore {
    fn new(inner: Arc<MemoryKernelStateStore>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            failure: AtomicU8::new(0),
        })
    }

    fn fail_before_commit(&self) {
        self.failure.store(1, Ordering::Release);
    }

    fn fail_after_durable_write(&self) {
        self.failure.store(2, Ordering::Release);
    }
}

impl KernelStateStore for InjectedStore {
    fn load(&self) -> Result<Option<DurableKernelState>, String> {
        self.inner.load()
    }

    fn commit(&self, state: &DurableKernelState) -> app_host_kernel::durable::CommitOutcome {
        use app_host_kernel::durable::CommitOutcome;
        match self.failure.swap(0, Ordering::AcqRel) {
            1 => CommitOutcome::NotCommitted("injected failure before commit".into()),
            2 => {
                assert_eq!(self.inner.commit(state), CommitOutcome::Committed);
                CommitOutcome::Indeterminate("injected crash after durable write".into())
            }
            _ => self.inner.commit(state),
        }
    }
}

fn persistent_kernel(
    chrome: Arc<FakeChrome>,
    clock: Arc<FixedClock>,
    store: Arc<dyn KernelStateStore>,
) -> Kernel {
    Kernel::with_clock_and_state_store(chrome, clock, store).unwrap()
}

fn park_chat_approval(
    chrome: Arc<FakeChrome>,
    clock: Arc<FixedClock>,
    store: Arc<dyn KernelStateStore>,
) -> (Kernel, app_host_kernel::ids::RunId, u64) {
    let mut kernel = persistent_kernel(chrome, clock, store);
    install_notes(&mut kernel, GrantCondition::Silent);
    install_chat_with_grant_condition(&mut kernel, GrantCondition::RequiresApproval);
    let run_id = chat_message_run(&mut kernel, "parked approval");
    let prepared = match kernel
        .prepare_invocation(
            &run_id,
            &create_note_ref(),
            InvocationRequest {
                input: obj(json!({"text": "park me"})),
                data_scope: DataScope::None,
            },
        )
        .unwrap()
    {
        app_host_kernel::PrepareInvocation::Prepared(prepared) => prepared,
        app_host_kernel::PrepareInvocation::Refused(result) => {
            panic!("unexpected refusal: {result:?}")
        }
    };
    assert!(prepared.requires_approval());
    let request_id = kernel.park_invocation(prepared).unwrap();
    (kernel, run_id, request_id)
}

#[test]
fn parked_approval_survives_restart_and_resumes_once_without_prompt() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let (kernel, run_id, request_id) =
        park_chat_approval(chrome.clone(), clock.clone(), store.clone());
    let waiting = kernel.waiting_approvals();
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        waiting[0].prompt.input_summary,
        serde_json::to_string_pretty(&json!({"text": "park me"})).unwrap()
    );
    assert_eq!(waiting[0].prompt.capability, create_note_ref());
    let durable = store.load().unwrap().unwrap();
    assert_eq!(durable.pending_approvals.len(), 1);
    assert_eq!(
        durable.pending_approvals[0].grant,
        kernel.grants_for(&chat_app())[0].clone()
    );
    assert!(kernel.run_view(&run_id).unwrap().waiting_for_approval);
    drop(kernel);

    let restart_chrome = FakeChrome::new();
    let mut recovered = persistent_kernel(restart_chrome.clone(), clock.clone(), store.clone());
    assert_eq!(recovered.waiting_approvals().len(), 1);
    assert!(restart_chrome.approval_prompts.lock().unwrap().is_empty());
    assert!(matches!(
        recovered.approve_waiting(request_id),
        Err(KernelError::HandlerNotBound { .. })
    )); // handlers are not restored

    recovered
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .unwrap();
    let second_run = chat_message_run(&mut recovered, "second parked approval");
    let second_prepared = match recovered
        .prepare_invocation(
            &second_run,
            &create_note_ref(),
            InvocationRequest {
                input: obj(json!({"text": "second"})),
                data_scope: DataScope::None,
            },
        )
        .unwrap()
    {
        app_host_kernel::PrepareInvocation::Prepared(prepared) => prepared,
        app_host_kernel::PrepareInvocation::Refused(result) => {
            panic!("unexpected refusal: {result:?}")
        }
    };
    let second_request_id = recovered.park_invocation(second_prepared).unwrap();
    assert_ne!(request_id, second_request_id);
    assert_eq!(
        recovered.deny_waiting(second_request_id).unwrap(),
        InvocationResult::Refused {
            reason: RefusalReason::ApprovalDenied
        }
    );
    let authorized = match recovered.approve_waiting(request_id).unwrap() {
        app_host_kernel::AuthorizeInvocation::Authorized(token) => token,
        app_host_kernel::AuthorizeInvocation::Refused(result) => {
            panic!("unexpected refusal: {result:?}")
        }
    };
    let result = recovered.finalize_invocation(authorized.execute()).unwrap();
    assert!(matches!(result, InvocationResult::Completed { .. }));
    assert!(recovered.waiting_approvals().is_empty());
    assert_eq!(recovered.run_view(&run_id).unwrap().invocations.len(), 1);
    assert!(recovered.approve_waiting(request_id).is_err());
}

#[test]
fn parked_approval_denial_is_terminal_and_revoke_is_revalidated() {
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let (mut kernel, run_id, request_id) =
        park_chat_approval(FakeChrome::new(), clock.clone(), store.clone());
    let denied = kernel.deny_waiting(request_id).unwrap();
    assert_eq!(
        denied,
        InvocationResult::Refused {
            reason: RefusalReason::ApprovalDenied
        }
    );
    assert!(kernel.waiting_approvals().is_empty());
    assert!(kernel.approve_waiting(request_id).is_err());
    assert!(!kernel.run_view(&run_id).unwrap().waiting_for_approval);

    let (mut kernel, _run_id, request_id) = park_chat_approval(FakeChrome::new(), clock, store);
    let grant_id = kernel.grants_for(&chat_app())[0].grant_id.clone();
    kernel.revoke_grant(&grant_id).unwrap();
    let authorized = kernel.approve_waiting(request_id).unwrap();
    assert!(matches!(
        authorized,
        app_host_kernel::AuthorizeInvocation::Refused(InvocationResult::Refused {
            reason: RefusalReason::GrantRevoked
        })
    ));
}

#[test]
fn restart_interrupts_unrelated_runs_without_losing_parked_authority_or_reviving_revoked_grants() {
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let (mut kernel, waiting, _) =
        park_chat_approval(FakeChrome::new(), clock.clone(), store.clone());
    let unrelated = chat_message_run(&mut kernel, "unrelated");
    drop(kernel);
    let mut kernel = persistent_kernel(FakeChrome::new(), clock.clone(), store.clone());
    assert!(!kernel.run_view(&unrelated).unwrap().is_active());
    assert!(kernel.run_view(&waiting).unwrap().waiting_for_approval);
    let grant = kernel.grants_for(&chat_app())[0].grant_id.clone();
    kernel.revoke_grant(&grant).unwrap();
    drop(kernel);
    let kernel = persistent_kernel(FakeChrome::new(), clock, store);
    assert!(kernel.waiting_approvals().is_empty());
    assert!(!kernel.run_view(&waiting).unwrap().is_active());
}

/// How each invocation of a Run ended, in ledger order.
fn outcomes(kernel: &Kernel, run_id: &app_host_kernel::ids::RunId) -> Vec<&'static str> {
    kernel
        .records_for_run(run_id)
        .map(|record| record.event.kind())
        .collect()
}

#[test]
fn expired_parked_approval_is_its_own_outcome_and_never_runs_the_handler() {
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let (mut kernel, run_id, request_id) =
        park_chat_approval(FakeChrome::new(), clock.clone(), store.clone());
    clock.advance_to(start_time() + Duration::minutes(2));
    let settled = kernel.expire_waiting().unwrap();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].request_id, request_id);
    assert_eq!(settled[0].run_id, run_id);
    assert_eq!(settled[0].reason, RefusalReason::ApprovalExpired);
    assert!(kernel.waiting_approvals().is_empty());
    assert!(matches!(
        kernel.approve_waiting(request_id),
        Err(KernelError::UnknownPendingApproval(_))
    ));
    kernel.end_run(&run_id, RunTerminalState::Refused).unwrap();
    assert_eq!(
        outcomes(&kernel, &run_id),
        [
            "run-started",
            "approval-requested",
            "approval-expired",
            "run-ended"
        ]
    );
    assert!(matches!(
        kernel.run_view(&run_id).unwrap().invocations.as_slice(),
        [app_host_kernel::primitives::run::InvocationRecord::Expired { .. }]
    ));

    // The new records reload, and the settled request does not come back.
    let records = kernel.records().to_vec();
    drop(kernel);
    let recovered = persistent_kernel(FakeChrome::new(), clock, store);
    assert_eq!(recovered.records(), records.as_slice());
    assert!(recovered.waiting_approvals().is_empty());
}

#[test]
fn an_answer_after_the_deadline_expires_instead_of_granting() {
    let clock = FixedClock::new(start_time());
    let (mut kernel, run_id, request_id) = park_chat_approval(
        FakeChrome::new(),
        clock.clone(),
        MemoryKernelStateStore::shared(),
    );
    clock.advance_to(start_time() + Duration::minutes(2));
    assert!(matches!(
        kernel.approve_waiting(request_id).unwrap(),
        app_host_kernel::AuthorizeInvocation::Refused(InvocationResult::Refused {
            reason: RefusalReason::ApprovalExpired
        })
    ));
    assert_eq!(
        outcomes(&kernel, &run_id),
        ["run-started", "approval-requested", "approval-expired"]
    );
}

#[test]
fn an_unanswered_request_records_why_it_really_ended() {
    // Revoked before the deadline: the grant ended, not the owner's patience.
    let clock = FixedClock::new(start_time());
    let (mut kernel, run_id, _) = park_chat_approval(
        FakeChrome::new(),
        clock.clone(),
        MemoryKernelStateStore::shared(),
    );
    let grant_id = kernel.grants_for(&chat_app())[0].grant_id.clone();
    kernel.revoke_grant(&grant_id).unwrap();
    assert_eq!(
        kernel.expire_waiting().unwrap()[0].reason,
        RefusalReason::GrantRevoked
    );
    assert_eq!(outcomes(&kernel, &run_id)[2], "invocation-refused");

    // The waiting work stopped before the deadline: a cancellation.
    let (mut kernel, run_id, request_id) =
        park_chat_approval(FakeChrome::new(), clock, MemoryKernelStateStore::shared());
    let cancelled = InvocationResult::Refused {
        reason: RefusalReason::Cancelled,
    };
    assert_eq!(kernel.abandon_waiting(request_id).unwrap(), cancelled);
    assert_eq!(outcomes(&kernel, &run_id)[2], "invocation-cancelled");
    // Already gone, for example with an uninstalled app: nothing to record.
    assert_eq!(kernel.abandon_waiting(request_id).unwrap(), cancelled);
    assert_eq!(outcomes(&kernel, &run_id).len(), 3);
}

#[test]
fn a_failed_expiry_write_keeps_the_request_answerable() {
    let clock = FixedClock::new(start_time());
    let store = InjectedStore::new(MemoryKernelStateStore::shared());
    let (mut kernel, _, _) = park_chat_approval(FakeChrome::new(), clock.clone(), store.clone());
    clock.advance_to(start_time() + Duration::minutes(2));
    store.fail_before_commit();
    assert!(kernel.expire_waiting().is_err());
    assert_eq!(kernel.waiting_approvals().len(), 1);
    assert_eq!(
        kernel.expire_waiting().unwrap()[0].reason,
        RefusalReason::ApprovalExpired
    );
}

#[test]
fn a_child_request_survives_its_interrupted_parent_and_runs_exactly_once() {
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let mut kernel = persistent_kernel(FakeChrome::new(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    install_chat_with_grant_condition(&mut kernel, GrantCondition::RequiresApproval);
    let parent = chat_message_run(&mut kernel, "agent");
    let child = kernel
        .start_run(
            Initiator::Run {
                app_id: chat_app(),
                parent_run_id: parent.clone(),
            },
            "tool call",
        )
        .unwrap();
    let input = obj(json!({"text": "exactly this"}));
    let app_host_kernel::PrepareInvocation::Prepared(prepared) = kernel
        .prepare_invocation(
            &child,
            &create_note_ref(),
            InvocationRequest {
                input: input.clone(),
                data_scope: DataScope::None,
            },
        )
        .unwrap()
    else {
        panic!("refused")
    };
    let request_id = kernel
        .park_invocation_with_timeout(prepared, std::time::Duration::from_secs(8 * 3600))
        .unwrap();
    drop(kernel);

    // The caller's own 60 second budget is long gone; the owner's is not.
    clock.advance_to(start_time() + Duration::hours(7));
    let mut kernel = persistent_kernel(FakeChrome::new(), clock.clone(), store.clone());
    assert_eq!(
        kernel.run_view(&parent).unwrap().terminal_state,
        Some(RunTerminalState::Interrupted)
    );
    assert!(kernel.run_view(&child).unwrap().waiting_for_approval);
    assert_eq!(kernel.run_lineage(&child).unwrap(), [child.clone(), parent]);
    assert_eq!(kernel.waiting_approvals()[0].input, input);
    kernel
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .unwrap();
    let app_host_kernel::AuthorizeInvocation::Authorized(token) =
        kernel.approve_waiting(request_id).unwrap()
    else {
        panic!("approval refused")
    };
    // A crash between approval and execution must not replay the request.
    let mut crashed = persistent_kernel(FakeChrome::new(), clock.clone(), store.clone());
    assert!(crashed.waiting_approvals().is_empty());
    assert!(crashed.approve_waiting(request_id).is_err());
    assert_eq!(
        crashed.run_view(&child).unwrap().terminal_state,
        Some(RunTerminalState::Interrupted)
    );
    drop(crashed);
    drop(token);
}

#[test]
fn terminal_and_uninstall_cleanup_remove_waiting_requests_and_snapshots_filter_them() {
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let (mut kernel, run_id, request_id) =
        park_chat_approval(FakeChrome::new(), clock.clone(), store);
    kernel
        .end_run(&run_id, RunTerminalState::Cancelled)
        .unwrap();
    assert!(kernel.waiting_approvals().is_empty());
    assert!(!kernel.run_view(&run_id).unwrap().waiting_for_approval);
    assert!(matches!(
        kernel.approve_waiting(request_id),
        Err(KernelError::UnknownPendingApproval(_))
    ));

    let store = MemoryKernelStateStore::shared();
    let (mut kernel, _run_id, _request_id) = park_chat_approval(FakeChrome::new(), clock, store);
    kernel.uninstall(&chat_app()).unwrap();
    assert!(kernel.waiting_approvals().is_empty());
}

#[test]
fn tampered_persisted_pending_input_is_rejected_at_restart() {
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let (kernel, _run_id, _request_id) =
        park_chat_approval(FakeChrome::new(), clock.clone(), store.clone());
    drop(kernel);
    let mut state = store.load().unwrap().unwrap();
    state.pending_approvals[0]
        .input
        .insert("unexpected".into(), json!(true));
    assert_eq!(
        store.commit(&state),
        app_host_kernel::durable::CommitOutcome::Committed
    );
    assert!(Kernel::with_clock_and_state_store(FakeChrome::new(), clock, store).is_err());
}

#[test]
fn retention_survives_restart_and_runs_only_on_explicit_maintenance() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let run = kernel
        .start_run(
            Initiator::App {
                app_id: notes_app(),
                reason: "retention".into(),
            },
            "produce artifact",
        )
        .unwrap();
    let artifact = match kernel
        .invoke(&run, &create_note_ref(), obj(json!({"text":"temporary"})))
        .unwrap()
    {
        InvocationResult::Completed { artifacts, .. } => artifacts[0].clone(),
        other => panic!("{other:?}"),
    };
    let kind = artifact.artifact_type.to_string();
    assert!(kernel
        .apply_artifact_retention(Some((kind.clone(), Some(0))))
        .is_err());
    kernel
        .apply_artifact_retention(Some((kind.clone(), Some(2))))
        .unwrap();
    clock.advance_to(start_time() + chrono::Duration::days(2));
    let mut recovered = persistent_kernel(chrome, clock, store);
    assert_eq!(
        recovered.artifact(&artifact.artifact_id).unwrap(),
        &artifact
    );
    recovered.apply_artifact_retention(None).unwrap();
    assert!(recovered
        .artifact(&artifact.artifact_id)
        .unwrap()
        .purge
        .is_some());
    recovered
        .apply_artifact_retention(Some((kind, None)))
        .unwrap();
    assert!(recovered.artifact_retention_days().is_empty());
}

#[test]
fn owner_purge_commits_only_the_tombstone_and_keeps_audit_history() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = InjectedStore::new(MemoryKernelStateStore::shared());
    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let run = kernel
        .start_run(
            Initiator::App {
                app_id: notes_app(),
                reason: "retention".into(),
            },
            "produce artifact",
        )
        .unwrap();
    let original = match kernel
        .invoke(
            &run,
            &create_note_ref(),
            obj(json!({"text":"private-payload"})),
        )
        .unwrap()
    {
        InvocationResult::Completed { artifacts, .. } => artifacts[0].clone(),
        other => panic!("{other:?}"),
    };
    let id = &original.artifact_id;
    store.fail_before_commit();
    assert!(kernel.purge_artifact(id).is_err());
    assert_eq!(kernel.artifact(id).unwrap(), &original);
    let before = store.load().unwrap().unwrap().ledger_records;
    let erased = kernel.purge_artifact(id).unwrap();
    assert!(erased.purge.is_some() && erased.content.is_null());
    assert_eq!(erased.provenance, original.provenance);
    let state = store.load().unwrap().unwrap();
    assert_eq!(before, state.ledger_records);
    assert!(!serde_json::to_string(&state)
        .unwrap()
        .contains("private-payload"));
    let mut recovered = persistent_kernel(chrome, clock, store);
    assert_eq!(recovered.artifact(id).unwrap(), &erased);
    assert!(matches!(
        recovered.purge_artifact(id),
        Err(KernelError::ArtifactPurged(_))
    ));
}

#[test]
fn restart_restores_grants_ledger_artifacts_and_interrupts_active_runs_once() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let grant_id = kernel.grants_for(&notes_app())[0].grant_id.clone();
    let run_id = kernel
        .start_run(
            Initiator::App {
                app_id: notes_app(),
                reason: "durability test".into(),
            },
            "produce durable artifact",
        )
        .unwrap();
    let artifact_id = match kernel
        .invoke(&run_id, &create_note_ref(), obj(json!({"text":"durable"})))
        .unwrap()
    {
        InvocationResult::Completed { artifacts, .. } => artifacts[0].artifact_id.clone(),
        other => panic!("unexpected invocation result: {other:?}"),
    };
    kernel.revoke_grant(&grant_id).unwrap();
    drop(kernel);

    let recovered = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    assert_eq!(
        recovered.run_view(&run_id).unwrap().terminal_state,
        Some(RunTerminalState::Interrupted)
    );
    assert_eq!(
        recovered.artifact(&artifact_id).unwrap().provenance.run_id,
        run_id
    );
    assert!(recovered.grants_for(&notes_app()).is_empty());
    let record_count = recovered.records().len();
    drop(recovered);

    let recovered_again = persistent_kernel(chrome, clock, store);
    assert_eq!(recovered_again.records().len(), record_count);
    assert_eq!(
        recovered_again
            .records()
            .iter()
            .filter(|record| matches!(
                record.event,
                LedgerEvent::RunEnded {
                    terminal_state: RunTerminalState::Interrupted,
                    ..
                }
            ))
            .count(),
        1
    );
}

#[test]
fn restart_tolerates_grant_request_for_an_uninstalled_provider() {
    // A consumer keeps declaring a grant request against a provider the user
    // later uninstalled. Durable recovery must treat that as a dormant request,
    // not corrupt state, so one gone provider cannot brick the host at boot.
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    {
        let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
        install_notes(&mut kernel, GrantCondition::Silent);
        install_chat(&mut kernel); // manifest requests notes/create_note
        kernel.uninstall(&notes_app()).expect("notes uninstalls");
    }

    // Before the fix this aborted restore with UnknownApp(notes) and the host
    // process died in its setup hook.
    let recovered = persistent_kernel(chrome, clock, store);
    assert!(recovered.installed_app(&chat_app()).is_ok());
    assert!(recovered.installed_app(&notes_app()).is_err());
}

#[test]
fn recovered_consumer_rebinds_while_its_provider_is_absent() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    {
        let mut kernel = persistent_kernel(chrome, clock.clone(), store.clone());
        install_notes(&mut kernel, GrantCondition::Silent);
        install_chat(&mut kernel);
        kernel.uninstall(&notes_app()).unwrap();
    }

    let restart_chrome = FakeChrome::new();
    let mut recovered = persistent_kernel(restart_chrome.clone(), clock, store);
    let results = recovered
        .install(seal(chat_manifest(chat_app(), vec![])), BTreeMap::new())
        .expect("consumer rebind stays usable with dormant authority");

    assert_eq!(results, vec![IssueResult::Refused]);
    assert!(restart_chrome.grant_prompts.lock().unwrap().is_empty());
    assert!(recovered.installed_app(&chat_app()).is_ok());
}

#[test]
fn failure_before_commit_changes_neither_memory_nor_recovered_state() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let inner = MemoryKernelStateStore::shared();
    let store = InjectedStore::new(inner.clone());
    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    store.fail_before_commit();
    assert!(kernel
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers()
        )
        .is_err());
    assert_eq!(kernel.installed_apps().count(), 0);
    drop(kernel);
    let recovered = persistent_kernel(chrome, clock, inner);
    assert_eq!(recovered.installed_apps().count(), 0);
}

#[test]
fn recovered_app_with_changed_manifest_reinstalls_instead_of_erroring() {
    // Regression: a bundled app whose manifest drifts across versions is
    // recovered from durable state (no handlers bound). Re-installing the new
    // manifest must succeed — replacing the stale registration — not fail with
    // AppAlreadyInstalled, which previously aborted startup before the host
    // could rehydrate secrets.
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();

    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    kernel
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .expect("v1 installs");
    assert_eq!(kernel.grants_for(&notes_app()).len(), 1);
    let v1_hash = kernel
        .installed_app(&notes_app())
        .unwrap()
        .content_hash
        .clone();
    drop(kernel);

    // Restart: the app registration is restored without its handlers.
    let mut recovered = persistent_kernel(chrome, clock, store);
    assert_eq!(recovered.installed_apps().count(), 1);

    let v1_grant_id = recovered.grants_for(&notes_app())[0].grant_id.clone();

    // A new build ships a behaviorally changed manifest under the same app id.
    let mut drifted = notes_manifest(GrantCondition::Silent);
    drifted.display_name = "Notes (v2)".into();
    drifted.capabilities[0].description = "Create a note from text, differently".into();
    recovered
        .install(seal(drifted), notes_handlers())
        .expect("changed manifest reinstalls rather than erroring");

    let installed = recovered.installed_app(&notes_app()).unwrap();
    assert_eq!(installed.manifest.display_name, "Notes (v2)");
    assert_ne!(installed.content_hash, v1_hash);
    // Grants were re-consented from scratch, not inherited across the code
    // change (same rule as a same-id reinstall after uninstall).
    let grants = recovered.grants_for(&notes_app());
    assert_eq!(grants.len(), 1);
    assert_ne!(grants[0].grant_id, v1_grant_id);
}

#[test]
fn recovered_app_with_compatible_manifest_upgrades_in_place_and_keeps_grants() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();

    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let grant_id = kernel.grants_for(&notes_app())[0].grant_id.clone();
    let installed_at = kernel.installed_app(&notes_app()).unwrap().installed_at;
    drop(kernel);

    let restart_chrome = FakeChrome::new();
    let mut recovered = persistent_kernel(restart_chrome.clone(), clock.clone(), store.clone());
    let record_count = recovered.records().len();
    let mut compatible = notes_manifest(GrantCondition::Silent);
    compatible.version = "2.0.0".into();
    compatible.display_name = "Notes 2".into();
    recovered
        .install(seal(compatible), notes_handlers())
        .expect("a compatible declaration upgrades a dormant app in place");

    let installed = recovered.installed_app(&notes_app()).unwrap();
    assert_eq!(installed.manifest.version, "2.0.0");
    assert_eq!(installed.installed_at, installed_at);
    assert_eq!(recovered.grants_for(&notes_app()).len(), 1);
    assert_eq!(recovered.grants_for(&notes_app())[0].grant_id, grant_id);
    assert_eq!(recovered.records().len(), record_count);
    assert!(
        restart_chrome.grant_prompts.lock().unwrap().is_empty(),
        "intact authority asks trusted chrome nothing"
    );
    drop(recovered);

    let after = persistent_kernel(FakeChrome::new(), clock, store);
    assert_eq!(
        after.installed_app(&notes_app()).unwrap().manifest.version,
        "2.0.0"
    );
    assert_eq!(after.grants_for(&notes_app())[0].grant_id, grant_id);
}

#[test]
fn compatible_upgrade_of_a_dormant_app_re_requests_a_grant_revoked_while_dormant() {
    // Regression: a provider replaced during the same startup revokes the
    // grants its consumers held over it. A consumer whose own declaration
    // changed compatibly must still have its missing manifest grants
    // re-requested, exactly like a rebind, instead of silently losing them.
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();

    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let grant_id = kernel.grants_for(&notes_app())[0].grant_id.clone();
    drop(kernel);

    let restart_chrome = FakeChrome::new();
    let mut recovered = persistent_kernel(restart_chrome.clone(), clock.clone(), store.clone());
    recovered.revoke_grant(&grant_id).unwrap();
    assert!(recovered.grants_for(&notes_app()).is_empty());

    let mut compatible = notes_manifest(GrantCondition::Silent);
    compatible.version = "2.0.0".into();
    recovered
        .install(seal(compatible), notes_handlers())
        .expect("compatible upgrade succeeds");

    assert_eq!(
        restart_chrome.grant_prompts.lock().unwrap().len(),
        1,
        "the missing manifest grant is re-requested through trusted chrome"
    );
    let grants = recovered.grants_for(&notes_app());
    assert_eq!(grants.len(), 1);
    assert_ne!(grants[0].grant_id, grant_id);
    assert_eq!(
        recovered
            .installed_app(&notes_app())
            .unwrap()
            .manifest
            .version,
        "2.0.0"
    );
    drop(recovered);

    let after = persistent_kernel(FakeChrome::new(), clock, store);
    assert_eq!(after.grants_for(&notes_app()).len(), 1);
}

#[test]
fn compatible_upgrade_of_a_dormant_app_issues_nothing_when_the_re_request_is_denied() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();

    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let grant_id = kernel.grants_for(&notes_app())[0].grant_id.clone();
    drop(kernel);

    let denying = FakeChrome::new();
    denying.set_grant_decision(ApprovalDecision::Denied);
    let mut recovered = persistent_kernel(denying.clone(), clock, store);
    recovered.revoke_grant(&grant_id).unwrap();
    let mut compatible = notes_manifest(GrantCondition::Silent);
    compatible.version = "2.0.0".into();
    recovered
        .install(seal(compatible), notes_handlers())
        .expect("a denied re-request still upgrades the declaration");

    assert_eq!(denying.grant_prompts.lock().unwrap().len(), 1);
    assert!(recovered.grants_for(&notes_app()).is_empty());
    assert_eq!(
        recovered
            .installed_app(&notes_app())
            .unwrap()
            .manifest
            .version,
        "2.0.0"
    );
}

#[test]
fn rebind_re_requests_a_manifest_grant_that_went_missing_while_dormant() {
    // Regression: a bundled app's install-time grant prompt can be lost (a
    // startup race auto-denies it, or the user revokes the grant later). The
    // app then sits installed but without its declared authority, and nothing
    // ever asked for it again — every use failed with "not permitted" until
    // the user found Settings → Permissions. Rebind now reconciles: restoring
    // a dormant app re-requests exactly the missing manifest grants through
    // trusted chrome.
    let denying = FakeChrome::new();
    denying.set_grant_decision(ApprovalDecision::Denied);
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();

    let mut kernel = persistent_kernel(denying.clone(), clock.clone(), store.clone());
    kernel
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .expect("the app installs even when its grant prompt is denied");
    assert!(kernel.grants_for(&notes_app()).is_empty());
    assert_eq!(denying.grant_prompts.lock().unwrap().len(), 1);
    drop(kernel);

    // Restart: this time trusted chrome (the user) approves the re-request.
    let approving = FakeChrome::new();
    let mut recovered = persistent_kernel(approving.clone(), clock.clone(), store.clone());
    recovered
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .expect("rebind succeeds");
    assert_eq!(
        approving.grant_prompts.lock().unwrap().len(),
        1,
        "rebind re-requests the missing grant through trusted chrome"
    );
    assert_eq!(recovered.grants_for(&notes_app()).len(), 1);

    // The recovered authority is real: an invocation completes.
    let run_id = recovered
        .start_run(
            Initiator::App {
                app_id: notes_app(),
                reason: "rebind reconciliation test".into(),
            },
            "create a note with re-requested authority",
        )
        .unwrap();
    assert!(matches!(
        recovered
            .invoke(&run_id, &create_note_ref(), obj(json!({"text":"back"})))
            .unwrap(),
        InvocationResult::Completed { .. }
    ));
    drop(recovered);

    // And it is durable: the re-issued grant survives the next restart.
    let after = persistent_kernel(FakeChrome::new(), clock, store);
    assert_eq!(after.grants_for(&notes_app()).len(), 1);
}

#[test]
fn rebind_with_intact_authority_asks_chrome_nothing() {
    // A normal restart must stay silent: rebinding an app whose manifest
    // grants are all active collects zero prompts and keeps the same grant.
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();

    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let grant_id = kernel.grants_for(&notes_app())[0].grant_id.clone();
    drop(kernel);

    let restart_chrome = FakeChrome::new();
    let mut recovered = persistent_kernel(restart_chrome.clone(), clock, store);
    recovered
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .expect("rebind succeeds");
    assert!(
        restart_chrome.grant_prompts.lock().unwrap().is_empty(),
        "intact authority is never re-prompted"
    );
    let grants = recovered.grants_for(&notes_app());
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].grant_id, grant_id);
}

#[test]
fn failed_replacement_preserves_the_previous_app_and_its_grants() {
    // Regression (transactional replacement): if the single durable commit of
    // a drifted-manifest replacement fails, the previously working app, its
    // manifest, and its grants must survive untouched — the update path is
    // transactional, not destroy-then-rebuild.
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let inner = MemoryKernelStateStore::shared();
    let store = InjectedStore::new(inner.clone());

    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    kernel
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .expect("v1 installs");
    let v1_grant = kernel.grants_for(&notes_app())[0].grant_id.clone();
    drop(kernel);

    // Restart: the registration is recovered without handlers, so the next
    // install of a drifted manifest goes through the replacement path.
    let mut recovered = persistent_kernel(chrome, clock, store.clone());
    let mut drifted = notes_manifest(GrantCondition::Silent);
    drifted.display_name = "Notes (v2)".into();

    store.fail_before_commit();
    assert!(recovered.install(seal(drifted), notes_handlers()).is_err());

    let installed = recovered.installed_app(&notes_app()).unwrap();
    assert_eq!(installed.manifest.display_name, "Notes");
    let grants = recovered.grants_for(&notes_app());
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].grant_id, v1_grant);
}

#[test]
fn stale_replacement_approval_cannot_overwrite_a_newer_install() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    {
        let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
        install_notes(&mut kernel, GrantCondition::Silent);
    }

    let mut recovered = persistent_kernel(chrome, clock, store);
    let mut v2 = notes_manifest(GrantCondition::Silent);
    v2.version = "2.0.0".into();
    let stale = recovered
        .prepare_install(seal(v2), notes_handlers())
        .unwrap()
        .await_approval();

    recovered.uninstall(&notes_app()).unwrap();
    let mut v3 = notes_manifest(GrantCondition::Silent);
    v3.version = "3.0.0".into();
    recovered.install(seal(v3), notes_handlers()).unwrap();

    assert!(matches!(
        recovered.commit_install(stale),
        Err(KernelError::PreparedInstallStale)
    ));
    assert_eq!(
        recovered
            .installed_app(&notes_app())
            .unwrap()
            .manifest
            .version,
        "3.0.0"
    );
}

#[test]
fn extension_recovery_is_independent_of_app_id_sort_order() {
    // Regression (two-phase recovery): a contributor whose AppId sorts *before*
    // its target must still recover. Restore inserts every app before resolving
    // cross-app contributions, so lexicographic order cannot break a valid pair.
    fn target_manifest() -> AppManifest {
        AppManifest {
            app_id: AppId::new("z-target"),
            version: "1.0.0".into(),
            display_name: "Target".into(),
            description: "Hosts an extension point".into(),
            capabilities: vec![],
            surfaces: vec![],
            agents: vec![],
            skills: vec![],
            assistant_profiles: vec![],
            automations: vec![],
            connectors: vec![],
            config_declarations: vec![],
            artifact_types: vec![],
            extension_points: vec![ExtensionPointDeclaration {
                name: ExtensionPointName::new("sidebar"),
                contract_version: 1,
                context_schema: obj(json!({"type": "object", "additionalProperties": true})),
            }],
            extension_contributions: vec![],
            grant_requests: vec![],
            event_subscriptions: vec![],
        }
    }
    fn contributor_manifest() -> AppManifest {
        AppManifest {
            app_id: AppId::new("a-contributor"),
            version: "1.0.0".into(),
            display_name: "Contributor".into(),
            description: "Contributes a panel".into(),
            capabilities: vec![],
            surfaces: vec![SurfaceDeclaration {
                name: SurfaceName::new("panel"),
                kind: SurfaceKind::Panel,
                title: "Panel".into(),
                description: "A contributed panel".into(),
                intents: vec![],
            }],
            agents: vec![],
            skills: vec![],
            assistant_profiles: vec![],
            automations: vec![],
            connectors: vec![],
            config_declarations: vec![],
            artifact_types: vec![],
            extension_points: vec![],
            extension_contributions: vec![ExtensionContribution {
                target_app: AppId::new("z-target"),
                extension_point: ExtensionPointName::new("sidebar"),
                contract_version: 1,
                surface: SurfaceName::new("panel"),
            }],
            grant_requests: vec![],
            event_subscriptions: vec![],
        }
    }

    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    // Target first: live install resolves the contribution eagerly.
    kernel
        .install(seal(target_manifest()), BTreeMap::new())
        .expect("target installs");
    kernel
        .install(seal(contributor_manifest()), BTreeMap::new())
        .expect("contributor installs");
    drop(kernel);

    let recovered = persistent_kernel(chrome, clock, store);
    assert_eq!(recovered.installed_apps().count(), 2);
    assert!(recovered
        .installed_app(&AppId::new("a-contributor"))
        .is_ok());
    assert!(recovered.installed_app(&AppId::new("z-target")).is_ok());
}

#[test]
fn durable_write_wins_if_process_dies_before_memory_swap() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let inner = MemoryKernelStateStore::shared();
    let store = InjectedStore::new(inner.clone());
    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    store.fail_after_durable_write();
    assert!(kernel
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers()
        )
        .is_err());
    assert_eq!(kernel.installed_apps().count(), 0);
    let recovery_error = kernel
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .unwrap_err();
    assert!(matches!(
        recovery_error,
        KernelError::Durability(message) if message.contains("recovery required")
    ));
    drop(kernel);

    let mut recovered = persistent_kernel(chrome, clock, inner);
    assert_eq!(recovered.installed_apps().count(), 1);
    recovered
        .install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .unwrap();
    assert_eq!(recovered.installed_apps().count(), 1);
    assert_eq!(recovered.grants_for(&notes_app()).len(), 1);
}

#[test]
fn artifact_completion_batch_is_absent_before_commit_and_unique_after_durable_write() {
    for after_durable_write in [false, true] {
        let chrome = FakeChrome::new();
        let clock = FixedClock::new(start_time());
        let inner = MemoryKernelStateStore::shared();
        let store = InjectedStore::new(inner.clone());
        let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
        install_notes(&mut kernel, GrantCondition::Silent);
        let run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: notes_app(),
                    reason: "completion crash".into(),
                },
                "completion crash",
            )
            .unwrap();
        let prepared = match kernel
            .prepare_invocation(
                &run_id,
                &create_note_ref(),
                InvocationRequest {
                    input: obj(json!({"text":"one"})),
                    data_scope: DataScope::None,
                },
            )
            .unwrap()
        {
            app_host_kernel::PrepareInvocation::Prepared(prepared) => prepared,
            _ => panic!("invocation unexpectedly refused"),
        };
        let authorized = match kernel
            .authorize_invocation(prepared.await_approval())
            .unwrap()
        {
            app_host_kernel::AuthorizeInvocation::Authorized(authorized) => authorized,
            _ => panic!("invocation unexpectedly refused"),
        };
        let executed = authorized.execute();
        if after_durable_write {
            store.fail_after_durable_write();
        } else {
            store.fail_before_commit();
        }
        assert!(kernel.finalize_invocation(executed).is_err());
        assert_eq!(kernel.artifacts().count(), 0);
        assert!(matches!(
            kernel.end_run(&run_id, RunTerminalState::Failed),
            Err(KernelError::Durability(message)) if message.contains("recovery required")
        ));
        drop(kernel);

        let recovered = persistent_kernel(chrome, clock, inner);
        let completed = recovered
            .records_for_run(&run_id)
            .filter(|record| matches!(record.event, LedgerEvent::CapabilityCompleted { .. }))
            .count();
        let produced = recovered
            .records_for_run(&run_id)
            .filter(|record| matches!(record.event, LedgerEvent::ArtifactProduced { .. }))
            .count();
        if after_durable_write {
            assert_eq!(
                (completed, produced, recovered.artifacts().count()),
                (1, 1, 1)
            );
        } else {
            assert_eq!(
                (completed, produced, recovered.artifacts().count()),
                (0, 0, 0)
            );
        }
    }
}

#[test]
fn recovery_rejects_completion_without_an_invocation() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    {
        let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
        install_notes(&mut kernel, GrantCondition::Silent);
        let run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: notes_app(),
                    reason: "corruption fixture".into(),
                },
                "produce fixture",
            )
            .unwrap();
        kernel
            .invoke(&run_id, &create_note_ref(), obj(json!({"text": "fixture"})))
            .unwrap();
    }

    let mut state = store.load().unwrap().unwrap();
    state.ledger_records.retain(|record| {
        !matches!(
            record.event,
            LedgerEvent::CapabilityInvoked { .. } | LedgerEvent::ArtifactProduced { .. }
        )
    });
    for (sequence, record) in state.ledger_records.iter_mut().enumerate() {
        record.sequence = sequence as u64;
    }
    state.artifacts.clear();
    assert_eq!(
        store.commit(&state),
        app_host_kernel::durable::CommitOutcome::Committed
    );

    let error = match Kernel::with_clock_and_state_store(chrome, clock, store) {
        Ok(_) => panic!("corrupt completion must be rejected"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        KernelError::Durability(message) if message.contains("no matching invocation")
    ));
}

#[test]
fn recovery_rejects_forged_artifact_producer() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    {
        let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
        install_notes(&mut kernel, GrantCondition::Silent);
        let run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: notes_app(),
                    reason: "corruption fixture".into(),
                },
                "produce fixture",
            )
            .unwrap();
        kernel
            .invoke(&run_id, &create_note_ref(), obj(json!({"text": "fixture"})))
            .unwrap();
    }

    let mut state = store.load().unwrap().unwrap();
    state.artifacts[0].provenance.produced_by = AppId::new("forged-producer");
    assert_eq!(
        store.commit(&state),
        app_host_kernel::durable::CommitOutcome::Committed
    );

    let error = match Kernel::with_clock_and_state_store(chrome, clock, store) {
        Ok(_) => panic!("forged producer must be rejected"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        KernelError::Durability(message) if message.contains("producer disagrees")
    ));
}

#[test]
fn recovery_rejects_non_positive_grant_lifetime() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    {
        let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
        install_notes(&mut kernel, GrantCondition::Silent);
    }

    let mut state = store.load().unwrap().unwrap();
    state.grants[0].expires_at = Some(state.grants[0].issued_at);
    assert_eq!(
        store.commit(&state),
        app_host_kernel::durable::CommitOutcome::Committed
    );

    assert!(matches!(
        Kernel::with_clock_and_state_store(chrome, clock, store),
        Err(KernelError::InvalidGrantDuration)
    ));
}

#[test]
fn revoke_and_uninstall_recover_from_their_single_commit_boundary() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let inner = MemoryKernelStateStore::shared();
    let store = InjectedStore::new(inner.clone());
    let mut kernel = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    install_notes(&mut kernel, GrantCondition::Silent);
    let grant_id = kernel.grants_for(&notes_app())[0].grant_id.clone();

    store.fail_before_commit();
    assert!(kernel.revoke_grant(&grant_id).is_err());
    assert_eq!(kernel.grants_for(&notes_app()).len(), 1);

    store.fail_after_durable_write();
    assert!(kernel.revoke_grant(&grant_id).is_err());
    assert_eq!(kernel.grants_for(&notes_app()).len(), 1);
    drop(kernel);
    let mut recovered = persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    assert!(recovered.grants_for(&notes_app()).is_empty());

    let run_id = recovered
        .start_run(
            Initiator::App {
                app_id: notes_app(),
                reason: "uninstall crash".into(),
            },
            "uninstall crash",
        )
        .unwrap();
    store.fail_after_durable_write();
    assert!(recovered.uninstall(&notes_app()).is_err());
    assert!(recovered.installed_app(&notes_app()).is_ok());
    drop(recovered);

    let recovered = persistent_kernel(chrome, clock, inner);
    assert!(recovered.installed_app(&notes_app()).is_err());
    assert_eq!(
        recovered.run_view(&run_id).unwrap().terminal_state,
        Some(RunTerminalState::Cancelled)
    );
}

#[test]
fn ending_a_parked_run_never_persists_its_approval_with_the_ended_run() {
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let (mut kernel, run_id, _request_id) =
        park_chat_approval(FakeChrome::new(), clock.clone(), store.clone());
    kernel
        .end_run(&run_id, RunTerminalState::Cancelled)
        .unwrap();
    // The snapshot written with `RunEnded` is the last one before a restart.
    let durable = store.load().unwrap().unwrap();
    assert!(durable.pending_approvals.is_empty());
    drop(kernel);

    let recovered = persistent_kernel(FakeChrome::new(), clock, store);
    assert!(recovered.waiting_approvals().is_empty());
    assert!(!recovered.run_view(&run_id).unwrap().is_active());
}

#[test]
fn a_withheld_question_is_never_asked_and_issues_nothing() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let mut kernel = persistent_kernel(chrome.clone(), clock, store);

    let mut prepared = kernel
        .prepare_install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .unwrap();
    assert!(!prepared.restores_registered_app());
    assert_eq!(prepared.withhold_grant_prompts(|_| true).len(), 1);
    kernel.commit_install(prepared.await_approval()).unwrap();

    assert!(chrome.grant_prompts.lock().unwrap().is_empty());
    assert!(kernel.grants_for(&notes_app()).is_empty());
}

fn chat_may_create_notes() -> (AppId, GrantRequest) {
    (
        chat_app(),
        create_note_request(GrantCondition::Silent, GrantDuration::NonExpiring),
    )
}

fn install_notes_for_chat(kernel: &mut Kernel, manifest: AppManifest) -> Result<(), KernelError> {
    let mut prepared = kernel.prepare_install(seal(manifest), notes_handlers())?;
    kernel.add_consumer_grants(&mut prepared, [chat_may_create_notes()])?;
    kernel.commit_install(prepared.await_approval()).map(|_| ())
}

#[test]
fn other_apps_permissions_are_asked_and_committed_with_the_install() {
    let chrome = FakeChrome::new();
    let store = InjectedStore::new(MemoryKernelStateStore::shared());
    let mut kernel =
        persistent_kernel(chrome.clone(), FixedClock::new(start_time()), store.clone());
    install_chat(&mut kernel);

    let mut prepared = kernel
        .prepare_install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .unwrap();
    // A repeated request is one question.
    kernel
        .add_consumer_grants(
            &mut prepared,
            [chat_may_create_notes(), chat_may_create_notes()],
        )
        .unwrap();
    let approval = prepared.await_approval();
    let holders: Vec<_> = chrome
        .grant_prompts
        .lock()
        .unwrap()
        .iter()
        .map(|prompt| prompt.app_id.clone())
        .collect();
    assert_eq!(holders, [notes_app(), chat_app()]);
    assert!(kernel.installed_app(&notes_app()).is_err());

    // Whatever the owner allowed, a failed install leaves nothing behind.
    store.fail_before_commit();
    assert!(kernel.commit_install(approval).is_err());
    assert!(kernel.installed_app(&notes_app()).is_err());
    assert!(kernel.grants_for(&chat_app()).is_empty());

    chrome.set_grant_decision(ApprovalDecision::Denied);
    install_notes_for_chat(&mut kernel, notes_manifest(GrantCondition::Silent)).unwrap();
    assert!(kernel.grants_for(&chat_app()).is_empty());
    kernel.uninstall(&notes_app()).unwrap();

    chrome.set_grant_decision(ApprovalDecision::Approved);
    install_notes_for_chat(&mut kernel, notes_manifest(GrantCondition::Silent)).unwrap();
    let grants = kernel.grants_for(&chat_app());
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].origin, GrantOrigin::UserAdded);
}

#[test]
fn other_apps_permissions_follow_what_the_install_keeps() {
    let chrome = FakeChrome::new();
    let clock = FixedClock::new(start_time());
    let store = MemoryKernelStateStore::shared();
    let restart = || persistent_kernel(chrome.clone(), clock.clone(), store.clone());
    let asked = || std::mem::take(&mut *chrome.grant_prompts.lock().unwrap()).len();

    let mut kernel = restart();
    install_chat(&mut kernel);
    install_notes_for_chat(&mut kernel, notes_manifest(GrantCondition::Silent)).unwrap();
    assert_eq!(asked(), 2);

    // The same app and a compatible update keep the grant, so nothing is asked.
    let mut kernel = restart();
    install_notes_for_chat(&mut kernel, notes_manifest(GrantCondition::Silent)).unwrap();
    let mut updated = notes_manifest(GrantCondition::Silent);
    updated.version = "1.0.1".into();
    let mut kernel = restart();
    install_notes_for_chat(&mut kernel, updated.clone()).unwrap();
    assert_eq!(asked(), 0);
    assert_eq!(kernel.grants_for(&chat_app()).len(), 1);

    // A permission lost while the app was dormant is asked for again.
    let grant = kernel.grants_for(&chat_app())[0].grant_id.clone();
    kernel.revoke_grant(&grant).unwrap();
    let mut kernel = restart();
    install_notes_for_chat(&mut kernel, updated.clone()).unwrap();
    assert_eq!(asked(), 1);
    assert_eq!(kernel.grants_for(&chat_app()).len(), 1);

    // Changed code revokes what others could do with it, then asks afresh.
    updated.capabilities[0].description = "Create a note, differently".into();
    let mut kernel = restart();
    install_notes_for_chat(&mut kernel, updated).unwrap();
    assert_eq!(asked(), 2);
    assert_eq!(kernel.grants_for(&chat_app()).len(), 1);
}

#[test]
fn an_install_cannot_ask_for_authority_beyond_its_own_capabilities() {
    let (mut kernel, _, _) = test_kernel();
    install_chat(&mut kernel);
    let mut prepared = kernel
        .prepare_install(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers(),
        )
        .unwrap();
    let (chat, request) = chat_may_create_notes();
    let over = |provider: AppId, capability: &str| GrantRequest {
        scope: GrantScope::ExactCapability {
            provider,
            capability: CapabilityName::new(capability),
        },
        ..request.clone()
    };

    let mut ask = |holder: AppId, request| {
        kernel
            .add_consumer_grants(&mut prepared, [(holder, request)])
            .unwrap_err()
    };
    assert!(matches!(
        ask(notes_app(), request.clone()),
        KernelError::ConsumerGrantMismatch(_)
    ));
    assert!(matches!(
        ask(chat.clone(), over(chat_app(), "create_note")),
        KernelError::ConsumerGrantMismatch(_)
    ));
    assert!(matches!(
        ask(chat, over(notes_app(), "delete_note")),
        KernelError::UndeclaredCapability { .. }
    ));
    assert!(matches!(
        ask(AppId::new("absent"), request.clone()),
        KernelError::UnknownApp(_)
    ));

    // The holder consented to is the one that must still be there.
    kernel
        .add_consumer_grants(&mut prepared, [chat_may_create_notes()])
        .unwrap();
    let approval = prepared.await_approval();
    kernel.uninstall(&chat_app()).unwrap();
    assert!(kernel.commit_install(approval).is_err());
    assert!(kernel.installed_app(&notes_app()).is_err());
}
