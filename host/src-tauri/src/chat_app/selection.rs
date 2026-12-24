//! Resolve assistant profiles and agent engines against live registrations and grants.
use super::{
    chat_app_id, profile_skill_selections, selected_profile_view, AppId, BTreeSet, CapabilityName,
    CapabilityRef, ChatSkillSelection, Kernel, AGENT_RUN, CHAT_AGENT_ENGINE_CONTRACT,
};

pub fn list_available_profiles(kernel: &Kernel) -> Vec<crate::chat_store::ChatProfileView> {
    kernel
        .installed_apps()
        .flat_map(|app| {
            app.manifest.assistant_profiles.iter().map(|profile| {
                selected_profile_view(app, profile, "available", None)
                    .expect("installed assistant profile must be readable")
            })
        })
        .collect()
}

pub(super) fn compatible_granted_agent_engines(
    kernel: &Kernel,
    available: &[app_host_kernel::kernel::CapabilityUseView],
) -> Vec<CapabilityRef> {
    available
        .iter()
        .filter(|view| view.capability == CapabilityName::new(AGENT_RUN))
        .filter_map(|view| {
            let app = kernel.installed_app(&view.provider_app_id).ok()?;
            let capability = app
                .manifest
                .capabilities
                .iter()
                .find(|capability| capability.name == view.capability)?;
            crate::agent_worker::chat_agent_engine_contract_matches(capability).then(|| {
                CapabilityRef {
                    provider: view.provider_app_id.clone(),
                    capability: view.capability.clone(),
                }
            })
        })
        .collect()
}

pub fn list_chat_agent_engines(
    kernel: &Kernel,
) -> Result<Vec<crate::chat_store::ChatAgentEngineView>, String> {
    let granted = kernel
        .available_capabilities_for(&chat_app_id())
        .map_err(|error| format!("capability introspection failed: {error}"))?
        .into_iter()
        .filter(|view| view.capability == CapabilityName::new(AGENT_RUN))
        .map(|view| view.provider_app_id)
        .collect::<BTreeSet<_>>();
    let mut views = kernel
        .installed_apps()
        .filter_map(|app| {
            let capability = app
                .manifest
                .capabilities
                .iter()
                .find(|cap| cap.name.as_str() == CHAT_AGENT_ENGINE_CONTRACT)?;
            let exact = crate::agent_worker::chat_agent_engine_contract_matches(capability);
            let has_grant = granted.contains(&app.manifest.app_id);
            Some(crate::chat_store::ChatAgentEngineView {
                app_id: app.manifest.app_id.to_string(),
                display_name: app.manifest.display_name.clone(),
                version: app.manifest.version.clone(),
                contract: CHAT_AGENT_ENGINE_CONTRACT.into(),
                features: crate::agent_worker::chat_agent_engine_features(app),
                available: exact && has_grant,
                availability_reason: if !exact {
                    Some(
                        "installed app does not exactly match the supported agent.run schemas"
                            .into(),
                    )
                } else if !has_grant {
                    Some("Chat does not have an active agent.run grant for this engine".into())
                } else {
                    None
                },
            })
        })
        .collect::<Vec<_>>();
    views.sort_by(|left, right| left.app_id.cmp(&right.app_id));
    Ok(views)
}

pub fn resolve_chat_agent_engine_selection(
    kernel: &Kernel,
    app_id: &str,
) -> Result<crate::chat_store::ChatAgentEngineReceipt, String> {
    resolve_engine_for(kernel, app_id, &chat_app_id())
}

/// The engine a new chat starts with: only the one the person asked for, and
/// only while Chat may still use it. Anything else starts as Plain LLM, so an
/// installed engine never receives text nobody chose to send it.
pub fn new_chat_engine(
    kernel: &Kernel,
    requested: Option<&str>,
) -> Option<(String, crate::chat_store::ChatAgentEngineReceipt)> {
    let app_id = requested?;
    let receipt = resolve_chat_agent_engine_selection(kernel, app_id).ok()?;
    Some((app_id.to_string(), receipt))
}

pub(crate) fn resolve_engine_for(
    kernel: &Kernel,
    app_id: &str,
    holder: &AppId,
) -> Result<crate::chat_store::ChatAgentEngineReceipt, String> {
    let app_id = app_host_kernel::ids::AppId::new(app_id);
    let app = kernel
        .installed_app(&app_id)
        .map_err(|error| error.to_string())?;
    let capability = app
        .manifest
        .capabilities
        .iter()
        .find(|cap| cap.name.as_str() == CHAT_AGENT_ENGINE_CONTRACT)
        .ok_or_else(|| {
            format!(
                "installed app does not declare {CHAT_AGENT_ENGINE_CONTRACT}: {}",
                app.manifest.app_id
            )
        })?;
    if !crate::agent_worker::chat_agent_engine_contract_matches(capability) {
        return Err(format!(
            "installed app does not exactly match the supported agent.run schemas: {}",
            app.manifest.app_id
        ));
    }
    let granted = kernel
        .available_capabilities_for(holder)
        .map_err(|error| format!("capability introspection failed: {error}"))?
        .iter()
        .any(|view| {
            view.provider_app_id == app.manifest.app_id
                && view.capability == CapabilityName::new(CHAT_AGENT_ENGINE_CONTRACT)
        });
    if !granted {
        return Err(format!(
            "{holder} does not have an active agent.run grant for this engine: {}",
            app.manifest.app_id
        ));
    }
    Ok(crate::chat_store::ChatAgentEngineReceipt {
        app_id: app.manifest.app_id.to_string(),
        version: app.manifest.version.clone(),
        contract: CHAT_AGENT_ENGINE_CONTRACT.into(),
    })
}

pub(crate) fn resolve_live_profile<'a>(
    kernel: &'a Kernel,
    app_id: &str,
    profile_name: &str,
) -> Result<
    (
        &'a app_host_kernel::services::registry::InstalledApp,
        &'a app_host_kernel::manifest::AssistantProfileDeclaration,
    ),
    String,
> {
    let app = kernel
        .installed_app(&app_host_kernel::ids::AppId::new(app_id))
        .map_err(|error| error.to_string())?;
    let profile = app
        .manifest
        .assistant_profiles
        .iter()
        .find(|profile| profile.profile_name == profile_name)
        .ok_or_else(|| format!("unknown assistant profile: {app_id}/{profile_name}"))?;
    Ok((app, profile))
}

pub(crate) fn resolve_profile_selection(
    kernel: &Kernel,
    profile_ref: &str,
) -> Result<
    (
        crate::chat_store::ChatProfileReceipt,
        Vec<ChatSkillSelection>,
    ),
    String,
> {
    let (app_id, profile_name) = profile_ref
        .split_once('/')
        .ok_or_else(|| format!("invalid assistant profile reference: {profile_ref}"))?;
    let (app, profile) = resolve_live_profile(kernel, app_id, profile_name)?;
    let view = selected_profile_view(app, profile, "available", None)?;
    let skills = profile_skill_selections(app, profile)?;
    Ok((view.receipt, skills))
}
