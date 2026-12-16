use std::path::Path;

#[test]
fn search_package_is_intact_and_requires_explicit_approval() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/web-search/dist");
    let inspection = host_lib::package::inspect(&path).unwrap();
    assert!(inspection.installable, "{:?}", inspection.blocking_error);
    assert_eq!(inspection.artifact_types, ["web-sources"]);
    let document = host_lib::package::read_document(&path).unwrap();
    assert_eq!(document.consumer_grant_requests.len(), 1);
    let grant = &document.consumer_grant_requests[0];
    assert_eq!(grant.holder.as_str(), "chat");
    let request = serde_json::to_value(&grant.request).unwrap();
    assert_eq!(request["condition"], "requires-approval");
    assert_eq!(request["scope"]["capability"], "web.search");
}
