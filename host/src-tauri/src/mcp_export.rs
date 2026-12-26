//! Virtual principals for the outbound MCP gateway.
//!
//! Each enabled export profile materializes as an installed app
//! `mcp-export/<profile-id>` that declares **nothing** — zero capabilities,
//! zero surfaces, zero handlers — and merely *requests* exact grants to the
//! profile's exported capabilities. The gateway then acts as this principal
//! through the ordinary action path: remote reach is exactly the
//! principal's live grants, nothing more, and every remote call is a run
//! attributed to it in the ledger.
//!
//! Installing the principal walks the same trusted-chrome grant
//! confirmation as any app install, so exporting is a local, visible,
//! per-capability decision — and `RequiresApproval` interaction keeps local
//! chrome authoritative for every single call afterwards.

pub(crate) mod lifecycle;

use std::collections::BTreeMap;

use app_host_kernel::ids::{AppId, CapabilityName};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::manifest::{seal, AppManifest, GrantRequest};
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantDuration, GrantScope};

use crate::config::{McpExportInteraction, McpExportProfile, McpExportedCapability};
use crate::tool_mapping::HOST_INPUT_ANNOTATION;
use crate::tool_mapping::{MANAGED_DATA_EXPORT_ANNOTATION, MANAGED_DATA_PROPOSAL_ANNOTATION};

#[cfg(test)]
mod tests;

/// Whether a remote caller can use a capability at all. A remote principal's
/// grants carry no data scope and nothing fills in host-owned input, so an
/// action that needs either would fail after it was approved.
pub fn is_shareable(kernel: &Kernel, provider: &AppId, capability: &CapabilityName) -> bool {
    // These bundled apps work on a thread, folder, artifact, model profile or
    // host snapshot, none of which a sharing profile can name.
    let host_bound = [
        crate::chat_app::chat_app_id(),
        crate::file_resources::file_broker_app_id(),
        crate::artifacts_app::artifacts_app_id(),
        crate::permissions_app::permissions_app_id(),
        crate::llm_provider::llm_provider_app_id(),
    ];
    // Identity actions are for identities asking each other; an agent engine
    // needs the caller's own model permissions.
    if host_bound.contains(provider)
        || provider.as_str().starts_with("identity.")
        || capability.as_str() == crate::chat_app::CHAT_AGENT_ENGINE_CONTRACT
    {
        return false;
    }
    let Ok(app) = kernel.installed_app(provider) else {
        return false;
    };
    let Some(declaration) = app
        .manifest
        .capabilities
        .iter()
        .find(|declaration| &declaration.name == capability)
    else {
        return false;
    };
    let schema = &declaration.input_schema;
    let host_input = schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|properties| {
            properties
                .values()
                .any(|property| property.get(HOST_INPUT_ANNOTATION).is_some())
        });
    !host_input
        && !crate::memory_contract::enabled(schema)
        // Only the app's own open page can hand a file over.
        && !crate::surface_files::enabled(schema)
        && !schema.contains_key(MANAGED_DATA_EXPORT_ANNOTATION)
        && !schema.contains_key(MANAGED_DATA_PROPOSAL_ANNOTATION)
}

pub fn shareable_capabilities(kernel: &Kernel) -> Vec<McpExportedCapability> {
    kernel
        .installed_apps()
        .flat_map(|app| {
            let provider = &app.manifest.app_id;
            app.manifest
                .capabilities
                .iter()
                .filter(|declaration| is_shareable(kernel, provider, &declaration.name))
                .map(|declaration| McpExportedCapability {
                    provider: provider.to_string(),
                    capability: declaration.name.to_string(),
                })
        })
        .collect()
}

/// What a profile must satisfy when the owner changes it. Actions saved earlier
/// are kept, so an older profile stays editable; only new ones are checked.
pub fn check_profile_change(
    kernel: &Kernel,
    saved: Option<&McpExportProfile>,
    next: &McpExportProfile,
) -> Result<(), String> {
    if next.capabilities.is_empty() {
        return Err("Select at least one action to share.".into());
    }
    let refused = next.capabilities.iter().find(|exported| {
        !saved.is_some_and(|saved| saved.capabilities.contains(exported))
            && !is_shareable(
                kernel,
                &AppId::new(&exported.provider),
                &CapabilityName::new(&exported.capability),
            )
    });
    match refused {
        Some(exported) => Err(format!(
            "'{}/{}' cannot be shared with remote clients.",
            exported.provider, exported.capability
        )),
        None => Ok(()),
    }
}

pub fn principal_app_id(profile_id: &str) -> AppId {
    AppId::new(format!("mcp-export/{profile_id}"))
}

fn grant_condition(interaction: McpExportInteraction) -> GrantCondition {
    match interaction {
        McpExportInteraction::RequiresApproval => GrantCondition::RequiresApproval,
        McpExportInteraction::Notify => GrantCondition::Notify,
        McpExportInteraction::Silent => GrantCondition::Silent,
    }
}

fn grant_duration(profile: &McpExportProfile) -> GrantDuration {
    match profile.expires_after_seconds {
        Some(seconds) => GrantDuration::ExpiresAfter { seconds },
        None => GrantDuration::NonExpiring,
    }
}

pub fn principal_install_parts(
    profile_id: &str,
    profile: &McpExportProfile,
) -> (
    app_host_kernel::manifest::SealedManifest,
    BTreeMap<CapabilityName, app_host_kernel::invocation::CapabilityHandler>,
) {
    let app_id = principal_app_id(profile_id);
    let grant_requests: Vec<GrantRequest> = profile
        .capabilities
        .iter()
        .map(|exported| GrantRequest {
            scope: GrantScope::ExactCapability {
                provider: AppId::new(&exported.provider),
                capability: CapabilityName::new(&exported.capability),
            },
            data_scope: DataScope::None,
            condition: grant_condition(profile.interaction),
            reason: format!(
                "Expose '{}/{}' to remote MCP clients through export profile '{}'",
                exported.provider, exported.capability, profile.display_name
            ),
            duration: grant_duration(profile),
        })
        .collect();
    let manifest = seal(AppManifest {
        app_id,
        version: "0.1.0".to_string(),
        display_name: format!("MCP export: {}", profile.display_name),
        description: "Virtual principal for the outbound MCP gateway. Declares no \
                      capabilities or surfaces; remote clients reach exactly this \
                      principal's live grants."
            .to_string(),
        capabilities: Vec::new(),
        surfaces: Vec::new(),
        agents: Vec::new(),
        skills: Vec::new(),
        assistant_profiles: Vec::new(),
        automations: Vec::new(),
        connectors: Vec::new(),
        config_declarations: Vec::new(),
        artifact_types: Vec::new(),
        extension_points: Vec::new(),
        extension_contributions: Vec::new(),
        grant_requests,
        event_subscriptions: Vec::new(),
    });
    (manifest, BTreeMap::new())
}

/// Uninstall the principal: the kernel revokes its grants, cancels its
/// active runs, and forgets it — remote reach ends immediately.
pub fn uninstall_principal(kernel: &mut Kernel, profile_id: &str) -> Result<(), String> {
    kernel
        .uninstall(&principal_app_id(profile_id))
        .map_err(|error| error.to_string())
}

pub fn is_principal_installed(kernel: &Kernel, profile_id: &str) -> bool {
    kernel.installed_app(&principal_app_id(profile_id)).is_ok()
}

pub fn stale_principal_ids(
    kernel: &Kernel,
    profiles: &BTreeMap<String, McpExportProfile>,
    transitions: &BTreeMap<String, bool>,
) -> Vec<String> {
    let desired = |id: &str| {
        transitions
            .get(id)
            .copied()
            .or_else(|| profiles.get(id).map(|profile| profile.enabled))
            .unwrap_or(false)
    };
    kernel
        .installed_apps()
        .filter_map(|app| {
            app.manifest
                .app_id
                .as_str()
                .strip_prefix("mcp-export/")
                .map(str::to_string)
        })
        .filter(|id| !desired(id))
        .collect()
}

pub fn pending_principal_installs(
    kernel: &Kernel,
    profiles: &BTreeMap<String, McpExportProfile>,
    transitions: &BTreeMap<String, bool>,
) -> Vec<(String, McpExportProfile)> {
    profiles
        .iter()
        .filter(|(profile_id, profile)| {
            transitions
                .get(*profile_id)
                .copied()
                .unwrap_or(profile.enabled)
                && !is_principal_installed(kernel, profile_id)
        })
        .map(|(profile_id, profile)| (profile_id.clone(), profile.clone()))
        .collect()
}
