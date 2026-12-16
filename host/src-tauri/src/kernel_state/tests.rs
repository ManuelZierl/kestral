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
