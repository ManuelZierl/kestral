//! Changes to stored Chat threads and the read models Chat's settings show.
//! Sending a message is `chat_runtime`.
use std::sync::Arc;

use app_host_kernel::ids::{ArtifactId, ResourceId};
use app_host_kernel::services::router::AppDataChangeKind;
use sha2::{Digest, Sha256};

use crate::chat_app::{self, ChatPromptPreview};
use crate::chat_runtime::ChatHost;
use crate::chat_store::{self, ChatThread};
use crate::kernel_access::with_kernel_blocking;
use crate::{chat_model_profiles, egress, identities};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AttachChatArtifactResult {
    thread: ChatThread,
    contribution: chat_store::ChatContribution,
}

pub(crate) async fn publish_chat_thread_change(
    host: &Arc<ChatHost>,
    resource_id: String,
    revision: u64,
    change_kind: AppDataChangeKind,
) {
    let result = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .publish_app_data_change(
                &chat_app::chat_app_id(),
                &resource_id,
                revision,
                change_kind,
            )
            .map_err(|error| error.to_string())
    })
    .await;
    if let Err(error) = result {
        eprintln!("failed to publish chat data change: {error}");
    }
}

pub(crate) async fn attach_artifact(
    host: &Arc<ChatHost>,
    thread_id: String,
    artifact_id: ArtifactId,
    title: String,
) -> Result<AttachChatArtifactResult, String> {
    let (artifact, source_app) = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        let artifact = kernel
            .artifacts()
            .find(|artifact| artifact.artifact_id == artifact_id)
            .cloned()
            .ok_or_else(|| format!("unknown artifact: {artifact_id}"))?;
        if artifact.purge.is_some() {
            return Err("The artifact content has been purged".into());
        }
        let source_app = kernel
            .installed_app(&artifact.provenance.produced_by)
            .map(|app| (app.manifest.version.clone(), app.content_hash.clone()))
            .map_err(|error| error.to_string())?;
        Ok((artifact, source_app))
    })
    .await?;
    if artifact.data_class == app_host_kernel::primitives::artifact::ArtifactDataClass::LocalOnly {
        egress::check_attachment(host, &thread_id).await?;
    }
    let content_digest = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&artifact.content)
                .map_err(|error| error.to_string())?
                .as_slice()
        )
    );
    let contribution = chat_store::ChatContribution {
        source_app_id: artifact.provenance.produced_by.to_string(),
        source_app_version: source_app.0,
        source_contract: 1,
        item_id: artifact.artifact_id.to_string(),
        revision: 1,
        digest: content_digest,
        completeness: chat_store::ChatContributionCompleteness::Complete,
        lifecycle: chat_store::ChatContributionLifecycle::Accepted,
        kind: chat_store::ChatContributionKind::ArtifactRef,
        title,
        body: serde_json::json!({"artifact_id": artifact.artifact_id, "provenance": artifact.provenance, "source_app_digest": source_app.1}),
        created_at: chrono::Utc::now().to_rfc3339(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.upsert_contribution(&thread_id, contribution.clone())?
    };
    publish_chat_thread_change(
        host,
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(AttachChatArtifactResult {
        thread,
        contribution,
    })
}

type ThreadModelSelection = (
    Option<crate::config::LlmProfileRuntime>,
    String,
    Option<chat_model_profiles::ChatModelProfilePrompt>,
);

/// The model an unbound thread uses next: its model profile while that is
/// still current, otherwise the default provider.
pub(crate) async fn thread_model_selection(
    host: &Arc<ChatHost>,
    model_profile_receipt: Option<chat_model_profiles::ChatModelProfileReceipt>,
) -> Result<ThreadModelSelection, String> {
    let source_app_version = if let Some(receipt) = &model_profile_receipt {
        let source_app_id = receipt.source_app_id.clone();
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            Ok(
                chat_model_profiles::model_profile_source(kernel, &source_app_id)
                    .ok()
                    .map(|app| app.manifest.version.clone()),
            )
        })
        .await?
    } else {
        None
    };
    let config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    let selected = match (&model_profile_receipt, source_app_version.as_deref()) {
        (Some(receipt), Some(version))
            if chat_model_profiles::profile_is_current(
                &config.get_app_config(&receipt.source_app_id),
                &receipt.source_app_id,
                version,
                receipt,
            )? =>
        {
            config
                .selectable_chat_llm_profile(&receipt.connector_id)
                .ok()
                .map(|profile| (Some(profile), receipt.model.clone(), receipt.prompt.clone()))
        }
        _ => None,
    };
    if let Some(selected) = selected {
        return Ok(selected);
    }
    let profile = config.current_llm_profile()?;
    let model = profile
        .as_ref()
        .map(|profile| profile.default_model.clone())
        .unwrap_or_default();
    Ok((profile, model, None))
}

pub(crate) async fn prompt_preview(
    host: &Arc<ChatHost>,
    candidate_config: Option<app_host_kernel::JsonObject>,
    thread_id: Option<String>,
) -> Result<ChatPromptPreview, String> {
    let (model_profile_receipt, identity_id, assistant_profile) = match thread_id {
        Some(thread_id) => {
            let thread = host
                .chat_store
                .lock()
                .map_err(|_| "chat store lock poisoned".to_string())?
                .get_thread(&thread_id)?;
            (
                thread.model_profile_receipt,
                thread.identity_id,
                thread.assistant_profile_ref,
            )
        }
        None => (None, None, None),
    };
    // A bound thread sends its identity's pinned model and instructions.
    let identity = identity_id
        .map(|id| identities::get(&host.identities, &id))
        .transpose()?;
    let (llm_profile, model_id, selected_prompt) = if let Some(identity) = &identity {
        let profile = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .llm_profile(&identity.spec.profile_id)?;
        let model = profile.default_model.clone();
        (Some(profile), model, None)
    } else {
        thread_model_selection(host, model_profile_receipt).await?
    };
    let config = if let Some(candidate_config) = candidate_config {
        let manifest = with_kernel_blocking(host.kernel.clone(), |kernel| {
            kernel
                .installed_app(&chat_app::chat_app_id())
                .map(|installed| installed.manifest.clone())
                .map_err(|error| error.to_string())
        })
        .await?;
        let parsed = serde_json::from_value::<serde_json::Value>(serde_json::Value::Object(
            candidate_config,
        ))
        .map_err(|error| format!("invalid candidate chat config: {error}"))?;
        let object = parsed
            .as_object()
            .cloned()
            .ok_or_else(|| "candidate config must be object".to_string())?;
        let validated = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .validate_candidate_app_config("chat", &manifest, object)?;
        validated
    } else {
        host.config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .get_app_config("chat")
    };
    let runtime = chat_app::ChatPromptRuntimeInput {
        host_version: crate::package::HOST_VERSION.into(),
        mode: String::new(),
        model_id,
        connector_kind: llm_profile
            .as_ref()
            .map(|profile| profile.kind.as_str().to_string())
            .unwrap_or_default(),
        connector_id: llm_profile
            .as_ref()
            .map(|profile| profile.connector_id.clone())
            .unwrap_or_default(),
        profile_id: llm_profile
            .as_ref()
            .map(|profile| {
                profile
                    .connector_id
                    .split_once('/')
                    .map(|(_, profile)| profile)
                    .unwrap_or(&profile.connector_id)
                    .to_string()
            })
            .unwrap_or_default(),
    };
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        // A profile that is gone falls back to the standard one, without skills.
        let profile_skills = assistant_profile
            .and_then(|profile| chat_app::resolve_profile_selection(kernel, &profile).ok())
            .map(|(_, skills)| skills)
            .unwrap_or_default();
        chat_app::current_prompt_preview_for(
            kernel,
            &config,
            &runtime,
            selected_prompt.as_ref(),
            identity.as_ref(),
            profile_skills,
        )
    })
    .await
}

pub(crate) async fn list_model_profiles(
    host: &Arc<ChatHost>,
) -> Result<Vec<chat_model_profiles::ChatModelProfileView>, String> {
    let (sources, granted_tools) = with_kernel_blocking(host.kernel.clone(), |kernel| {
        let sources = chat_model_profiles::model_profile_sources(kernel)
            .into_iter()
            .map(|app| chat_model_profiles::ModelProfileSource {
                app_id: app.manifest.app_id.to_string(),
                display_name: app.manifest.display_name.clone(),
                version: app.manifest.version.clone(),
            })
            .collect::<Vec<_>>();
        let granted_tools = kernel
            .available_capabilities_for(&chat_app::chat_app_id())
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|view| {
                view.capability.as_str() != "llm.generate"
                    && view.capability.as_str() != chat_app::CHAT_AGENT_ENGINE_CONTRACT
                    && !crate::agent_account::is_reserved(view.capability.as_str())
            })
            .map(|view| format!("{}/{}", view.provider_app_id, view.capability))
            .collect::<std::collections::BTreeSet<_>>();
        Ok((sources, granted_tools))
    })
    .await?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let (source_configs, configured_connectors, selectable_connectors, current_chat_config) = {
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let source_configs = sources
            .iter()
            .map(|source| (source.app_id.clone(), config.get_app_config(&source.app_id)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let configured_connectors = config
            .get_host_config()
            .connectors
            .into_keys()
            .collect::<std::collections::BTreeSet<_>>();
        let selectable_connectors = configured_connectors
            .iter()
            .filter(|connector_id| config.selectable_chat_llm_profile(connector_id).is_ok())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        (
            source_configs,
            configured_connectors,
            selectable_connectors,
            config.get_app_config("chat"),
        )
    };
    let runtime = chat_app::ChatPromptRuntimeInput {
        host_version: crate::package::HOST_VERSION.into(),
        mode: String::new(),
        model_id: String::new(),
        connector_kind: String::new(),
        connector_id: String::new(),
        profile_id: String::new(),
    };
    let current_prompt_layers = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        chat_app::current_prompt_preview(kernel, &current_chat_config, &runtime).map(|preview| {
            preview
                .layers
                .into_iter()
                .filter(|layer| layer.included)
                .map(|layer| layer.id)
                .collect::<std::collections::BTreeSet<_>>()
        })
    })
    .await?;
    let mut views = Vec::new();
    for source in sources {
        let source_config = source_configs
            .get(&source.app_id)
            .expect("source config was collected for every model profile app");
        views.extend(chat_model_profiles::profile_views(
            source_config,
            &source,
            &granted_tools,
            &configured_connectors,
            &selectable_connectors,
            &current_prompt_layers,
        )?);
    }
    Ok(views)
}

pub(crate) async fn set_agent_engine(
    host: &Arc<ChatHost>,
    thread_id: String,
    app_id: Option<String>,
) -> Result<chat_store::ChatThread, String> {
    let receipt = if let Some(app_id) = app_id.as_deref() {
        let selected_app_id = app_id.to_string();
        Some(
            with_kernel_blocking(host.kernel.clone(), move |kernel| {
                chat_app::resolve_chat_agent_engine_selection(kernel, &selected_app_id)
            })
            .await?,
        )
    } else {
        None
    };
    let updated = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        if let Some(app_id) = app_id {
            store.set_chat_agent_engine(&thread_id, Some(app_id), receipt, None)?
        } else {
            store.set_chat_agent_engine(&thread_id, None, None, None)?
        }
    };
    let resource_id = updated.resource_id.clone();
    publish_chat_thread_change(
        host,
        resource_id,
        updated.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(updated)
}

pub(crate) async fn set_model_profile(
    host: &Arc<ChatHost>,
    thread_id: String,
    profile_ref: Option<String>,
) -> Result<chat_store::ChatThread, String> {
    let receipt = if let Some(profile_ref) = profile_ref.as_deref() {
        let (source_app_id, profile_id) = profile_ref
            .split_once('/')
            .ok_or_else(|| format!("invalid model profile reference: {profile_ref}"))?;
        let source_app_id_for_lookup = source_app_id.to_string();
        let source_app_version = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            chat_model_profiles::model_profile_source(kernel, &source_app_id_for_lookup)
                .map(|app| app.manifest.version.clone())
        })
        .await?;
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let app_config = config.get_app_config(source_app_id);
        let receipt = chat_model_profiles::resolve_profile(
            &app_config,
            profile_id,
            source_app_id,
            &source_app_version,
        )?;
        config.selectable_chat_llm_profile(&receipt.connector_id)?;
        Some(receipt)
    } else {
        None
    };
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.set_model_profile(&thread_id, profile_ref, receipt)?
    };
    let resource_id = thread.resource_id.clone();
    publish_chat_thread_change(
        host,
        resource_id,
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(thread)
}

pub(crate) async fn set_assistant_profile(
    host: &Arc<ChatHost>,
    thread_id: String,
    app_id: String,
    profile_name: String,
) -> Result<chat_store::ChatThread, String> {
    let receipt_app_id = app_id.clone();
    let receipt_profile_name = profile_name.clone();
    let receipt = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        let (app, profile) =
            chat_app::resolve_live_profile(kernel, &receipt_app_id, &receipt_profile_name)?;
        let reviewed_skill_digests = profile
            .instruction_skill_refs
            .iter()
            .map(|skill| {
                let instructions = app
                    .manifest
                    .skills
                    .iter()
                    .find(|decl| decl.name == *skill)
                    .ok_or_else(|| {
                        format!("unknown assistant profile skill: {receipt_app_id}/{skill}")
                    })?
                    .instructions
                    .clone();
                Ok(chat_app::hash_skill(&instructions))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let digest = chat_app::profile_digest_for(&app.manifest, profile, &reviewed_skill_digests)?;
        Ok(chat_store::ChatProfileReceipt {
            app_id: receipt_app_id.clone(),
            profile_name: profile.profile_name.clone(),
            version: app.manifest.version.clone(),
            digest,
            reviewed_skill_digests,
            capability_refs: profile
                .suggested_capability_refs
                .iter()
                .map(|capability| format!("{}/{}", capability.provider, capability.capability))
                .collect(),
            engine_contract: profile.suggested_agent_engine_contract.clone(),
            status: "available".into(),
        })
    })
    .await?;
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.set_assistant_profile(
            &thread_id,
            Some(format!("{app_id}/{profile_name}")),
            Some(receipt),
        )?
    };
    let resource_id = thread.resource_id.clone();
    publish_chat_thread_change(
        host,
        resource_id,
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(thread)
}

pub(crate) async fn remove_contribution(
    host: &Arc<ChatHost>,
    thread_id: String,
    source_app_id: String,
    kind: chat_store::ChatContributionKind,
    item_id: String,
) -> Result<chat_store::ChatThread, String> {
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.remove_contribution(
            &thread_id,
            &chat_store::ContributionIdentity {
                source_app_id,
                kind,
                item_id,
            },
        )?
    };
    publish_chat_thread_change(
        host,
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(thread)
}

pub(crate) async fn create_thread(
    host: &Arc<ChatHost>,
    agent_engine: Option<String>,
) -> Result<ChatThread, String> {
    let selected_engine = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        Ok(chat_app::new_chat_engine(kernel, agent_engine.as_deref()))
    })
    .await?;
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        match selected_engine {
            Some((engine_ref, receipt)) => {
                store.create_thread_with_agent_engine(Some(engine_ref), Some(receipt))?
            }
            None => store.create_thread()?,
        }
    };
    publish_chat_thread_change(
        host,
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Created,
    )
    .await;
    Ok(thread)
}

pub(crate) async fn delete_thread(host: &Arc<ChatHost>, thread_id: String) -> Result<(), String> {
    let _reservation = host.chat_operations.reserve_delete(&thread_id)?;
    let holder = crate::chat_documents::holder_id(host, &thread_id)?;
    let (resource_id, revision, attachments) = {
        let store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        let thread = store.get_thread(&thread_id)?;
        let attachments = thread.attachments().cloned().collect();
        (thread.resource_id, thread.revision, attachments)
    };
    let resource_id_for_kernel = resource_id.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .revoke_grants_for_resource(&ResourceId::new(resource_id_for_kernel.clone()))
            .map_err(|error| error.to_string())
    })
    .await?;
    {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.delete_thread(&thread_id)?;
    }
    host.usage.unlink_thread(&thread_id);
    crate::chat_attachments::collect_unused(host).await;
    publish_chat_thread_change(host, resource_id, revision, AppDataChangeKind::Deleted).await;
    crate::chat_documents::forget_unused(host, &holder, attachments).await;
    Ok(())
}
