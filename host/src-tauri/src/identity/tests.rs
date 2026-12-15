use super::*;
use app_host_kernel::ids::AppId;
use app_host_kernel::primitives::grant::GrantCondition;

fn summary() -> Arc<CuratedIdentitySummary> {
    Arc::new(CuratedIdentitySummary {
        display_name: Some("Ada".into()),
        pronouns: Some("she/her".into()),
        locale: Some("en-GB".into()),
        timezone: Some("Europe/London".into()),
        availability: Some("busy".into()),
    })
}

#[test]
fn manifest_is_a_virtual_identity_provider() {
    let manifest = identity_manifest("abc", "Ada");
    assert_eq!(manifest.app_id, AppId::new("identity.abc"));
    assert_eq!(
        manifest.capabilities[0].name,
        CapabilityName::new(IDENTITY_ASK)
    );
    assert_eq!(manifest.capabilities[0].effect, CapabilityEffect::ReadOnly);
}

#[test]
fn grant_is_exact_and_requires_approval() {
    let request = identity_ask_grant_request("abc", &AppId::new("caller"));
    assert_eq!(request.condition, GrantCondition::RequiresApproval);
    assert!(matches!(request.scope, GrantScope::ExactCapability { .. }));
    assert!(matches!(request.data_scope, DataScope::Resources { .. }));
}

#[test]
fn handler_returns_only_requested_curated_fields() {
    let result = curated_summary(
        &summary(),
        &[IdentityField::DisplayName, IdentityField::Timezone],
    );
    assert_eq!(
        json!(result),
        json!({
            "display_name": "Ada", "timezone": "Europe/London"
        })
    );
    assert!(!json!(result).to_string().contains("she/her"));
}
