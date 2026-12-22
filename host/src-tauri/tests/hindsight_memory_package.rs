use std::fs;
use std::path::PathBuf;

#[test]
fn hindsight_memory_reference_package_passes_host_inspection() {
    let package = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples/hindsight-memory/dist");
    let staging = std::env::temp_dir().join(format!(
        "kestral-hindsight-memory-inspection-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).unwrap();

    let result = host_lib::package::stage_and_inspect(&package, &staging);
    let _ = fs::remove_dir_all(&staging);

    let inspection =
        result.expect("Hindsight Memory must satisfy Kestral's authoritative package contract");
    assert_eq!(inspection.id, "com.ma-zierl.hindsight-memory");
    let secrets: Vec<_> = inspection.secrets.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(secrets, ["hindsight_api_key"]);
}
