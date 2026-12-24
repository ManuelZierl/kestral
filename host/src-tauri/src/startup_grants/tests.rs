use super::*;
use app_host_kernel::ids::{CapabilityName, ResourceId};

fn prompt() -> GrantIssuancePrompt {
    GrantIssuancePrompt {
        app_id: AppId::new("chat"),
        app_display_name: "Chat".into(),
        scope: GrantScope::ExactCapability {
            provider: AppId::new("notes"),
            capability: CapabilityName::new("notes.read"),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::Silent,
        duration: GrantDuration::NonExpiring,
        reason: "read notes".into(),
    }
}

fn request() -> GrantRequest {
    let prompt = prompt();
    GrantRequest {
        scope: prompt.scope,
        data_scope: prompt.data_scope,
        condition: prompt.condition,
        duration: prompt.duration,
        // A later version may word the reason differently.
        reason: "another wording".into(),
    }
}

#[test]
fn a_refusal_survives_a_restart_until_the_owner_approves() {
    let dir = std::env::temp_dir().join(format!("declined-{}", uuid::Uuid::new_v4()));
    let path = dir.join("declined-permissions.json");
    let chat = AppId::new("chat");

    let mut store = DeclinedPermissions::open(path.clone()).unwrap();
    store.answered(&prompt(), false).unwrap();
    let mut store = DeclinedPermissions::open(path.clone()).unwrap();
    assert!(store.contains(&chat, &request()));
    assert!(!store.contains(&AppId::new("other"), &request()));

    store.answered(&prompt(), true).unwrap();
    let store = DeclinedPermissions::open(path).unwrap();
    assert!(!store.contains(&chat, &request()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_a_model_request_without_a_profile_is_never_asked() {
    let llm = GrantScope::ExactCapability {
        provider: AppId::new("llm-provider"),
        capability: CapabilityName::new("llm.generate"),
    };
    assert!(names_no_model(&llm, &DataScope::None));
    assert!(!names_no_model(
        &llm,
        &DataScope::Resources {
            resource_ids: vec![ResourceId::new("llm-zone:local")]
        }
    ));
    assert!(!names_no_model(&request().scope, &DataScope::None));
}
