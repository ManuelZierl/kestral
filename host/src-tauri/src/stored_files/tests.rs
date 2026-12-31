use super::*;

struct TemporaryRoot(PathBuf);

impl Drop for TemporaryRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn files() -> (TemporaryRoot, StoredFiles) {
    let root = std::env::temp_dir().join(format!("stored-files-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let files = StoredFiles::new(&root);
    (TemporaryRoot(root), files)
}

#[test]
fn a_file_is_stored_once_and_read_by_its_digest() {
    let (root, files) = files();
    let first = files.keep(b"same", |sha| Ok(sha.to_string())).unwrap();
    let second = files.keep(b"same", |sha| Ok(sha.to_string())).unwrap();
    assert_eq!(first, second);
    assert_eq!(files.read(&first).unwrap(), b"same");
    assert_eq!(fs::read_dir(root.0.join(DIRECTORY)).unwrap().count(), 1);
}

#[test]
fn a_damaged_or_foreign_file_is_never_returned() {
    let (root, files) = files();
    let sha = files.keep(b"image", |sha| Ok(sha.to_string())).unwrap();
    fs::write(root.0.join(DIRECTORY).join(&sha), b"changed").unwrap();
    assert!(files.read(&sha).is_err());
    // Storing the original again repairs it.
    files.keep(b"image", |_| Ok(())).unwrap();
    assert_eq!(files.read(&sha).unwrap(), b"image");

    fs::write(root.0.join("host-config.json"), b"{}").unwrap();
    assert!(files.read("../host-config.json").is_err());
}

#[test]
fn only_unreferenced_files_are_collected() {
    let (_root, files) = files();
    files.collect(|| Ok(BTreeSet::new())).unwrap();
    let kept = files.keep(b"kept", |sha| Ok(sha.to_string())).unwrap();
    let dropped = files.keep(b"dropped", |sha| Ok(sha.to_string())).unwrap();
    assert!(files.collect(|| Err("store unavailable".into())).is_err());
    assert!(files.read(&dropped).is_ok());
    files
        .collect(|| Ok(BTreeSet::from([kept.clone()])))
        .unwrap();
    assert!(files.read(&kept).is_ok());
    assert!(files.read(&dropped).is_err());
}
