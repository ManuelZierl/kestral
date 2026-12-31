//! Planning one Chat send: which model, engine, assistant profile, tools and
//! context it uses. This runs before the message is stored, so an error here
//! leaves no message behind.
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use app_host_kernel::ids::AppId;

use super::long_chats::{self, Sending, SentHistory};
use super::{authorize_injected_contexts, receipt_for_contributions, ChatHost};
use crate::chat_app;
use crate::chat_app::context_budget::{estimate_tokens, message_tokens};
use crate::chat_attachments;
use crate::chat_model_profiles::{ChatModelProfilePrompt, ChatModelProfileReceipt};
use crate::chat_store::{
    AuthorizedChatInjectedContext, ChatAgentEngineReceipt, ChatAgentEngineState, ChatAttachment,
    ChatContribution,
};
use crate::config::{HostConfigService, LlmProfileRuntime};
use crate::identities::{self, Identity};
use crate::kernel_access::with_kernel_blocking;
use crate::llm_client;

pub(super) struct SendPlan {
    pub(super) contributions: Vec<ChatContribution>,
    pub(super) contribution_receipt: Vec<ChatContribution>,
    pub(super) attachments: Vec<ChatAttachment>,
    pub(super) session: SessionPlan,
}

/// The inputs of one Chat session, ready to start once the message is stored.
pub(super) struct SessionPlan {
    history: Vec<chat_app::HistoryTurn>,
    images: Vec<llm_client::ChatImage>,
    model_contributions: Vec<ChatContribution>,
    assistant_profile_ref: String,
    assistant_profile_digest: String,
    assistant_capability_refs: Vec<String>,
    assistant_profile_skills: Vec<chat_app::ChatSkillSelection>,
    injected_contexts: Vec<AuthorizedChatInjectedContext>,
    prompt_config: chat_app::ChatPromptConfig,
    runtime_input: chat_app::ChatPromptRuntimeInput,
    selected_prompt: Option<ChatModelProfilePrompt>,
    max_iterations: usize,
    agent_timeout_secs: u64,
    model_settings: chat_app::ChatModelSettings,
    execution_engine: chat_app::ChatExecutionEngine,
    consumer_app_id: AppId,
}

/// Read everything one send depends on. A selection that no longer resolves
/// falls back to its default, and the thread records that.
pub(super) async fn plan_send(host: &Arc<ChatHost>, thread_id: &str) -> Result<SendPlan, String> {
    let (pinned_model_profile, selected_agent_engine_receipt, identity_id) = {
        let store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        let thread = store.get_thread(thread_id)?;
        (
            thread.model_profile_receipt,
            thread.chat_agent_engine_receipt,
            thread.identity_id,
        )
    };
    let identity = identity_id
        .as_deref()
        .map(|id| {
            identities::get(&host.identities, id).map_err(|_| {
                "The identity this chat uses was deleted. Start a new chat.".to_string()
            })
        })
        .transpose()?;
    let consumer_app_id = match identity_id {
        Some(id) => identities::identity_app_id(&id),
        None => chat_app::chat_app_id(),
    };
    let model_profile_source_version = if let Some(receipt) = &pinned_model_profile {
        let source_app_id = receipt.source_app_id.clone();
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            Ok(
                crate::chat_model_profiles::model_profile_source(kernel, &source_app_id)
                    .ok()
                    .map(|app| app.manifest.version.clone()),
            )
        })
        .await?
    } else {
        None
    };
    let selected_agent_engine_receipt = if let Some(identity) = &identity {
        let app_id = identity.spec.agent_app_id.clone();
        let holder = consumer_app_id.clone();
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            chat_app::resolve_engine_for(kernel, &app_id, &holder).map_err(|error| {
                format!(
                    "The agent engine of this chat's identity is not available. Enable it in Apps. Details: {error}"
                )
            })
        })
        .await?
        .into()
    } else {
        selected_agent_engine_receipt
    };
    let SendSettings {
        max_iterations,
        agent_timeout_secs,
        model_settings,
        prompt_config,
        runtime_input,
        selected_prompt,
        model_profile_stale,
        chat_llm_profile,
    } = {
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        send_settings(
            &config,
            identity.as_ref(),
            selected_agent_engine_receipt.as_ref(),
            pinned_model_profile.as_ref(),
            model_profile_source_version.as_ref(),
        )?
    };
    crate::egress::check_thread(
        host,
        thread_id,
        model_settings.provider_egress_zone == Some(crate::config::LlmEgressZone::Cloud),
    )
    .await?;
    if let (None, Some(profile)) = (&identity, &chat_llm_profile) {
        crate::egress::request_chat_profile(host, thread_id, profile).await?;
    }

    if model_profile_stale {
        host.chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?
            .set_model_profile(thread_id, None, None)?;
    }

    let (transcript, contributions, attachments, injected_contexts, thread_resource_id) = {
        let store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        let thread = store.get_thread(thread_id)?;
        (
            thread.messages(),
            thread.contributions.clone(),
            thread.draft_attachments.clone(),
            thread.injected_contexts.clone(),
            thread.resource_id.clone(),
        )
    };
    let (profile_ref, pinned_profile_receipt) = {
        let store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        let thread = store.get_thread(thread_id)?;
        (
            thread
                .assistant_profile_ref
                .clone()
                .unwrap_or_else(|| "chat/standard".into()),
            thread.assistant_profile_receipt.clone(),
        )
    };
    let profile_ref_for_resolution = profile_ref.clone();
    let resolved_profile = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        chat_app::resolve_profile_selection(kernel, &profile_ref_for_resolution)
    })
    .await;
    let selected_is_current = matches!(
        (&resolved_profile, &pinned_profile_receipt),
        (Ok((live, _)), Some(pinned)) if live.digest == pinned.digest
    ) || (profile_ref == "chat/standard" && resolved_profile.is_ok());
    let (assistant_profile_ref, profile_receipt, assistant_profile_skills) = if selected_is_current
    {
        let (receipt, skills) = resolved_profile?;
        (profile_ref, receipt, skills)
    } else {
        let (receipt, skills) = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            chat_app::resolve_profile_selection(kernel, "chat/standard")
        })
        .await?;
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.set_assistant_profile(
            thread_id,
            Some("chat/standard".into()),
            Some(receipt.clone()),
        )?;
        ("chat/standard".into(), receipt, skills)
    };
    let assistant_profile_digest = profile_receipt.digest.clone();
    let assistant_capability_refs = profile_receipt.capability_refs.clone();
    let (execution_engine, engine_state) = if let Some(receipt) = selected_agent_engine_receipt {
        let app_id = receipt.app_id;
        let holder = consumer_app_id.clone();
        let resolution = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            chat_app::resolve_engine_for(kernel, &app_id, &holder).map(|_| {
                app_host_kernel::primitives::capability::CapabilityRef {
                    provider: app_host_kernel::ids::AppId::new(app_id),
                    capability: app_host_kernel::ids::CapabilityName::new(
                        crate::chat_app::CHAT_AGENT_ENGINE_CONTRACT,
                    ),
                }
            })
        })
        .await;
        match resolution {
            Ok(capability) => (chat_app::ChatExecutionEngine::Selected(capability), None),
            Err(error) if identity.is_some() => return Err(error),
            Err(_) => (
                chat_app::ChatExecutionEngine::PlainLlm,
                Some(ChatAgentEngineState {
                    status: "fallback".into(),
                    fallback_reason: Some(
                        "The selected engine is unavailable, incompatible, or no longer granted."
                            .into(),
                    ),
                }),
            ),
        }
    } else {
        (chat_app::ChatExecutionEngine::PlainLlm, None)
    };
    {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.set_chat_agent_engine_state(thread_id, engine_state)?;
    }
    let contribution_receipt = receipt_for_contributions(&contributions)?;
    let authorized_injected_contexts = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        authorize_injected_contexts(kernel, &thread_resource_id, injected_contexts)
    })
    .await?;
    Ok(SendPlan {
        contributions,
        session: SessionPlan {
            history: chat_app::conversation_history(&transcript, &attachments),
            images: chat_attachments::references(&attachments),
            model_contributions: contribution_receipt.clone(),
            assistant_profile_ref,
            assistant_profile_digest,
            assistant_capability_refs,
            assistant_profile_skills,
            injected_contexts: authorized_injected_contexts,
            prompt_config,
            runtime_input,
            selected_prompt,
            max_iterations,
            agent_timeout_secs,
            model_settings,
            execution_engine,
            consumer_app_id,
        },
        contribution_receipt,
        attachments,
    })
}

impl SessionPlan {
    pub(super) fn consumer_app_id(&self) -> AppId {
        self.consumer_app_id.clone()
    }

    /// The earlier messages this request carries. `recalled` and `message` take
    /// their room first.
    pub(super) async fn earlier_messages(
        &self,
        host: &Arc<ChatHost>,
        thread_id: &str,
        message: &str,
        recalled: &[AuthorizedChatInjectedContext],
        cancelled: &AtomicBool,
        on_summary: impl FnOnce(),
    ) -> Result<SentHistory, String> {
        let new = llm_client::ChatMessage {
            images: self.images.clone(),
            ..llm_client::ChatMessage::user(message)
        };
        let recalled: usize = recalled
            .iter()
            .map(|recalled| estimate_tokens(&recalled.context.content))
            .sum();
        long_chats::earlier_messages(
            host,
            Sending {
                thread_id,
                holder: &self.consumer_app_id,
                model: &self.model_settings,
                turns: self.history.clone(),
                new_tokens: message_tokens(&new) + recalled,
                cancelled,
            },
            on_summary,
        )
        .await
    }

    /// Open the parent Run and prepare the first step.
    pub(super) async fn start(
        self,
        host: &Arc<ChatHost>,
        thread_id: &str,
        message: &str,
        history: Vec<llm_client::ChatMessage>,
        recalled: Vec<AuthorizedChatInjectedContext>,
    ) -> Result<chat_app::ChatStart, String> {
        let contexts = [self.injected_contexts, recalled].concat();
        let injected_context = chat_app::prepare_injected_context(
            &contexts,
            self.prompt_config.records_injected_context(),
        )?;
        let thread_id = thread_id.to_owned();
        let message = message.to_owned();
        let file_resources = host.file_resources.clone();
        let files = host.files.clone();
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            chat_app::prepare_chat_message_with_prompt_for_consumer(
                kernel,
                &history,
                &message,
                self.images,
                &thread_id,
                self.assistant_profile_ref,
                self.assistant_profile_digest,
                self.assistant_capability_refs,
                self.assistant_profile_skills,
                self.model_contributions,
                injected_context,
                &self.prompt_config,
                &self.runtime_input,
                self.selected_prompt.as_ref(),
                self.max_iterations,
                Duration::from_secs(self.agent_timeout_secs),
                self.model_settings,
                self.execution_engine,
                Some(&file_resources),
                Some(files),
                self.consumer_app_id,
            )
        })
        .await
    }
}

/// What the configuration contributes to one send.
struct SendSettings {
    max_iterations: usize,
    agent_timeout_secs: u64,
    model_settings: chat_app::ChatModelSettings,
    prompt_config: chat_app::ChatPromptConfig,
    runtime_input: chat_app::ChatPromptRuntimeInput,
    selected_prompt: Option<ChatModelProfilePrompt>,
    /// The thread's pinned model profile no longer applies and must be cleared.
    model_profile_stale: bool,
    chat_llm_profile: Option<LlmProfileRuntime>,
}

/// Choose the model, prompt and limits for one send. An identity's pinned
/// profile wins, then the thread's still-current one, then the default.
fn send_settings(
    config: &HostConfigService,
    identity: Option<&Identity>,
    selected_agent_engine_receipt: Option<&ChatAgentEngineReceipt>,
    pinned_model_profile: Option<&ChatModelProfileReceipt>,
    model_profile_source_version: Option<&String>,
) -> Result<SendSettings, String> {
    let max_iterations = config
        .get_app_config("chat")
        .get("max_iterations")
        .and_then(|value| value.as_u64())
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(chat_app::DEFAULT_MAX_LLM_ITERATIONS);
    let configured_agent_timeout_secs = selected_agent_engine_receipt
        .and_then(|receipt| {
            config
                .get_app_config(&receipt.app_id)
                .get("max_duration_secs")
                .and_then(|value| value.as_u64())
        })
        .unwrap_or(crate::agent_worker::DEFAULT_MAX_DURATION_SECS);
    if !(crate::agent_worker::MIN_AGENT_DURATION_SECS
        ..=crate::agent_worker::MAX_AGENT_DURATION_SECS)
        .contains(&configured_agent_timeout_secs)
    {
        return Err(format!(
            "agent max_duration_secs must be between {} and {}",
            crate::agent_worker::MIN_AGENT_DURATION_SECS,
            crate::agent_worker::MAX_AGENT_DURATION_SECS
        ));
    }
    let agent_timeout_secs = configured_agent_timeout_secs;
    let model_profile_source = pinned_model_profile.map(|receipt| receipt.source_app_id.as_str());
    let app_config = model_profile_source
        .map(|app_id| config.get_app_config(app_id))
        .unwrap_or_default();
    let selected_is_current = match (pinned_model_profile, model_profile_source_version) {
        (Some(receipt), Some(version)) => crate::chat_model_profiles::profile_is_current(
            &app_config,
            &receipt.source_app_id,
            version,
            receipt,
        )?,
        (None, _) => false,
        (Some(_), None) => false,
    };
    let identity_profile = identity
        .map(|identity| config.selectable_chat_llm_profile(&identity.spec.profile_id))
        .transpose()?;
    let selected = pinned_model_profile
        .cloned()
        .filter(|_| selected_is_current)
        .filter(|receipt| {
            config
                .selectable_chat_llm_profile(&receipt.connector_id)
                .is_ok()
        });
    let selected_is_usable = selected.is_some();
    let (llm_profile, model_settings) = if let Some(llm_profile) = identity_profile {
        let egress_zone = llm_profile.egress_zone;
        if identity.is_some_and(|id| id.zone != egress_zone.as_str()) {
            return Err("The identity's pinned model zone changed. Choose a new identity.".into());
        }
        (
            Some(llm_profile.clone()),
            chat_app::ChatModelSettings {
                provider_profile_ref: Some(llm_profile.connector_id.clone()),
                provider_egress_zone: Some(egress_zone),
                model: Some(llm_profile.default_model.clone()),
                ..chat_app::ChatModelSettings::default()
            },
        )
    } else if let Some(receipt) = selected {
        let llm_profile = config.selectable_chat_llm_profile(&receipt.connector_id)?;
        let egress_zone = llm_profile.egress_zone;
        let allowed_tool_refs = receipt.tool_refs.iter().cloned().collect();
        (
            Some(llm_profile),
            chat_app::ChatModelSettings {
                provider_profile_ref: Some(receipt.connector_id.clone()),
                provider_egress_zone: Some(egress_zone),
                model: Some(receipt.model.clone()),
                reasoning: receipt.reasoning.clone(),
                temperature: receipt.temperature,
                max_output_tokens: receipt.max_output_tokens,
                allowed_tool_refs: Some(allowed_tool_refs),
                receipt: Some(receipt),
            },
        )
    } else {
        let llm_profile = config.current_llm_profile()?;
        (
            llm_profile.clone(),
            llm_profile
                .map(|profile| chat_app::ChatModelSettings {
                    provider_profile_ref: Some(profile.connector_id),
                    provider_egress_zone: Some(profile.egress_zone),
                    ..chat_app::ChatModelSettings::default()
                })
                .unwrap_or_default(),
        )
    };
    let prompt_config = chat_app::ChatPromptConfig::parse(&config.get_app_config("chat"))?;
    let prompt_config = identity
        .map(|identity| {
            prompt_config
                .clone()
                .with_identity_context(&identity.spec.instructions, &identity.spec.skills)
        })
        .transpose()?
        .unwrap_or(prompt_config);
    let selected_prompt = model_settings
        .receipt
        .as_ref()
        .and_then(|receipt| receipt.prompt.as_ref())
        .cloned();
    let runtime_input = chat_app::ChatPromptRuntimeInput {
        host_version: crate::package::HOST_VERSION.into(),
        mode: String::new(),
        model_id: model_settings
            .model
            .clone()
            .or_else(|| {
                llm_profile
                    .as_ref()
                    .map(|profile| profile.default_model.clone())
            })
            .unwrap_or_default(),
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
    Ok(SendSettings {
        max_iterations,
        agent_timeout_secs,
        model_settings,
        prompt_config,
        runtime_input,
        selected_prompt,
        model_profile_stale: pinned_model_profile.is_some() && !selected_is_usable,
        chat_llm_profile: llm_profile,
    })
}
