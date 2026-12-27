use super::*;
use crate::tests::startup_test_dir;

#[test]
fn download_path_uses_requested_name_and_avoids_existing_files() {
    let directory = startup_test_dir("download-path");
    let first = available_download_path(&directory, "chat-plan.md", |_| false);
    assert_eq!(first, directory.join("chat-plan.md"));

    std::fs::write(&first, "existing").unwrap();
    let second = available_download_path(&directory, "chat-plan.md", |_| false);
    assert_eq!(second, directory.join("chat-plan (1).md"));

    std::fs::write(&second, "existing").unwrap();
    assert_eq!(
        available_download_path(&directory, "chat-plan.md", |_| false),
        directory.join("chat-plan (2).md")
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn download_path_avoids_an_in_flight_reservation() {
    let directory = startup_test_dir("reserved-download-path");
    let reserved = directory.join("chat-plan.md");

    assert_eq!(
        available_download_path(&directory, "chat-plan.md", |candidate| candidate
            == reserved),
        directory.join("chat-plan (1).md")
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn pending_downloads_preserve_every_path_for_the_same_url() {
    let mut pending = PendingDownloads::new();
    let first = PathBuf::from("/tmp/chat-plan.md");
    let second = PathBuf::from("/tmp/chat-plan (1).md");

    reserve_download(&mut pending, "blob:export".to_string(), first.clone());
    reserve_download(&mut pending, "blob:export".to_string(), second.clone());

    assert_eq!(
        take_download(&mut pending, "blob:export", None),
        Some(first)
    );
    assert_eq!(
        take_download(&mut pending, "blob:export", None),
        Some(second)
    );
    assert!(pending.is_empty());
}

#[test]
fn pending_downloads_match_out_of_order_completion_paths() {
    let mut pending = PendingDownloads::new();
    let first = PathBuf::from("/tmp/chat-plan.md");
    let second = PathBuf::from("/tmp/chat-plan (1).md");

    reserve_download(&mut pending, "blob:export".to_string(), first.clone());
    reserve_download(&mut pending, "blob:export".to_string(), second.clone());

    assert_eq!(
        take_download(&mut pending, "blob:export", Some(&second)),
        Some(second)
    );
    assert_eq!(
        take_download(&mut pending, "blob:export", Some(&first)),
        Some(first)
    );
    assert!(pending.is_empty());
}

#[test]
fn download_file_name_never_preserves_parent_components() {
    assert_eq!(
        download_file_name(Path::new("../../chat-plan.md")),
        "chat-plan.md"
    );
    assert_eq!(download_file_name(Path::new("")), "download");
}
