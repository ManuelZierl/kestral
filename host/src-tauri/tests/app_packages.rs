use std::fs;
use std::path::Path;

/// Every package committed under `apps/` must be installable by this host.
#[test]
fn committed_app_packages_pass_host_inspection() {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let staging =
        std::env::temp_dir().join(format!("kestral-app-inspection-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).unwrap();

    let mut inspected = Vec::new();
    for entry in fs::read_dir(apps).unwrap() {
        let package = entry.unwrap().path().join("dist");
        if !package.join("app.json").is_file() {
            continue;
        }
        let inspection = host_lib::package::stage_and_inspect(&package, &staging)
            .unwrap_or_else(|error| panic!("{}: {error}", package.display()));
        assert!(
            inspection.installable,
            "{}: {:?}",
            package.display(),
            inspection.blocking_error
        );
        inspected.push(inspection.id);
    }
    let _ = fs::remove_dir_all(&staging);
    assert!(
        inspected.len() >= 10,
        "found only these packages: {inspected:?}"
    );
}
