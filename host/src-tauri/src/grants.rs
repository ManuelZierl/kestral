//! Owner-initiated grant changes. Each request is prepared under the kernel
//! lock, confirmed in trusted chrome without it, then committed.
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::{AppId, ArtifactId, GrantId};
use app_host_kernel::kernel::{Kernel, PreparedGrant};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{
    DataScope, GrantCondition, GrantDuration, GrantScope, GrantStatus,
};
use app_host_kernel::services::broker::{GrantCheck, IssueResult};
use serde::Serialize;

use crate::file_resources::FileResourceRegistryService;
use crate::kernel_access::with_kernel_blocking;
use crate::{artifacts_app, identities, llm_provider, permissions_app};

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantEditorRequest {
    holder: AppId,
    scope: GrantScope,
    data_scope: DataScope,
    condition: GrantCondition,
    duration: GrantDuration,
    reason: String,
    allow_all_provider_scope: bool,
    #[serde(default)]
    acknowledge_less_interactive_mcp: bool,
}

impl GrantEditorRequest {
    fn grant_request(&self) -> Result<GrantRequest, String> {
        if matches!(&self.scope, GrantScope::AllProviderCapabilities { .. })
            && !self.allow_all_provider_scope
        {
            return Err("all-provider scope requires the advanced-scope acknowledgement".into());
        }
        if self.scope.provider().as_str().starts_with("mcp-")
            && self.condition != GrantCondition::RequiresApproval
            && !self.acknowledge_less_interactive_mcp
        {
            return Err(
                "notify or silent MCP access requires acknowledging that future tool calls may proceed without approval"
                    .into(),
            );
        }
        Ok(GrantRequest {
            scope: self.scope.clone(),
            data_scope: self.data_scope.clone(),
            condition: self.condition,
            duration: self.duration,
            reason: if self.reason.trim().is_empty() {
                "Added from the permissions page".into()
            } else {
                self.reason.trim().to_string()
            },
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum PermissionProposalSubmission {
    Issued {
        grant_id: GrantId,
        effective_condition: GrantCondition,
    },
    AlreadyActive {
        grant_id: GrantId,
        effective_condition: GrantCondition,
    },
    Refused,
}

pub(crate) async fn issue_grant_phased(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    holder: AppId,
    request: GrantRequest,
) -> Result<(), String> {
    issue_grant_phased_result(kernel, identities, holder, request)
        .await
        .map(|_| ())
}

pub(crate) async fn issue_grant_phased_result(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    holder: AppId,
    request: GrantRequest,
) -> Result<IssueResult, String> {
    if identities::valid_id(holder.as_str())
        && request.scope.provider() == &llm_provider::llm_provider_app_id()
    {
        let identity = identities::get(identities, holder.as_str())?;
        let pinned = DataScope::Resources {
            resource_ids: vec![llm_provider::llm_profile_resource_id(
                &identity.spec.profile_id,
            )],
        };
        if request.data_scope != pinned {
            return Err("Named identities can only use their pinned model profile".into());
        }
    }
    if identities::valid_id(request.scope.provider().as_str())
        && (!matches!(request.scope, GrantScope::ExactCapability { .. })
            || request.condition != GrantCondition::RequiresApproval)
    {
        return Err(
            "Identity handoffs require an exact capability and approval on each use".into(),
        );
    }
    let prepared = with_kernel_blocking(kernel.clone(), move |kernel| {
        kernel
            .prepare_grant(&holder, request)
            .map_err(|error| error.to_string())
    })
    .await?;
    let approval = tauri::async_runtime::spawn_blocking(move || prepared.await_approval())
        .await
        .map_err(|error| format!("grant approval task failed: {error}"))?;
    with_kernel_blocking(kernel.clone(), move |kernel| {
        kernel
            .commit_grant(approval)
            .map_err(|error| error.to_string())
    })
    .await
}

pub(crate) async fn grant_artifact_access(
    kernel: &Arc<Mutex<Kernel>>,
    holder: AppId,
    target: artifacts_app::ArtifactAccessTarget,
) -> Result<(), String> {
    let target_for_prepare = target.clone();
    let holder_for_prepare = holder.clone();
    let prepared = with_kernel_blocking(kernel.clone(), move |kernel| {
        artifacts_app::validate_access_target(kernel, &target_for_prepare)?;
        artifacts_app::artifact_access_grant_requests(&holder_for_prepare, &target_for_prepare)
            .into_iter()
            .filter(|request| {
                let GrantScope::ExactCapability {
                    provider,
                    capability,
                } = &request.scope
                else {
                    return true;
                };
                let capability = app_host_kernel::primitives::capability::CapabilityRef {
                    provider: provider.clone(),
                    capability: capability.clone(),
                };
                !kernel
                    .grants_for(&holder_for_prepare)
                    .into_iter()
                    .any(|grant| {
                        grant.scope.covers(&capability)
                            && grant.data_scope.covers(&request.data_scope)
                    })
            })
            .map(|request| {
                kernel
                    .prepare_grant(&holder_for_prepare, request)
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()
    })
    .await?;
    if prepared.is_empty() {
        return Ok(());
    }
    let approvals = tauri::async_runtime::spawn_blocking(move || {
        PreparedGrant::await_grouped_approvals(prepared).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("grant approval task failed: {error}"))??;
    with_kernel_blocking(kernel.clone(), move |kernel| {
        // Approval may outlive the selected resource. Recheck before any grant
        // commits so a future artifact-removal path cannot leave stale access.
        artifacts_app::validate_access_target(kernel, &target)?;
        for approval in approvals {
            kernel
                .commit_grant(approval)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await
}

pub(crate) async fn request_app_grants(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    app_id: AppId,
) -> Result<(), String> {
    let lookup_app_id = app_id.clone();
    let requests = with_kernel_blocking(kernel.clone(), move |kernel| {
        let manifest = kernel
            .installed_app(&lookup_app_id)
            .map_err(|error| error.to_string())?
            .manifest
            .clone();
        Ok(manifest.grant_requests)
    })
    .await?;
    for request in requests {
        issue_grant_phased(kernel, identities, app_id.clone(), request).await?;
    }
    Ok(())
}

pub(crate) async fn request_manifest_grant(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    app_id: AppId,
    request: GrantRequest,
) -> Result<(), String> {
    let lookup_app_id = app_id.clone();
    let expected_request = request.clone();
    with_kernel_blocking(kernel.clone(), move |kernel| {
        let manifest = &kernel
            .installed_app(&lookup_app_id)
            .map_err(|error| error.to_string())?
            .manifest;
        if !manifest.grant_requests.contains(&expected_request) {
            return Err("permission is not declared by this app's manifest".into());
        }
        Ok(())
    })
    .await?;
    issue_grant_phased(kernel, identities, app_id, request).await
}

pub(crate) async fn issue_editor_grant(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    file_resources: &Mutex<FileResourceRegistryService>,
    request: GrantEditorRequest,
) -> Result<(), String> {
    file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .validate_grant_data_scope(&request.scope, &request.data_scope)?;
    let grant_request = request.grant_request()?;
    let duplicate_request = grant_request.clone();
    let holder = request.holder.clone();
    with_kernel_blocking(kernel.clone(), move |kernel| {
        artifacts_app::validate_grant_data_scope(
            kernel,
            &duplicate_request.scope,
            &duplicate_request.data_scope,
        )?;
        let duplicate = duplicate_request.duration == GrantDuration::NonExpiring
            && kernel.grant_statuses_for(&holder).into_iter().any(|view| {
                view.status == GrantStatus::Active
                    && view.grant.scope == duplicate_request.scope
                    && view.grant.data_scope == duplicate_request.data_scope
                    && view.grant.condition == duplicate_request.condition
                    && view.grant.expires_at.is_none()
            });
        if duplicate {
            return Err("an equivalent active permission already exists".into());
        }
        Ok(())
    })
    .await?;
    issue_grant_phased(kernel, identities, request.holder, grant_request).await
}

pub(crate) async fn replace_grant(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    file_resources: &Mutex<FileResourceRegistryService>,
    grant_id: GrantId,
    request: GrantEditorRequest,
) -> Result<(), String> {
    file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .validate_grant_data_scope(&request.scope, &request.data_scope)?;
    let grant_request = request.grant_request()?;
    let validated_request = grant_request.clone();
    let holder = request.holder.clone();
    with_kernel_blocking(kernel.clone(), move |kernel| {
        artifacts_app::validate_grant_data_scope(
            kernel,
            &validated_request.scope,
            &validated_request.data_scope,
        )?;
        let exists = kernel
            .grant_statuses_for(&holder)
            .into_iter()
            .any(|view| view.grant.grant_id == grant_id);
        if !exists {
            return Err("grant does not belong to the selected holder".into());
        }
        // Keep both immutable facts: a denied replacement leaves the revocation visible.
        kernel
            .revoke_grant(&grant_id)
            .map_err(|error| error.to_string())?;
        Ok(())
    })
    .await?;
    issue_grant_phased(kernel, identities, request.holder, grant_request).await
}

pub(crate) async fn submit_permission_proposal(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    artifact_id: ArtifactId,
) -> Result<PermissionProposalSubmission, String> {
    let proposal = with_kernel_blocking(kernel.clone(), move |kernel| {
        let artifact = kernel
            .artifact(&artifact_id)
            .map_err(|error| error.to_string())?;
        let proposal = permissions_app::proposal_from_artifact(artifact)?;
        let run = kernel
            .run_view(&artifact.provenance.run_id)
            .map_err(|error| error.to_string())?;
        if run.initiating_app() != &proposal.holder {
            return Err("permission proposal holder does not match its initiating app".into());
        }
        kernel
            .installed_app(&proposal.holder)
            .map_err(|error| error.to_string())?;
        let GrantScope::ExactCapability {
            provider,
            capability,
        } = &proposal.scope
        else {
            return Err("permission proposal must name one exact capability".into());
        };
        kernel
            .capability_declaration(&app_host_kernel::primitives::capability::CapabilityRef {
                provider: provider.clone(),
                capability: capability.clone(),
            })
            .map_err(|error| error.to_string())?;
        Ok(proposal)
    })
    .await?;
    let capability = match &proposal.scope {
        GrantScope::ExactCapability {
            provider,
            capability,
        } => app_host_kernel::primitives::capability::CapabilityRef {
            provider: provider.clone(),
            capability: capability.clone(),
        },
        GrantScope::AllProviderCapabilities { .. } => {
            return Err("permission proposal must name one exact capability".into())
        }
    };
    let holder = proposal.holder.clone();
    let existing = with_kernel_blocking(kernel.clone(), {
        let holder = holder.clone();
        let capability = capability.clone();
        move |kernel| Ok(kernel.check_grant(&holder, &capability))
    })
    .await?;
    if let GrantCheck::Allowed(grant) | GrantCheck::ApprovalRequired(grant) = existing {
        return Ok(PermissionProposalSubmission::AlreadyActive {
            grant_id: grant.grant_id,
            effective_condition: grant.condition,
        });
    }

    match issue_grant_phased_result(kernel, identities, holder.clone(), proposal.grant_request())
        .await?
    {
        IssueResult::Refused => Ok(PermissionProposalSubmission::Refused),
        IssueResult::Issued(grant) => {
            let effective_condition = with_kernel_blocking(kernel.clone(), move |kernel| {
                match kernel.check_grant(&holder, &capability) {
                    GrantCheck::Allowed(effective) | GrantCheck::ApprovalRequired(effective) => {
                        Ok(effective.condition)
                    }
                    GrantCheck::Denied(reason) => Err(format!(
                        "new permission is not effective after issuance: {reason:?}"
                    )),
                }
            })
            .await?;
            Ok(PermissionProposalSubmission::Issued {
                grant_id: grant.grant_id,
                effective_condition,
            })
        }
    }
}

#[cfg(test)]
mod tests;
