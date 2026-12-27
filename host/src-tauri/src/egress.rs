use crate::chat_store::{ChatContributionKind, ChatContributionLifecycle, ChatThread};
use crate::config::{HostConfigService, LlmEgressZone, LlmProfileRuntime};
use crate::{chat_runtime::ChatHost, llm_provider};
use app_host_kernel::ids::{AppId, ArtifactId, CapabilityName};
use app_host_kernel::primitives::artifact::ArtifactDataClass;
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::DataScope;
use app_host_kernel::Kernel;
use std::sync::Arc;

pub fn refresh(kernel: &mut Kernel, config: &HostConfigService) {
    let mut local = vec![llm_provider::llm_zone_resource_id(LlmEgressZone::Local)];
    for connector in config.list_connector_configs() {
        if config
            .llm_profile(&connector.id)
            .is_ok_and(|p| p.egress_zone == LlmEgressZone::Local)
        {
            local.push(llm_provider::llm_profile_resource_id(&connector.id));
        }
    }
    kernel.set_egress_provider(llm_provider::llm_provider_app_id(), local);
}

fn thread(host: &ChatHost, id: &str) -> Result<ChatThread, String> {
    host.chat_store
        .lock()
        .map_err(|_| "chat store lock poisoned")?
        .get_thread(id)
}

fn external(kernel: &Kernel, thread: &ChatThread) -> bool {
    kernel.has_external_access(&AppId::new(thread.identity_id.as_deref().unwrap_or("chat")))
}

const BLOCKED: &str =
    "Local-only artifact: use a local-only identity or attach an approved summary.";

/// What Chat sends to a provider profile. Each needs its own permission.
#[derive(Clone, Copy)]
pub enum ChatContent {
    Messages,
    Images,
}

impl ChatContent {
    fn capability(self) -> CapabilityRef {
        CapabilityRef {
            provider: llm_provider::llm_provider_app_id(),
            capability: CapabilityName::new(match self {
                Self::Messages => llm_provider::GENERATE,
                Self::Images => llm_provider::GENERATE_WITH_IMAGES,
            }),
        }
    }
}

/// Whether Chat may already send this to the profile.
pub async fn chat_may_send(
    host: &Arc<ChatHost>,
    profile: &LlmProfileRuntime,
    content: ChatContent,
) -> Result<bool, String> {
    let capability = content.capability();
    let scopes = [
        llm_provider::llm_profile_resource_id(&profile.connector_id),
        llm_provider::llm_zone_resource_id(profile.egress_zone),
    ]
    .map(|id| DataScope::Resources {
        resource_ids: vec![id],
    });
    crate::kernel_access::with_kernel_blocking(host.kernel.clone(), move |kernel| {
        Ok(kernel
            .grants_for(&crate::chat_app::chat_app_id())
            .iter()
            .any(|grant| {
                grant.scope.covers(&capability)
                    && scopes.iter().any(|scope| grant.data_scope.covers(scope))
            }))
    })
    .await
}

/// Old unscoped grants are not upgraded. Only an interactive send in an
/// unbound thread can request a new, exact provider permission for Chat.
/// `profile` must be the profile the send will actually use, after any stale
/// thread receipt has fallen back to the default.
pub async fn request_chat_profile(
    host: &Arc<ChatHost>,
    thread_id: &str,
    profile: &LlmProfileRuntime,
    content: ChatContent,
) -> Result<(), String> {
    use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
    use app_host_kernel::services::broker::IssueResult;
    if chat_may_send(host, profile, content).await? {
        return Ok(());
    }
    let holder = crate::chat_app::chat_app_id();
    let capability = content.capability();
    let scope = DataScope::Resources {
        resource_ids: vec![llm_provider::llm_profile_resource_id(&profile.connector_id)],
    };
    check_thread(host, thread_id, profile.egress_zone == LlmEgressZone::Cloud).await?;
    let request = app_host_kernel::manifest::GrantRequest {
        scope: GrantScope::ExactCapability {
            provider: capability.provider,
            capability: capability.capability,
        },
        data_scope: scope,
        condition: GrantCondition::Silent,
        duration: GrantDuration::NonExpiring,
        reason: format!(
            "Send {} to {} ({})",
            match content {
                ChatContent::Messages => "Chat messages",
                ChatContent::Images => "images you attach in Chat",
            },
            profile.connector_id,
            profile.egress_zone.as_str()
        ),
    };
    match crate::grants::issue_grant_phased_result(&host.kernel, &host.identities, holder, request)
        .await?
    {
        IssueResult::Issued(_) => Ok(()),
        IssueResult::Refused => Err(match content {
            ChatContent::Messages => "Chat profile permission declined.",
            ChatContent::Images => "Permission to send images to this model provider declined.",
        }
        .into()),
    }
}

pub async fn check_attachment(host: &Arc<ChatHost>, id: &str) -> Result<(), String> {
    let thread = thread(host, id)?;
    let identity_profile = match &thread.identity_id {
        Some(identity) => Some(
            crate::identities::get(&host.identities, identity)?
                .spec
                .profile_id,
        ),
        None => None,
    };
    let cloud = {
        let config = host.config.lock().map_err(|_| "config lock poisoned")?;
        let profile = if let Some(id) = identity_profile {
            Some(config.llm_profile(&id)?)
        } else {
            // A pinned receipt whose profile is gone falls back to the
            // default at send time; classify against that same profile.
            match thread
                .model_profile_receipt
                .as_ref()
                .and_then(|receipt| config.llm_profile(&receipt.connector_id).ok())
            {
                Some(profile) => Some(profile),
                None => config.current_llm_profile()?,
            }
        };
        profile.is_some_and(|p| p.egress_zone == LlmEgressZone::Cloud)
    };
    if cloud {
        return Err(BLOCKED.into());
    }
    crate::kernel_access::with_kernel_blocking(host.kernel.clone(), move |kernel| {
        if external(kernel, &thread) {
            return Err(BLOCKED.into());
        }
        Ok(())
    })
    .await
}

pub async fn check_thread(
    host: &Arc<ChatHost>,
    thread_id: &str,
    cloud: bool,
) -> Result<(), String> {
    let thread = thread(host, thread_id)?;
    crate::kernel_access::with_kernel_blocking(host.kernel.clone(), move |kernel| {
        check_thread_with(kernel, thread, cloud)
    })
    .await
}

fn check_thread_with(kernel: &Kernel, thread: ChatThread, cloud: bool) -> Result<(), String> {
    if !cloud && !external(kernel, &thread) {
        return Ok(());
    }
    for item in thread.contributions {
        if item.kind != ChatContributionKind::ArtifactRef
            || item.lifecycle != ChatContributionLifecycle::Accepted
        {
            continue;
        }
        let id = item
            .body
            .get("artifact_id")
            .and_then(|id| id.as_str())
            .ok_or("Missing artifact ID")?;
        let artifact = kernel
            .artifact(&ArtifactId::new(id))
            .map_err(|e| e.to_string())?;
        if artifact.data_class == ArtifactDataClass::LocalOnly {
            return Err(BLOCKED.into());
        }
    }
    Ok(())
}
