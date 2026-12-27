//! Owner-initiated grant changes. Each request is prepared under the kernel
//! lock, confirmed in trusted chrome without it, then committed.
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::{AppId, ArtifactId, GrantId};
use app_host_kernel::kernel::{Kernel, PreparedGrant};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{
    DataScope, GrantCondition, GrantDuration, GrantScope, GrantStatus, GrantStatusView,
};
use app_host_kernel::services::broker::{GrantCheck, IssueResult};
use serde::Serialize;

use crate::file_resources::FileResourceRegistryService;
use crate::kernel_access::with_kernel_blocking;
use crate::startup_grants::{self, PermissionMemory};
use crate::{artifacts_app, identities, permissions_app};

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantEditorRequest {
    pub(crate) holder: AppId,
    pub(crate) scope: GrantScope,
    pub(crate) data_scope: DataScope,
    pub(crate) condition: GrantCondition,
    pub(crate) duration: GrantDuration,
    pub(crate) reason: String,
    pub(crate) allow_all_provider_scope: bool,
    #[serde(default)]
    pub(crate) acknowledge_less_interactive_mcp: bool,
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
    identities::validate_grant(identities, &holder, &request)?;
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

/// Ask for several of one holder's permissions in a single checklist.
pub(crate) async fn issue_grant_group(
    kernel: Arc<Mutex<Kernel>>,
    holder: AppId,
    requests: Vec<GrantRequest>,
) -> Result<(), String> {
    let prepared = with_kernel_blocking(kernel.clone(), move |kernel| {
        requests
            .into_iter()
            .map(|request| {
                kernel
                    .prepare_grant(&holder, request)
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()
    })
    .await?;
    approve_grant_group(kernel, prepared).await
}

/// Ask for prepared permissions of one holder in a single checklist and issue
/// the ones the owner allowed.
pub(crate) async fn approve_grant_group(
    kernel: Arc<Mutex<Kernel>>,
    prepared: Vec<PreparedGrant>,
) -> Result<(), String> {
    let approvals = tauri::async_runtime::spawn_blocking(move || {
        PreparedGrant::await_grouped_approvals(prepared).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("grant approval task failed: {error}"))??;
    with_kernel_blocking(kernel, move |kernel| {
        for approval in approvals {
            kernel
                .commit_grant(approval)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await
}

/// Ask once, in one checklist, for the permissions an app's manifest requests
/// and no active grant covers yet.
pub(crate) async fn request_app_grants(
    kernel: &Arc<Mutex<Kernel>>,
    identities: &Mutex<identities::Store>,
    app_id: AppId,
) -> Result<(), String> {
    let holder = app_id.clone();
    let requests = with_kernel_blocking(kernel.clone(), move |kernel| {
        let manifest = &kernel
            .installed_app(&holder)
            .map_err(|error| error.to_string())?
            .manifest;
        Ok(uncovered_grant_requests(
            &holder,
            &manifest.grant_requests,
            &kernel.grant_statuses_for(&holder),
        ))
    })
    .await?;
    for request in &requests {
        identities::validate_grant(identities, &app_id, request)?;
    }
    // One request that cannot be asked for (its provider is gone) must not
    // hide the others.
    let (prepared, failed) = with_kernel_blocking(kernel.clone(), move |kernel| {
        let mut prepared = Vec::new();
        let mut failed = None;
        for request in requests {
            match kernel.prepare_grant(&app_id, request) {
                Ok(grant) => prepared.push(grant),
                Err(error) => failed = Some(error.to_string()),
            }
        }
        Ok((prepared, failed))
    })
    .await?;
    if !prepared.is_empty() {
        approve_grant_group(kernel.clone(), prepared).await?;
    }
    failed.map_or(Ok(()), Err)
}

/// The manifest requests worth asking `holder` for. A named identity's
/// permission to release its own summaries is not one: it runs without it.
fn uncovered_grant_requests(
    holder: &AppId,
    requests: &[GrantRequest],
    grants: &[GrantStatusView],
) -> Vec<GrantRequest> {
    requests
        .iter()
        .filter(|request| {
            !startup_grants::names_no_model(&request.scope, &request.data_scope)
                && !(identities::valid_id(holder.as_str()) && request.scope.provider() == holder)
                && !grants.iter().any(|view| {
                    view.status == GrantStatus::Active
                        && grant_scope_covers(&view.grant.scope, &request.scope)
                        && view.grant.data_scope.covers(&request.data_scope)
                })
        })
        .cloned()
        .collect()
}

fn grant_scope_covers(granted: &GrantScope, requested: &GrantScope) -> bool {
    match requested {
        GrantScope::ExactCapability {
            provider,
            capability,
        } => granted.covers(&app_host_kernel::primitives::capability::CapabilityRef {
            provider: provider.clone(),
            capability: capability.clone(),
        }),
        GrantScope::AllProviderCapabilities { .. } => granted == requested,
    }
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
    memory: Arc<PermissionMemory>,
    grant_id: GrantId,
    request: GrantEditorRequest,
) -> Result<(), String> {
    file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .validate_grant_data_scope(&request.scope, &request.data_scope)?;
    let grant_request = request.grant_request()?;
    // A request that can never be granted must not cost the existing grant.
    identities::validate_grant(identities, &request.holder, &grant_request)?;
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
        memory.revoke(kernel, &grant_id)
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
