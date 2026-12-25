use super::{Artifact, ArtifactDataClass, Provenance};
use crate::ids::{AppId, ArtifactId, ArtifactTypeName, CapabilityName, GrantId, RunId};
use crate::primitives::capability::CapabilityRef;
use chrono::Utc;

#[test]
fn alpha_artifact_wire_data_defaults_to_local_only() {
    let value = serde_json::json!({
        "artifact_id": "artifact-1", "artifact_type": "summary",
        "title": "Summary", "content": {"ok": true},
        "provenance": {
            "run_id": "run-1",
            "capability": {"provider": "app", "capability": "produce"},
            "grant_id": "grant-1", "produced_by": "app",
            "recorded_at": Utc::now()
        }
    });
    let artifact: Artifact = serde_json::from_value(value).unwrap();
    assert_eq!(artifact.data_class, ArtifactDataClass::LocalOnly);
    assert!(artifact.derived_from.is_empty());
    assert!(artifact.purge.is_none());
}

#[test]
fn local_only_defaults_are_omitted_from_new_wire_data() {
    let artifact = Artifact {
        purge: None,
        artifact_id: ArtifactId::new("artifact-1"),
        artifact_type: ArtifactTypeName::new("summary"),
        title: "Summary".into(),
        content: serde_json::json!({"ok": true}),
        provenance: Provenance {
            run_id: RunId::new("run-1"),
            capability: CapabilityRef {
                provider: AppId::new("app"),
                capability: CapabilityName::new("produce"),
            },
            grant_id: GrantId::new("grant-1"),
            produced_by: AppId::new("app"),
            recorded_at: Utc::now(),
        },
        data_class: ArtifactDataClass::LocalOnly,
        derived_from: Vec::new(),
    };
    let value = serde_json::to_value(artifact).unwrap();
    assert!(value.get("data_class").is_none());
    assert!(value.get("derived_from").is_none());
}
