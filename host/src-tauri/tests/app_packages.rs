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
        assert_model_access_is_scoped(&package);
        inspected.push(inspection.id);
    }
    let _ = fs::remove_dir_all(&staging);
    assert!(
        inspected.len() >= 10,
        "found only these packages: {inspected:?}"
    );
}

/// Kestral refuses model calls under a permission that names no provider
/// profile or zone, so an app that asks for one installs but never works.
fn assert_model_access_is_scoped(package: &Path) {
    let app: serde_json::Value =
        serde_json::from_slice(&fs::read(package.join("app.json")).unwrap()).unwrap();
    let requests = app["manifest"]["grant_requests"].as_array();
    for request in requests.into_iter().flatten() {
        if request["scope"]["provider"] != "llm-provider" {
            continue;
        }
        let ids = request["data_scope"]["resource_ids"].as_array();
        assert!(
            ids.is_some_and(|ids| ids.iter().all(|id| id
                .as_str()
                .is_some_and(|id| id.starts_with("llm-zone:") || id.starts_with("llm-profile:")))),
            "{}: model access needs an llm-zone or llm-profile data scope",
            package.display()
        );
    }
}
