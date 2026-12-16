use std::sync::Arc;

use super::*;
use crate::clock::FixedClock;
use crate::ids::{AppId, CapabilityName, GrantId};
use chrono::TimeZone;

#[test]
fn unmatched_outcomes_and_unfinished_runs_fail_live_and_on_restore() {
    let clock = Arc::new(FixedClock::new(
        Utc.with_ymd_and_hms(2026, 7, 10, 12, 0, 0).unwrap(),
    ));
    let mut ledger = RunLedger::new(clock.clone());
    let id = RunId::new("run-state");
    let capability = CapabilityRef {
        provider: AppId::new("notes"),
        capability: CapabilityName::new("create_note"),
    };
    let grant_id = GrantId::new("grant");
    ledger
        .append(LedgerEvent::RunStarted {
            run_id: id.clone(),
            initiator: Initiator::App {
                app_id: AppId::new("chat"),
                reason: "test".into(),
            },
            goal: "test".into(),
        })
        .unwrap();
    let completed = LedgerEvent::CapabilityCompleted {
        run_id: id.clone(),
        capability: capability.clone(),
        grant_id: grant_id.clone(),
        result_sha256: "digest".into(),
        data_scope: DataScope::None,
    };
    let invoked = LedgerEvent::CapabilityInvoked {
        run_id: id.clone(),
        capability,
        grant_id,
        input_sha256: "digest".into(),
        data_scope: DataScope::None,
    };
    let end = LedgerEvent::RunEnded {
        run_id: id,
        terminal_state: RunTerminalState::Completed,
    };
    for (index, invalid) in [completed.clone(), end.clone()].into_iter().enumerate() {
        if index == 1 {
            ledger.append(invoked.clone()).unwrap();
        }
        let mut records = ledger.records().to_vec();
        records.push(LedgerRecord {
            sequence: records.len() as u64,
            recorded_at: clock.now(),
            event: invalid.clone(),
        });
        let expected = ledger.append(invalid.clone()).unwrap_err().to_string();
        assert_eq!(
            ledger.append_batch(vec![invalid]).unwrap_err().to_string(),
            expected
        );
        assert_eq!(
            RunLedger::restore(clock.clone(), records)
                .err()
                .unwrap()
                .to_string(),
            expected
        );
    }
    ledger.append_batch(vec![completed, end]).unwrap();
    RunLedger::restore(clock, ledger.records().to_vec()).unwrap();
}

#[test]
fn batch_append_failure_leaves_no_partial_ledger_or_run_state() {
    let clock = Arc::new(FixedClock::new(
        Utc.with_ymd_and_hms(2026, 7, 10, 12, 0, 0).unwrap(),
    ));
    let mut ledger = RunLedger::new(clock);
    let run_id = RunId::new("run-atomic");
    let capability = CapabilityRef {
        provider: AppId::new("notes"),
        capability: CapabilityName::new("create_note"),
    };
    ledger
        .append(LedgerEvent::RunStarted {
            run_id: run_id.clone(),
            initiator: Initiator::App {
                app_id: AppId::new("chat"),
                reason: "test".into(),
            },
            goal: "test atomic batch".into(),
        })
        .unwrap();

    // Inject an invalid final event after a staged RunEnded record. The
    // public ledger must retain neither staged record on rejection.
    let result = ledger.append_batch(vec![
        LedgerEvent::RunEnded {
            run_id: run_id.clone(),
            terminal_state: RunTerminalState::Completed,
        },
        LedgerEvent::CapabilityCompleted {
            run_id: run_id.clone(),
            capability,
            grant_id: GrantId::new("grant-atomic"),
            result_sha256: "digest".into(),
            data_scope: crate::primitives::grant::DataScope::None,
        },
    ]);

    assert!(matches!(result, Err(KernelError::RunAlreadyEnded(_))));
    assert_eq!(ledger.records().len(), 1);
    assert!(ledger.run_view(&run_id).unwrap().is_active());
    assert_eq!(ledger.active_run_ids(), vec![run_id]);
}

#[test]
fn restore_rebuilds_the_active_run_index() {
    let clock = Arc::new(FixedClock::new(
        Utc.with_ymd_and_hms(2026, 7, 10, 12, 0, 0).unwrap(),
    ));
    let mut ledger = RunLedger::new(clock.clone());
    let active_run = RunId::new("run-active");
    let ended_run = RunId::new("run-ended");
    for run_id in [&active_run, &ended_run] {
        ledger
            .append(LedgerEvent::RunStarted {
                run_id: run_id.clone(),
                initiator: Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "test".into(),
                },
                goal: "test restore".into(),
            })
            .unwrap();
    }
    ledger
        .append_batch(vec![LedgerEvent::RunEnded {
            run_id: ended_run.clone(),
            terminal_state: RunTerminalState::Completed,
        }])
        .unwrap();

    let mut restored = RunLedger::restore(clock, ledger.records().to_vec()).unwrap();

    for history in [&ledger, &restored] {
        assert_eq!(
            history
                .records_for_run(&active_run)
                .map(|r| r.sequence)
                .collect::<Vec<_>>(),
            [0]
        );
        assert_eq!(
            history
                .records_for_run(&ended_run)
                .map(|r| r.sequence)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(!history.run_view(&ended_run).unwrap().is_active());
    }

    assert_eq!(restored.active_run_ids(), vec![active_run]);
    assert!(matches!(
        restored.append(LedgerEvent::RunEnded {
            run_id: ended_run.clone(),
            terminal_state: RunTerminalState::Completed,
        }),
        Err(KernelError::RunAlreadyEnded(run_id)) if run_id == ended_run
    ));
}
