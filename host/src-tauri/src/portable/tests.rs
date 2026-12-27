use super::*;

use std::ffi::OsString;
use std::path::PathBuf;

fn test_paths(label: &str) -> HostPaths {
    let root = std::env::temp_dir().join(format!("kestral-portable-{label}-{}", Uuid::new_v4()));
    HostPaths::resolve_startup_from(root, std::iter::empty::<OsString>(), |_| None).unwrap()
}

fn cleanup(paths: &HostPaths) {
    let _ = fs::remove_dir_all(paths.default_root());
}

#[test]
fn export_import_round_trip_preserves_profile_files_and_app_data() {
    let paths = test_paths("round-trip");
    use crate::kernel_state::FileKernelStateStore;
    use app_host_kernel::durable::{CommitOutcome, KernelStateStore};
    let store = FileKernelStateStore::open(paths.kernel_state_path()).unwrap();
    assert_eq!(
        store.commit(&DurableKernelState::empty()),
        CommitOutcome::Committed
    );
    fs::write(paths.chat_store_path(), br#"{"version":4,"threads":[]}"#).unwrap();
    let image = paths.root().join("chat-images").join("a".repeat(64));
    fs::create_dir_all(image.parent().unwrap()).unwrap();
    fs::write(&image, b"image").unwrap();
    let app_data = paths.root().join("apps/.data/com.example/data.json");
    fs::create_dir_all(app_data.parent().unwrap()).unwrap();
    fs::write(&app_data, br#"{"kept":true}"#).unwrap();
    let archive = paths.default_root().join("round-trip.kestral-portable.zip");
    export(&paths, &archive, false).unwrap();
    drop(store);

    let mut registry = ProfileRegistryService::open(paths.default_root().to_path_buf()).unwrap();
    let result = import(
        &paths,
        &mut registry,
        &archive,
        PortableImportTarget::Fresh {
            display_name: "Imported".into(),
            slug: "imported".into(),
        },
    )
    .unwrap();

    assert_eq!(result.target, "fresh-profile");
    let imported = registry.selected_profile_identity().unwrap();
    assert_eq!(
        FileKernelStateStore::read_persisted(&imported.root.join("kernel-state-v1.json")).unwrap(),
        Some(DurableKernelState::empty())
    );
    assert_eq!(
        fs::read(imported.root.join("chat-threads.json")).unwrap(),
        br#"{"version":4,"threads":[]}"#
    );
    assert_eq!(
        fs::read(imported.root.join("chat-images").join("a".repeat(64))).unwrap(),
        b"image"
    );
    assert_eq!(
        fs::read(imported.root.join("apps/.data/com.example/data.json")).unwrap(),
        br#"{"kept":true}"#
    );
    cleanup(&paths);
}

#[test]
fn tampered_archive_is_rejected_without_creating_a_profile() {
    let paths = test_paths("tampered");
    let archive = paths.default_root().join("tampered.kestral-portable.zip");
    export(&paths, &archive, false).unwrap();
    let mut bytes = fs::read(&archive).unwrap();
    let index = bytes.len() / 2;
    bytes[index] ^= 0xff;
    fs::write(&archive, bytes).unwrap();
    let mut registry = ProfileRegistryService::open(paths.default_root().to_path_buf()).unwrap();
    let before = registry.list_profiles(paths.profile_id()).unwrap().len();

    assert!(import(
        &paths,
        &mut registry,
        &archive,
        PortableImportTarget::Preview
    )
    .is_err());
    assert_eq!(
        registry.list_profiles(paths.profile_id()).unwrap().len(),
        before
    );
    cleanup(&paths);
}

#[test]
fn overwrite_is_staged_then_retains_a_backup_on_restart() {
    let paths = test_paths("overwrite");
    fs::write(paths.chat_store_path(), br#"{"version":4,"threads":[]}"#).unwrap();
    let archive = paths.default_root().join("overwrite.kestral-portable.zip");
    export(&paths, &archive, false).unwrap();
    fs::write(
        paths.chat_store_path(),
        br#"{"version":4,"threads":[{"bad":true}]}"#,
    )
    .unwrap();
    let mut registry = ProfileRegistryService::open(paths.default_root().to_path_buf()).unwrap();

    let staged = import(
        &paths,
        &mut registry,
        &archive,
        PortableImportTarget::OverwriteCurrent {
            confirmation: format!("RESTORE {}", paths.profile_slug()),
        },
    )
    .unwrap();
    assert!(staged.restart_required);
    apply_pending(&paths).unwrap();

    assert_eq!(
        fs::read(paths.chat_store_path()).unwrap(),
        br#"{"version":4,"threads":[]}"#
    );
    assert_eq!(
        fs::read_dir(paths.root().join(BACKUP_DIR)).unwrap().count(),
        1
    );
    assert!(!paths.root().join(REQUEST_FILE).exists());
    cleanup(&paths);
}

fn staged_overwrite() -> HostPaths {
    let paths = test_paths("overwrite-rollback");
    let archive = paths.root().join("workspace.zip");
    export(&paths, &archive, false).unwrap();
    fs::write(paths.chat_store_path(), br#"{"version":4,"threads":[]}"#).unwrap();
    let mut registry = ProfileRegistryService::open(paths.default_root().to_path_buf()).unwrap();
    import(
        &paths,
        &mut registry,
        &archive,
        PortableImportTarget::OverwriteCurrent {
            confirmation: format!("RESTORE {}", paths.profile_slug()),
        },
    )
    .unwrap();
    paths
}

#[test]
fn failed_overwrite_commit_restores_the_retained_original() {
    let paths = staged_overwrite();
    let error = apply_pending_with(&paths, |paths, source| {
        if source.ends_with("candidate") {
            remove_operational_profile_contents(paths)?;
            fs::write(paths.root().join("partial"), b"incomplete").unwrap();
            return Err("injected copy failure".into());
        }
        replace_contents(paths, source)
    })
    .unwrap_err();

    assert!(error.contains("original profile restored"), "{error}");
    assert_eq!(
        fs::read(paths.chat_store_path()).unwrap(),
        br#"{"version":4,"threads":[]}"#
    );
    crate::profile_migration::validate_profile(paths.root(), &paths, false).unwrap();
    assert!(!paths.root().join("partial").exists());
    assert!(!paths.root().join(REQUEST_FILE).exists());
    cleanup(&paths);
}

#[test]
fn partial_removal_and_failed_rollback_resume_from_verified_backup() {
    let paths = staged_overwrite();
    let error = apply_pending_with(&paths, |paths, source| {
        if source.ends_with("candidate") {
            fs::remove_file(paths.chat_store_path()).unwrap();
            return Err("partial deletion".into());
        }
        Err("rollback unavailable".into())
    })
    .unwrap_err();
    assert!(error.contains("recovery required"), "{error}");
    assert!(!error.contains("original profile restored"));
    let marker = paths.root().join(REQUEST_FILE);
    let request: ImportRequest = load_json_document(&marker, "test").unwrap().unwrap();
    assert_eq!(request.phase, ImportPhase::Restoring);
    let backup = paths.root().join(BACKUP_DIR).join(&request.transaction_id);
    fs::remove_dir_all(paths.default_root().join(WORK_DIR)).unwrap();
    fs::write(backup.join("extra"), b"unexpected").unwrap();
    assert!(apply_pending(&paths).unwrap_err().contains("checksum"));
    assert!(marker.exists());
    fs::remove_file(backup.join("extra")).unwrap();
    assert!(apply_pending(&paths)
        .unwrap_err()
        .contains("original profile restored"));
    assert!(!marker.exists());
    assert_eq!(
        fs::read(paths.chat_store_path()).unwrap(),
        br#"{"version":4,"threads":[]}"#
    );
    assert!(!apply_pending(&paths).unwrap());
    cleanup(&paths);
}

#[test]
fn restart_from_each_overwrite_phase() {
    for phase in [
        ImportPhase::BackupRetained,
        ImportPhase::CommitStarted,
        ImportPhase::Committed,
    ] {
        let paths = staged_overwrite();
        let marker = paths.root().join(REQUEST_FILE);
        let mut request: ImportRequest = load_json_document(&marker, "test").unwrap().unwrap();
        let backup = paths.root().join(BACKUP_DIR).join(&request.transaction_id);
        copy_operational_contents(&paths, paths.root(), &backup).unwrap();
        request.backup_sha256 = Some(operational_digest(&paths, &backup).unwrap());
        request.phase = phase;
        persist_request(paths.root(), &request).unwrap();
        if phase == ImportPhase::CommitStarted {
            fs::remove_file(paths.chat_store_path()).unwrap();
        } else if phase == ImportPhase::Committed {
            let work = paths
                .default_root()
                .join(WORK_DIR)
                .join(&request.transaction_id);
            replace_contents(&paths, &work.join("candidate")).unwrap();
            fs::remove_dir_all(work).unwrap();
        }
        assert!(apply_pending(&paths).unwrap());
        assert!(!marker.exists());
        assert!(backup.join("chat-threads.json").exists());
        assert!(!paths.chat_store_path().exists());
        cleanup(&paths);
    }
}
#[test]
fn unsafe_archive_paths_are_refused() {
    for path in ["../escape", "/absolute", "secure\\windows"] {
        assert!(validate_archive_path(path).is_err(), "{path}");
    }
}

#[test]
fn checked_in_v1_fixture_is_strict_and_contains_no_sensitive_payloads() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/portable/v1/empty");
    let manifest: PortableManifest =
        serde_json::from_slice(&fs::read(root.join(MANIFEST)).unwrap()).unwrap();

    validate_manifest(&manifest).unwrap();
    assert!(manifest.contents.is_empty());
    assert!(manifest.apps.is_empty());
    assert!(manifest.secrets.is_empty());
    assert!(manifest.file_resources.is_empty());
}

#[test]
fn export_refuses_a_relative_or_occupied_path_before_writing() {
    let paths = test_paths("refused-destination");

    let relative = Path::new("relative-export.zip");
    assert!(export(&paths, relative, false).is_err());
    assert!(!relative.exists());

    let existing = paths.default_root().join("kept.zip");
    fs::write(&existing, b"keep me").unwrap();
    let error = export(&paths, &existing, false).unwrap_err();
    assert_eq!(serde_json::json!(error)["code"], "export_file_exists");
    assert_eq!(fs::read(&existing).unwrap(), b"keep me");

    export(&paths, &existing, true).unwrap();
    assert_ne!(fs::read(&existing).unwrap(), b"keep me");
    cleanup(&paths);
}
