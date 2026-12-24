use std::collections::BTreeMap;
use std::sync::Arc;

use app_host_kernel::ids::{AppId, CapabilityName};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::manifest::{seal, AppManifest, GrantRequest};
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantDuration, GrantScope};
use mcp_adapter::{handlers_for_mcp_server, manifest_for_mcp_server, McpToolDefinition};
use serde_json::json;

use super::*;
use crate::tests::{startup_test_dir, StartupTestChrome};

fn install_server(kernel: &mut Kernel) {
    let tools = vec![McpToolDefinition {
        title: None,
        name: "look".into(),
        description: String::new(),
        input_schema: json!({"type": "object"}).as_object().unwrap().clone(),
        output_schema: None,
    }];
    let provider = super::super::app_id_for_server("tools");
    let manifest = manifest_for_mcp_server(&provider, "Tools", "0.1.0", "Tools", &tools);
    let handlers = handlers_for_mcp_server(&tools, Arc::new(|_, _, _| Ok(json!({}))));
    let prepared = kernel.prepare_install(manifest, handlers).unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
}

fn install_holder(kernel: &mut Kernel, holder: &str) -> AppId {
    let id = AppId::new(holder);
    let manifest = seal(AppManifest {
        app_id: id.clone(),
        version: "0.1.0".into(),
        display_name: holder.into(),
        description: "holder".into(),
        capabilities: vec![],
        surfaces: vec![],
        agents: vec![],
        skills: vec![],
        assistant_profiles: vec![],
        automations: vec![],
        connectors: vec![],
        config_declarations: vec![],
        artifact_types: vec![],
        extension_points: vec![],
        extension_contributions: vec![],
        grant_requests: vec![],
        event_subscriptions: vec![],
    });
    let prepared = kernel.prepare_install(manifest, BTreeMap::new()).unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    id
}

fn request() -> GrantRequest {
    GrantRequest {
        scope: GrantScope::ExactCapability {
            provider: AppId::new("mcp-tools"),
            capability: CapabilityName::new("look"),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::Silent,
        duration: GrantDuration::NonExpiring,
        reason: "test".into(),
    }
}

fn grant(kernel: &mut Kernel, holder: &AppId) {
    let prepared = kernel.prepare_grant(holder, request()).unwrap();
    kernel.commit_grant(prepared.await_approval()).unwrap();
}

#[test]
fn lost_access_is_offered_again_with_approval_per_use_and_only_once() {
    let root = startup_test_dir("remembered-access");
    let mut kernel = Kernel::new(Arc::new(StartupTestChrome));
    install_server(&mut kernel);
    let chat = install_holder(&mut kernel, "chat");
    let revoked = install_holder(&mut kernel, "revoked");
    grant(&mut kernel, &chat);
    grant(&mut kernel, &revoked);
    let grant_id = kernel.grants_for(&revoked)[0].grant_id.clone();
    kernel.revoke_grant(&grant_id).unwrap();

    remember(&root, &kernel, "tools").unwrap();
    kernel
        .uninstall(&super::super::app_id_for_server("tools"))
        .unwrap();
    install_server(&mut kernel);
    assert!(kernel.grants_for(&chat).is_empty());

    let lost = load(&root).unwrap().servers.remove("tools").unwrap();
    let offered = requests(&kernel, lost, Utc::now());

    assert_eq!(offered.keys().collect::<Vec<_>>(), vec![&chat]);
    assert_eq!(offered[&chat].len(), 1);
    assert_eq!(offered[&chat][0].scope, request().scope);
    assert_eq!(
        offered[&chat][0].condition,
        GrantCondition::RequiresApproval
    );

    forget(&root, "tools").unwrap();
    assert!(load(&root).unwrap().servers.is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_expired_grant_is_not_offered_and_a_running_one_keeps_its_end() {
    let kernel = Kernel::new(Arc::new(StartupTestChrome));
    let now = Utc::now();
    let lost = |holder: &str, seconds: i64| Lost {
        holder: AppId::new(holder),
        scope: request().scope,
        data_scope: DataScope::None,
        expires_at: Some(now + chrono::Duration::seconds(seconds)),
    };

    let offered = requests(&kernel, vec![lost("past", -1), lost("soon", 60)], now);

    assert_eq!(offered.len(), 1);
    assert!(matches!(
        offered[&AppId::new("soon")][0].duration,
        GrantDuration::ExpiresAfter { seconds } if seconds.get() == 60
    ));
}
