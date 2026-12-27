use std::collections::BTreeMap;

use app_host_kernel::manifest::{seal, AppManifest};
use app_host_kernel::primitives::capability::{CapabilityDeclaration, CapabilityEffect};

use super::*;

struct Approve;

impl app_host_kernel::services::chrome::TrustedChrome for Approve {
    fn confirm_grant(
        &self,
        _: app_host_kernel::services::chrome::GrantIssuancePrompt,
    ) -> app_host_kernel::services::chrome::ApprovalDecision {
        app_host_kernel::services::chrome::ApprovalDecision::Approved
    }
    fn approve_capability(
        &self,
        _: app_host_kernel::services::chrome::CapabilityApprovalPrompt,
    ) -> app_host_kernel::services::chrome::ApprovalDecision {
        app_host_kernel::services::chrome::ApprovalDecision::Approved
    }
    fn confirm_event_subscriptions(
        &self,
        _: app_host_kernel::services::chrome::EventSubscriptionPrompt,
    ) -> app_host_kernel::services::chrome::ApprovalDecision {
        app_host_kernel::services::chrome::ApprovalDecision::Approved
    }
    fn show_notice(
        &self,
        _: app_host_kernel::services::chrome::ChromeNotice,
    ) -> Result<(), app_host_kernel::services::chrome::ChromeNoticeError> {
        Ok(())
    }
}

fn declaration(name: &str, input_schema: serde_json::Value) -> CapabilityDeclaration {
    CapabilityDeclaration {
        name: CapabilityName::new(name),
        description: name.into(),
        effect: CapabilityEffect::ReadOnly,
        input_schema: input_schema.as_object().unwrap().clone(),
        output_schema: None,
        output_data_class: None,
        projection: false,
    }
}

fn kernel_with(app_id: AppId, capabilities: Vec<CapabilityDeclaration>) -> Kernel {
    let mut kernel = Kernel::new(std::sync::Arc::new(Approve));
    let handlers = capabilities
        .iter()
        .map(|capability| {
            let handler: app_host_kernel::invocation::CapabilityHandler =
                Box::new(|_, _| unreachable!("never invoked"));
            (capability.name.clone(), handler)
        })
        .collect::<BTreeMap<_, _>>();
    let (empty, _) = principal_install_parts("unused", &profile(&[]));
    let manifest = seal(AppManifest {
        app_id,
        capabilities,
        ..empty.manifest
    });
    let prepared = kernel.prepare_install(manifest, handlers).unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    kernel
}

fn profile(capabilities: &[(&str, &str)]) -> McpExportProfile {
    McpExportProfile {
        display_name: "Laptop".into(),
        enabled: false,
        capabilities: capabilities
            .iter()
            .map(|(provider, capability)| McpExportedCapability {
                provider: (*provider).into(),
                capability: (*capability).into(),
            })
            .collect(),
        interaction: McpExportInteraction::RequiresApproval,
        expires_after_seconds: None,
        rate_limit_per_minute: 30,
        expose_results: false,
        expose_artifacts: false,
    }
}

#[test]
fn actions_that_need_a_scope_or_host_input_are_not_shared() {
    let kernel = kernel_with(
        AppId::new("tools"),
        vec![
            declaration("search", serde_json::json!({"type": "object"})),
            declaration(
                "export",
                serde_json::json!({"type": "object", "x-kestral-managed-data-export": {"collection": "tasks"}}),
            ),
            declaration(
                "current",
                serde_json::json!({"type": "object", "properties": {"thread": {"type": "string", "x-kestral-host-input": "current-chat-thread-id"}}}),
            ),
            declaration(
                "extract",
                serde_json::json!({"type": "object", "x-kestral-file-input-v1": true, "properties": {"file": {"type": "string"}}, "required": ["file"]}),
            ),
        ],
    );

    let shared = shareable_capabilities(&kernel);
    assert_eq!(shared, profile(&[("tools", "search")]).capabilities);
    assert!(!is_shareable(
        &kernel,
        &crate::file_resources::file_broker_app_id(),
        &CapabilityName::new("file.read")
    ));

    let search = profile(&[("tools", "search")]);
    assert!(check_profile_change(&kernel, None, &search).is_ok());
    assert!(check_profile_change(&kernel, None, &profile(&[])).is_err());
    let with_export = profile(&[("tools", "search"), ("tools", "export")]);
    assert!(check_profile_change(&kernel, Some(&search), &with_export).is_err());
    // An action saved earlier does not block editing the rest of the profile.
    assert!(check_profile_change(&kernel, Some(&with_export), &with_export).is_ok());
}
