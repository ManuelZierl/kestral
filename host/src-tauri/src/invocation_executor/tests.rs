use super::*;
use crate::tests::{
    failing_kernel, install_counted_provider, install_holder, FailAt, FailingStore,
    INJECTED_FAILURE,
};
use app_host_kernel::ids::AppId;
use app_host_kernel::invocation::InvocationRequest;
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::{DataScope, GrantCondition};
use app_host_kernel::primitives::run::Initiator;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const UNRECORDED: &str = "may have executed";

struct Fixture {
    store: Arc<FailingStore>,
    kernel: Mutex<Kernel>,
    capability: CapabilityRef,
    calls: Arc<AtomicUsize>,
}

fn fixture(fail_at: FailAt, condition: Option<GrantCondition>) -> Fixture {
    let store = FailingStore::new(fail_at);
    let mut kernel = failing_kernel(&store);
    let (capability, calls) = install_counted_provider(&mut kernel, "act", json!({"done": true}));
    install_holder(&mut kernel, &holder(), vec![], &capability, condition);
    Fixture {
        store,
        kernel: Mutex::new(kernel),
        capability,
        calls,
    }
}

fn holder() -> AppId {
    AppId::new("com.example.holder")
}

fn run(fixture: &Fixture) -> Result<Outcome, Failure> {
    let (run, prepared) = {
        let mut kernel = fixture.kernel.lock().unwrap();
        let run = kernel
            .start_run(
                Initiator::App {
                    app_id: holder(),
                    reason: "test".into(),
                },
                "act",
            )
            .unwrap();
        let prepared = kernel
            .prepare_invocation(
                &run,
                &fixture.capability,
                InvocationRequest {
                    input: Default::default(),
                    data_scope: DataScope::None,
                },
            )
            .map_err(|error| error.to_string());
        (run, prepared)
    };
    execute(
        &fixture.kernel,
        &run,
        prepared,
        RunTerminalState::Cancelled,
        |token| token.execute(),
    )
}

#[test]
fn authorization_recording_failure_is_reported_before_dispatch() {
    let fixture = fixture(
        FailAt::Authorization,
        Some(GrantCondition::RequiresApproval),
    );
    let Err(failure) = run(&fixture) else {
        panic!("authorization recording failure must fail the invocation");
    };
    assert!(!failure.dispatched);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    let message = failure.message();
    assert!(message.contains(INJECTED_FAILURE), "{message}");
    assert!(!message.contains(UNRECORDED), "{message}");
    assert!(fixture.kernel.try_lock().is_ok());
}

#[test]
fn finalization_recording_failure_is_reported_after_dispatch() {
    let fixture = fixture(FailAt::Finalization, Some(GrantCondition::Silent));
    let Err(failure) = run(&fixture) else {
        panic!("finalization recording failure must fail the invocation");
    };
    assert!(failure.dispatched);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    let message = failure.message();
    assert!(message.contains(INJECTED_FAILURE), "{message}");
    assert!(
        message.contains("may have executed, but recording failed")
            && message.contains("Verify its effects before retrying"),
        "{message}"
    );
    assert!(fixture.kernel.try_lock().is_ok());
}

#[test]
fn run_end_failure_after_completion_keeps_the_dispatched_warning() {
    let fixture = fixture(FailAt::RunEnd, Some(GrantCondition::Silent));
    let Err(failure) = run(&fixture) else {
        panic!("a Run that cannot be closed must fail the invocation");
    };
    assert!(failure.dispatched);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.store.run_ends(), [RunTerminalState::Completed]);
    let message = failure.message();
    assert!(message.contains("failed to close run"), "{message}");
    assert!(message.contains(INJECTED_FAILURE), "{message}");
    assert!(message.contains(UNRECORDED), "{message}");
}

#[test]
fn run_end_failure_after_refusal_is_not_reported_as_dispatched() {
    let fixture = fixture(FailAt::RunEnd, None);
    let Err(failure) = run(&fixture) else {
        panic!("a Run that cannot be closed must fail the invocation");
    };
    assert!(!failure.dispatched);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.store.run_ends(), [RunTerminalState::Cancelled]);
    let message = failure.message();
    assert!(message.contains("failed to close run"), "{message}");
    assert!(!message.contains(UNRECORDED), "{message}");
}

#[test]
fn prepare_error_fails_the_run_without_dispatch() {
    let fixture = fixture(FailAt::Authorization, Some(GrantCondition::Silent));
    let run_id = fixture
        .kernel
        .lock()
        .unwrap()
        .start_run(
            Initiator::App {
                app_id: holder(),
                reason: "test".into(),
            },
            "act",
        )
        .unwrap();
    let Err(failure) = execute(
        &fixture.kernel,
        &run_id,
        Err("prepare failed".into()),
        RunTerminalState::Cancelled,
        |_| unreachable!("an unprepared invocation must not dispatch"),
    ) else {
        panic!("a prepare error must fail the invocation");
    };
    assert!(!failure.dispatched);
    assert_eq!(failure.message(), "prepare failed");
    assert_eq!(fixture.store.run_ends(), [RunTerminalState::Failed]);
}

#[test]
fn recorded_success_reports_dispatch() {
    let fixture = fixture(FailAt::Authorization, Some(GrantCondition::Silent));
    let Ok(outcome) = run(&fixture) else {
        panic!("a silent grant records no approval and must succeed");
    };
    assert!(outcome.dispatched);
    assert!(matches!(outcome.result, InvocationResult::Completed { .. }));
    assert_eq!(fixture.store.run_ends(), [RunTerminalState::Completed]);
}

#[test]
fn terminal_state_follows_the_invocation_result() {
    let refused = |reason| Ok(InvocationResult::Refused { reason });
    for (result, expected) in [
        (
            Ok(InvocationResult::Completed {
                result: json!({}),
                artifacts: vec![],
            }),
            RunTerminalState::Completed,
        ),
        (
            refused(RefusalReason::Cancelled),
            RunTerminalState::Cancelled,
        ),
        (
            refused(RefusalReason::NoGrant),
            RunTerminalState::Interrupted,
        ),
        (
            refused(RefusalReason::ApprovalDenied),
            RunTerminalState::Interrupted,
        ),
        (
            Ok(InvocationResult::Failed {
                error: "handler".into(),
            }),
            RunTerminalState::Failed,
        ),
        (Err("recording".into()), RunTerminalState::Failed),
    ] {
        assert_eq!(
            terminal_state(&result, RunTerminalState::Interrupted),
            expected
        );
    }
}
