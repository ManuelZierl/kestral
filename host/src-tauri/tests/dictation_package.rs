use std::path::Path;

#[test]
fn dictation_is_an_optional_headless_provider_without_recording_artifacts() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/dictation/dist");
    let inspection = host_lib::package::inspect(&path).unwrap();
    assert!(inspection.installable, "{:?}", inspection.blocking_error);
    assert!(inspection.artifact_types.is_empty());
    assert_eq!(inspection.capabilities[0].name, "speech.transcribe");
}
