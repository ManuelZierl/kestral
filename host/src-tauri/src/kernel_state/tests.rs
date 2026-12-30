use super::*;
use app_host_kernel::durable::{CommitOutcome, KernelStateStore};
use uuid::Uuid;

fn temp_path() -> PathBuf {
    std::env::temp_dir()
        .join(format!("kernel-state-test-{}", Uuid::new_v4()))
        .join("kernel-state-v1.json")
}

#[test]
fn state_round_trips_and_second_writer_is_locked_out() {
    let path = temp_path();
    let store = FileKernelStateStore::open(path.clone()).unwrap();
    assert_eq!(
        store.commit(&DurableKernelState::empty()),
        CommitOutcome::Committed
    );
    assert_eq!(store.load().unwrap(), Some(DurableKernelState::empty()));
    assert!(FileKernelStateStore::open(path).is_err());
}

#[test]
fn alpha_snapshot_migrates_after_validation_and_bad_suffix_rolls_back() {
    let path = temp_path();
    let store = FileKernelStateStore::open(path.clone()).unwrap();
    let state = DurableKernelState::empty();
    let bytes = include_bytes!(
        "../../tests/fixtures/persistence/alpha-1/whole-profile/kernel-state-v1.json"
    )
    .to_vec();
    fs::write(&path, &bytes).unwrap();
    let kernel = app_host_kernel::kernel::Kernel::with_state_store(
        Arc::new(crate::tests::StartupTestChrome),
        store.clone(),
    )
    .unwrap();
    assert!(kernel.records().is_empty());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    store.finish_migration().unwrap();
    assert!(sqlite::is_database(&path).unwrap());
    assert_eq!(store.load().unwrap(), Some(state.clone()));
    assert!(matches!(
        store.append(1, &[], &[]),
        Some(CommitOutcome::NotCommitted(_))
    ));
    assert_eq!(store.load().unwrap(), Some(state));
}

#[test]
fn invalid_staged_database_preserves_original_snapshot() {
    let path = temp_path();
    let _lock = ProfileLock::acquire(path.clone()).unwrap();
    let original = br#"{"format_version":1}"#;
    fs::write(&path, original).unwrap();
    let mut invalid = DurableKernelState::empty();
    invalid
        .ledger_records
        .push(app_host_kernel::services::ledger::LedgerRecord {
            sequence: 1,
            recorded_at: chrono::Utc::now(),
            event: app_host_kernel::services::ledger::LedgerEvent::RunEnded {
                run_id: app_host_kernel::ids::new_run_id(),
                terminal_state: app_host_kernel::primitives::run::RunTerminalState::Interrupted,
            },
        });
    assert!(sqlite::stage_and_replace(&path, invalid).is_err());
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
#[ignore = "disk-backed 100k-event durability benchmark"]
fn measure_durable_run_appends() {
    use app_host_kernel::{
        kernel::Kernel,
        primitives::run::{Initiator, RunTerminalState},
    };
    let chrome = Arc::new(crate::tests::StartupTestChrome);
    let mut seed = Kernel::new(chrome.clone());
    let mut app = crate::chat_app::chat_manifest_for_kernel(&seed).manifest;
    app.capabilities.clear();
    app.surfaces.clear();
    let manifest = app_host_kernel::manifest::seal(app);
    let id = manifest.manifest.app_id.clone();
    let prepared = seed.prepare_install(manifest, Default::default()).unwrap();
    seed.commit_install(prepared.await_approval()).unwrap();
    let run = |kernel: &mut Kernel| {
        let run = kernel
            .start_run(
                Initiator::App {
                    app_id: id.clone(),
                    reason: "measurement".into(),
                },
                "measure",
            )
            .unwrap();
        kernel.end_run(&run, RunTerminalState::Completed).unwrap();
    };
    for prior in [0, 100_000] {
        for _ in 0..prior / 2 {
            run(&mut seed);
        }
        let path = temp_path();
        let store = FileKernelStateStore::open(path.clone()).unwrap();
        let state = DurableKernelState {
            installed_apps: seed.installed_apps().cloned().collect(),
            ledger_records: seed.records().to_vec(),
            ..Default::default()
        };
        assert_eq!(store.commit(&state), CommitOutcome::Committed);
        let mut kernel = Kernel::with_state_store(chrome.clone(), store.clone()).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..500 {
            run(&mut kernel);
        }
        eprintln!(
            "{prior} prior events: 1000 durable appends in {:?}",
            start.elapsed()
        );
        assert_eq!(
            store.load().unwrap().unwrap().ledger_records.len(),
            prior + 1000
        );
        drop(kernel);
        drop(store);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn corrupt_state_fails_instead_of_starting_empty() {
    let path = temp_path();
    let store = FileKernelStateStore::open(path.clone()).unwrap();
    assert_eq!(
        store.commit(&DurableKernelState::empty()),
        CommitOutcome::Committed
    );
    drop(store);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE projection SET hash=zeroblob(32)", [])
        .unwrap();
    let store = FileKernelStateStore::open(path).unwrap();
    assert!(store.load().unwrap_err().contains("checksum mismatch"));
}

#[test]
fn missing_required_ledger_field_is_rejected() {
    let path = temp_path();
    let state = serde_json::json!({
        "installed_apps": [],
        "grants": [],
        "revoked_grant_ids": [],
        "ledger_records": [{
            "sequence": 0,
            "recorded_at": "2026-01-01T00:00:00Z",
            "event": {
                "kind": "invocation-cancelled",
                "run_id": "run-missing-field",
                "capability": {
                    "provider": "provider",
                    "capability": "old-shape"
                }
            }
        }],
        "artifacts": []
    });
    let document = KernelStateDocument {
        format_version: FORMAT_VERSION,
        state_sha256: FileKernelStateStore::checksum_serializable(&state).unwrap(),
        state,
    };
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();

    let error = FileKernelStateStore::open(path)
        .unwrap()
        .load()
        .unwrap_err();
    assert!(error.contains("data_scope"), "{error}");
}

#[test]
fn raw_checksum_removes_only_json_formatting_whitespace() {
    let raw = RawValue::from_string(
        r#"{ "message": "space and \"quote\" and \\ slash", "nested": [ 1, 2 ] }"#.into(),
    )
    .unwrap();
    let expected =
        Sha256::digest(br#"{"message":"space and \"quote\" and \\ slash","nested":[1,2]}"#);

    assert_eq!(
        FileKernelStateStore::checksum_raw(&raw),
        format!("{expected:x}")
    );
}

/// A populated alpha.1 projection: installed app, issued and revoked grants,
/// a completed Run with an artifact, and a parked approval on an active Run.
fn populated_alpha_state() -> DurableKernelState {
    use crate::test_app::{install_test_app, test_capability_ref, TEST_APP_ID};
    use app_host_kernel::invocation::InvocationRequest;
    use app_host_kernel::kernel::{AuthorizeInvocation, Kernel, PrepareInvocation};
    use app_host_kernel::manifest::GrantRequest;
    use app_host_kernel::primitives::grant::{
        DataScope, GrantCondition, GrantDuration, GrantScope,
    };
    use app_host_kernel::primitives::run::{Initiator, RunTerminalState};

    let memory = app_host_kernel::durable::MemoryKernelStateStore::shared();
    let mut kernel =
        Kernel::with_state_store(Arc::new(crate::tests::StartupTestChrome), memory.clone())
            .unwrap();
    install_test_app(&mut kernel, Default::default()).unwrap();
    let app = app_host_kernel::ids::AppId::new(TEST_APP_ID);
    let grant = |kernel: &mut Kernel, capability: &str, condition| {
        let request = GrantRequest {
            scope: GrantScope::ExactCapability {
                provider: app.clone(),
                capability: test_capability_ref(capability).capability,
            },
            data_scope: DataScope::None,
            condition,
            reason: "migration fixture".into(),
            duration: GrantDuration::NonExpiring,
        };
        match kernel.issue_grant(&app, &request).unwrap() {
            app_host_kernel::services::broker::IssueResult::Issued(grant) => grant,
            other => panic!("{other:?}"),
        }
    };
    grant(&mut kernel, "create", GrantCondition::Silent);
    let revoked = grant(&mut kernel, "delete", GrantCondition::Silent);
    kernel.revoke_grant(&revoked.grant_id).unwrap();
    grant(&mut kernel, "write", GrantCondition::RequiresApproval);
    let initiator = || Initiator::App {
        app_id: app.clone(),
        reason: "fixture".into(),
    };
    let run = kernel.start_run(initiator(), "create").unwrap();
    let request = |input: serde_json::Value| InvocationRequest {
        input: input.as_object().unwrap().clone(),
        data_scope: DataScope::None,
    };
    let PrepareInvocation::Prepared(prepared) = kernel
        .prepare_invocation(
            &run,
            &test_capability_ref("create"),
            request(serde_json::json!({"title": "t", "body": "kept"})),
        )
        .unwrap()
    else {
        panic!("create refused")
    };
    let AuthorizeInvocation::Authorized(authorized) = kernel
        .authorize_invocation(prepared.await_approval())
        .unwrap()
    else {
        panic!("create not authorized")
    };
    kernel.finalize_invocation(authorized.execute()).unwrap();
    kernel.end_run(&run, RunTerminalState::Completed).unwrap();
    let parked = kernel.start_run(initiator(), "write").unwrap();
    let PrepareInvocation::Prepared(prepared) = kernel
        .prepare_invocation_with_timeout(
            &parked,
            &test_capability_ref("write"),
            request(serde_json::json!({"target": "item-1", "body": "later"})),
            std::time::Duration::from_secs(3600),
        )
        .unwrap()
    else {
        panic!("write refused")
    };
    kernel.park_invocation(prepared).unwrap();
    let state = memory.load().unwrap().unwrap();
    assert_eq!(state.artifacts.len(), 1);
    assert_eq!(state.pending_approvals.len(), 1);
    assert_eq!(state.revoked_grant_ids.len(), 1);
    state
}

fn write_alpha_document(path: &std::path::Path, state: &DurableKernelState) {
    // The alpha.1 writer serialized the typed envelope (field order kept).
    let document = KernelStateDocument {
        format_version: 1,
        state_sha256: FileKernelStateStore::checksum_serializable(state).unwrap(),
        state,
    };
    fs::write(path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
}

#[test]
fn populated_alpha_snapshot_migrates_losslessly_and_restarts_with_its_approval() {
    let path = temp_path();
    let state = populated_alpha_state();
    let store = FileKernelStateStore::open(path.clone()).unwrap();
    write_alpha_document(&path, &state);
    let chrome = Arc::new(crate::tests::StartupTestChrome);
    let kernel =
        app_host_kernel::kernel::Kernel::with_state_store(chrome.clone(), store.clone()).unwrap();
    let records = kernel.records().to_vec();
    let approvals = kernel.waiting_approvals();
    assert_eq!(approvals.len(), 1);
    store.finish_migration().unwrap();
    assert!(sqlite::is_database(&path).unwrap());
    assert_eq!(
        FileKernelStateStore::read_persisted(&path).unwrap(),
        Some(state.clone())
    );
    drop(kernel);
    drop(store);

    let store = FileKernelStateStore::open(path.clone()).unwrap();
    let kernel = app_host_kernel::kernel::Kernel::with_state_store(chrome, store).unwrap();
    assert_eq!(kernel.records(), records.as_slice());
    assert_eq!(
        kernel.waiting_approvals()[0].prompt.run_id,
        approvals[0].prompt.run_id
    );
    assert_eq!(
        kernel.artifacts().cloned().collect::<Vec<_>>(),
        state.artifacts
    );
    drop(kernel);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn concurrent_export_reader_does_not_make_a_commit_indeterminate() {
    let path = temp_path();
    let store = FileKernelStateStore::open(path.clone()).unwrap();
    let state = DurableKernelState::empty();
    assert_eq!(store.commit(&state), CommitOutcome::Committed);
    let (held, release) = std::sync::mpsc::channel();
    let reader_path = path.clone();
    let reader = std::thread::spawn(move || {
        let mut connection = rusqlite::Connection::open(&reader_path).unwrap();
        let transaction = connection.transaction().unwrap();
        let _: i64 = transaction
            .query_row("SELECT count(*) FROM ledger", [], |row| row.get(0))
            .unwrap();
        held.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        transaction.commit().unwrap();
    });
    release.recv().unwrap();
    assert_eq!(store.commit(&state), CommitOutcome::Committed);
    reader.join().unwrap();
    drop(store);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn load_discards_abandoned_conversion_candidates() {
    let path = temp_path();
    let store = FileKernelStateStore::open(path.clone()).unwrap();
    write_alpha_document(&path, &DurableKernelState::empty());
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let abandoned = path.with_file_name(format!(".{name}.{}.tmp", Uuid::new_v4()));
    let abandoned_journal = path.with_file_name(format!(".{name}.{}.tmp-journal", Uuid::new_v4()));
    let unrelated = path.with_file_name(format!(".{name}.not-a-uuid.tmp"));
    for file in [&abandoned, &abandoned_journal, &unrelated] {
        fs::write(file, b"x").unwrap();
    }
    assert!(store.load().unwrap().is_some());
    store.finish_migration().unwrap();
    assert_eq!(store.load().unwrap(), Some(DurableKernelState::empty()));
    assert!(!abandoned.exists() && !abandoned_journal.exists());
    assert!(unrelated.exists());
    drop(store);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_released_profile_can_be_opened_while_a_copy_of_the_lock_file_is_still_open() {
    let dir = std::env::temp_dir().join(format!("kestral-lock-{}", uuid::Uuid::new_v4()));
    let path = dir.join("kernel-state-v1.json");
    let lock = ProfileLock::acquire(path.clone()).unwrap();
    // What a child process holds between its creation and its program.
    let copy = lock._file.0.try_clone().unwrap();
    assert!(ProfileLock::acquire(path.clone()).is_err());
    drop(lock);
    ProfileLock::acquire(path).unwrap();
    drop(copy);
    let _ = std::fs::remove_dir_all(dir);
}
