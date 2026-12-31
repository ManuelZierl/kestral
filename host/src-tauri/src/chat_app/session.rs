//! Executing one planned Chat request: which child invocation comes next, and
//! what its result means for the reply. The host drives every invocation.
use super::{
    capability_label, rejected_tool_call_note, tool_mapping, tool_refusal_message, AppId, Artifact,
    BTreeMap, CapabilityName, CapabilityRef, ChatInjectedContextReceipt, ChatMessage,
    ChatModelSettings, ChatPromptPreview, ChatPromptSkillStatus, ChatReply, DataScope, Duration,
    ImageSource, Initiator, InvocationResult, JsonObject, Kernel, LlmChatMessage, LlmResponse,
    PrepareInvocation, PreparedInvocation, RefusalReason, RunId, RunTerminalState, ToolCall,
    ToolCallFunction, ToolDefinition, Value, VecDeque, LLM_GENERATE, LLM_PROVIDER,
};

/// The host-owned result of preparing one child invocation. The token is
/// opaque to chat; only the host drives its execution and finalization.
pub struct PreparedChatInvocation {
    pub child_run_id: RunId,
    pub prepared: Option<PreparedInvocation>,
    parent_run_id: RunId,
    kind: ChatInvocationKind,
}

impl PreparedChatInvocation {
    pub fn parent_run_id(&self) -> &RunId {
        &self.parent_run_id
    }

    pub fn is_agent_run(&self) -> bool {
        matches!(self.kind, ChatInvocationKind::AgentRun)
    }

    /// The app a tool call goes to. The model provider and an agent engine are
    /// the reply itself.
    pub fn tool_provider(&self) -> Option<&AppId> {
        match &self.kind {
            ChatInvocationKind::ToolCall(call) => Some(&call.capability.provider),
            ChatInvocationKind::AgentRun | ChatInvocationKind::LlmGenerate => None,
        }
    }

    pub fn uses_system_prompt(&self) -> bool {
        matches!(
            self.kind,
            ChatInvocationKind::AgentRun | ChatInvocationKind::LlmGenerate
        )
    }
}

#[derive(Clone)]
pub(super) struct PendingToolCall {
    tool_call_id: String,
    tool_name: String,
    capability: CapabilityRef,
    arguments: JsonObject,
    data_scope: DataScope,
}

pub(super) enum ChatInvocationKind {
    AgentRun,
    LlmGenerate,
    ToolCall(PendingToolCall),
}

pub enum ChatStep {
    Complete(ChatReply),
    Continue,
    // Boxed: PreparedChatInvocation is much larger than a ChatReply, so keeping
    // it inline would bloat every ChatStep move.
    Execute(Box<PreparedChatInvocation>),
}

/// State for one chat request. The host drives a phased child-invocation loop
/// and finalizes the parent run when Chat settles on a reply.
pub struct ChatSession {
    pub(super) parent_run_id: RunId,
    pub(super) consumer_app_id: AppId,
    pub(super) mode: ChatMode,
    pub(super) prompt_preview: ChatPromptPreview,
    pub(super) assistant_profile_ref: String,
    pub(super) assistant_profile_digest: String,
    pub(super) assistant_capability_refs: Vec<String>,
    pub(super) model_settings: ChatModelSettings,
    pub(super) available_tool_refs: Vec<String>,
    pub(super) agent_engine_ref: Option<CapabilityRef>,
    pub(super) agent_engine_version: Option<String>,
    pub(super) agent_engine_features: Vec<String>,
    pub(super) agent_engine_name: String,
    /// Notes about tool calls that were not run, for the person to see.
    pub(super) rejected_tool_calls: Vec<ChatMessage>,
    pub(super) injected_context_receipt: Option<ChatInjectedContextReceipt>,
    pub(super) status_message: Option<ChatMessage>,
    pub(super) preparation_error: Option<String>,
    pub(super) failed: bool,
    pub(super) file_resources: Option<crate::file_resources::SharedFileResources>,
    pub(super) images: Option<ImageSource>,
}

pub(super) enum ChatMode {
    Agent {
        timeout: Duration,
        capability: CapabilityRef,
        input: JsonObject,
    },
    Plain(Box<PlainChatState>),
}

pub(super) struct PlainChatState {
    pub(super) transcript: Vec<LlmChatMessage>,
    pub(super) tool_definitions: Vec<ToolDefinition>,
    pub(super) tool_lookup: BTreeMap<String, tool_mapping::ChatToolBinding>,
    pub(super) pending_tool_calls: VecDeque<PendingToolCall>,
    pub(super) artifacts: Vec<Artifact>,
    pub(super) reasoning: Vec<String>,
    pub(super) llm_iterations: usize,
    pub(super) max_iterations: usize,
    pub(super) timeout: Duration,
    pub(super) model_settings: ChatModelSettings,
}

impl ChatSession {
    pub fn parent_run_id(&self) -> &RunId {
        &self.parent_run_id
    }

    pub(crate) fn images(&self) -> Option<ImageSource> {
        self.images.clone()
    }

    pub fn status_message(&self) -> Option<ChatMessage> {
        self.status_message.clone()
    }

    pub(crate) fn injected_context_receipt(&self) -> Option<ChatInjectedContextReceipt> {
        self.injected_context_receipt.clone()
    }

    pub fn prompt_preview(&self) -> &ChatPromptPreview {
        &self.prompt_preview
    }

    pub fn assistant_profile_ref(&self) -> String {
        self.assistant_profile_ref.clone()
    }

    pub fn assistant_profile_digest(&self) -> String {
        self.assistant_profile_digest.clone()
    }

    pub fn assistant_capability_refs(&self) -> Vec<String> {
        self.assistant_capability_refs.clone()
    }

    pub fn enabled_skill_digests(&self) -> Vec<String> {
        self.prompt_preview
            .available_skills
            .iter()
            .filter(|skill| matches!(skill.status, ChatPromptSkillStatus::Enabled))
            .map(|skill| skill.content_hash.clone())
            .collect()
    }

    pub fn available_capability_refs(&self) -> Vec<String> {
        let mut capabilities = self.available_tool_refs.clone();
        capabilities.sort();
        capabilities.dedup();
        capabilities
    }

    pub fn model_profile_receipt(
        &self,
    ) -> Option<crate::chat_model_profiles::ChatModelProfileReceipt> {
        self.model_settings.receipt.clone()
    }

    pub fn provider_profile_ref(&self) -> String {
        self.model_settings
            .provider_profile_ref
            .clone()
            .unwrap_or_default()
    }

    pub fn agent_engine_ref(&self) -> Option<String> {
        self.agent_engine_ref
            .as_ref()
            .map(|capability| format!("{}/{}", capability.provider, capability.capability))
    }

    pub fn agent_engine_version(&self) -> Option<String> {
        self.agent_engine_version.clone()
    }

    pub fn agent_engine_features(&self) -> Vec<String> {
        self.agent_engine_features.clone()
    }

    pub(crate) fn take_rejected_tool_calls(&mut self) -> Vec<ChatMessage> {
        std::mem::take(&mut self.rejected_tool_calls)
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn prepare_next(&mut self, kernel: &mut Kernel) -> Result<ChatStep, String> {
        if let Some(error) = self.preparation_error.take() {
            self.failed = true;
            return Ok(ChatStep::Complete(ChatReply {
                text: format!("Sorry, something went wrong: {error}"),
                reasoning: None,
                run_id: Some(self.parent_run_id.clone()),
                artifacts: vec![],
                truncated: false,
            }));
        }
        match &mut self.mode {
            ChatMode::Agent {
                timeout,
                capability,
                input,
            } => {
                let child_run_id = kernel
                    .start_run(
                        Initiator::Run {
                            app_id: self.consumer_app_id.clone(),
                            parent_run_id: self.parent_run_id.clone(),
                        },
                        "chat delegation",
                    )
                    .map_err(|error| error.to_string())?;
                let prepared = match kernel.prepare_invocation_with_timeout(
                    &child_run_id,
                    capability,
                    app_host_kernel::invocation::InvocationRequest {
                        input: input.clone(),
                        data_scope: app_host_kernel::primitives::grant::DataScope::None,
                    },
                    *timeout,
                ) {
                    Err(error) => {
                        let _ = kernel.end_run(&child_run_id, RunTerminalState::Failed);
                        self.failed = true;
                        return Ok(ChatStep::Complete(preparation_error_reply(
                            self.parent_run_id.clone(),
                            error.to_string(),
                        )));
                    }
                    Ok(PrepareInvocation::Prepared(prepared)) => prepared,
                    Ok(PrepareInvocation::Refused(result)) => {
                        let terminal_state = match &result {
                            InvocationResult::Completed { .. } => RunTerminalState::Completed,
                            InvocationResult::Failed { .. } => RunTerminalState::Failed,
                            // Only a genuine cancellation is Cancelled; a denial
                            // (no grant, revoked, approval denied) is a Failure —
                            // matching the agent-worker dispatch so the ledger is consistent.
                            InvocationResult::Refused {
                                reason: RefusalReason::Cancelled,
                            } => RunTerminalState::Cancelled,
                            InvocationResult::Refused { .. } => RunTerminalState::Failed,
                        };
                        let _ = kernel.end_run(&child_run_id, terminal_state);
                        self.failed = true;
                        let text = match result {
                            InvocationResult::Refused { reason } => tool_refusal_message(
                                &self.consumer_app_id,
                                capability,
                                reason,
                                &DataScope::None,
                            ),
                            InvocationResult::Failed { error } => {
                                format!("Agent Engine failed before execution: {error}")
                            }
                            InvocationResult::Completed { .. } => {
                                "Agent Engine ended before execution.".into()
                            }
                        };
                        return Ok(ChatStep::Complete(ChatReply {
                            text,
                            reasoning: None,
                            run_id: Some(self.parent_run_id.clone()),
                            artifacts: vec![],
                            truncated: false,
                        }));
                    }
                };
                Ok(ChatStep::Execute(Box::new(PreparedChatInvocation {
                    child_run_id,
                    prepared: Some(prepared),
                    parent_run_id: self.parent_run_id.clone(),
                    kind: ChatInvocationKind::AgentRun,
                })))
            }
            ChatMode::Plain(state) => {
                if let Some(mut tool_call) = state.pending_tool_calls.pop_front() {
                    let child_run_id = kernel
                        .start_run(
                            Initiator::Run {
                                app_id: self.consumer_app_id.clone(),
                                parent_run_id: self.parent_run_id.clone(),
                            },
                            &format!("Invoke {}", tool_call.capability.qualified_name()),
                        )
                        .map_err(|error| error.to_string())?;
                    let data_scope = crate::tool_mapping::invocation_data_scope(
                        kernel,
                        &self.consumer_app_id,
                        &tool_call.capability,
                        &tool_call.arguments,
                    );
                    tool_call.data_scope = data_scope.clone();
                    let prepared = match kernel.prepare_invocation_with_timeout(
                        &child_run_id,
                        &tool_call.capability,
                        app_host_kernel::invocation::InvocationRequest {
                            input: tool_call.arguments.clone(),
                            data_scope,
                        },
                        super::TOOL_TIMEOUT,
                    ) {
                        // The model can correct its own arguments; the
                        // iteration limit still bounds the retries.
                        Err(app_host_kernel::KernelError::InvalidCapabilityInput {
                            message,
                            ..
                        }) => {
                            let _ = kernel.end_run(&child_run_id, RunTerminalState::Failed);
                            let label = capability_label(&tool_call.capability);
                            // A violation at the root has an empty path.
                            let message = message.trim_start_matches([':', ' ']).to_string();
                            self.rejected_tool_calls.push(rejected_tool_call_note(
                                &label,
                                &message,
                                child_run_id,
                            ));
                            state.transcript.push(LlmChatMessage {
                                images: vec![],
                                role: "tool".into(),
                                content: format!("{label} rejected invalid arguments: {message}"),
                                tool_calls: None,
                                tool_call_id: Some(tool_call.tool_call_id),
                                name: Some(tool_call.tool_name),
                            });
                            return Ok(ChatStep::Continue);
                        }
                        Err(error) => {
                            let _ = kernel.end_run(&child_run_id, RunTerminalState::Failed);
                            self.failed = true;
                            return Ok(ChatStep::Complete(preparation_error_reply(
                                self.parent_run_id.clone(),
                                error.to_string(),
                            )));
                        }
                        Ok(PrepareInvocation::Prepared(prepared)) => {
                            match crate::artifacts_app::refuse_accepted_call(
                                kernel,
                                &tool_call.capability,
                                &tool_call.arguments,
                                PrepareInvocation::Prepared(prepared),
                            )
                            .and_then(|prepared| {
                                crate::file_resources::refuse_accepted_call(
                                    self.file_resources.as_ref(),
                                    &tool_call.capability,
                                    &tool_call.arguments,
                                    prepared,
                                )
                            }) {
                                Ok(PrepareInvocation::Prepared(prepared)) => prepared,
                                refused => {
                                    let _ = kernel.end_run(&child_run_id, RunTerminalState::Failed);
                                    state.transcript.push(LlmChatMessage {
                                        images: vec![],
                                        role: "tool".into(),
                                        content: refused.err().unwrap_or_default(),
                                        tool_calls: None,
                                        tool_call_id: Some(tool_call.tool_call_id),
                                        name: Some(tool_call.tool_name),
                                    });
                                    return Ok(ChatStep::Continue);
                                }
                            }
                        }
                        Ok(PrepareInvocation::Refused(result)) => {
                            let terminal_state = match &result {
                                InvocationResult::Completed { .. } => RunTerminalState::Completed,
                                InvocationResult::Failed { .. } => RunTerminalState::Failed,
                                InvocationResult::Refused {
                                    reason: RefusalReason::Cancelled,
                                } => RunTerminalState::Cancelled,
                                InvocationResult::Refused { .. } => RunTerminalState::Failed,
                            };
                            let _ = kernel.end_run(&child_run_id, terminal_state);
                            let message = match result {
                                InvocationResult::Refused {
                                    reason: RefusalReason::Cancelled,
                                } => {
                                    return Ok(ChatStep::Complete(ChatReply {
                                        text: "Request cancelled.".into(),
                                        reasoning: None,
                                        run_id: Some(self.parent_run_id.clone()),
                                        artifacts: std::mem::take(&mut state.artifacts),
                                        truncated: false,
                                    }));
                                }
                                InvocationResult::Refused { reason } => tool_refusal_message(
                                    &self.consumer_app_id,
                                    &tool_call.capability,
                                    reason,
                                    &tool_call.data_scope,
                                ),
                                InvocationResult::Failed { error } => format!(
                                    "{} failed: {error}",
                                    capability_label(&tool_call.capability)
                                ),
                                InvocationResult::Completed { .. } => {
                                    "tool invocation ended before execution".into()
                                }
                            };
                            state.transcript.push(LlmChatMessage {
                                images: vec![],
                                role: "tool".into(),
                                content: message,
                                tool_calls: None,
                                tool_call_id: Some(tool_call.tool_call_id),
                                name: Some(tool_call.tool_name),
                            });
                            return Ok(ChatStep::Continue);
                        }
                    };
                    return Ok(ChatStep::Execute(Box::new(PreparedChatInvocation {
                        child_run_id,
                        prepared: Some(prepared),
                        parent_run_id: self.parent_run_id.clone(),
                        kind: ChatInvocationKind::ToolCall(tool_call),
                    })));
                }
                if state.llm_iterations >= state.max_iterations {
                    self.failed = true;
                    let mut text = format!(
                        "I reached the chat iteration limit ({}) before I could finish.",
                        state.max_iterations
                    );
                    if let Some(note) = self.rejected_tool_calls.last() {
                        text = format!("{text}\n\n{}", note.text);
                    }
                    return Ok(ChatStep::Complete(ChatReply {
                        text,
                        reasoning: take_reasoning(&mut state.reasoning, None),
                        run_id: Some(self.parent_run_id.clone()),
                        artifacts: std::mem::take(&mut state.artifacts),
                        truncated: false,
                    }));
                }
                let mut transcript = state.transcript.clone();
                match &self.images {
                    Some(images) => images.resolve(&mut transcript)?,
                    None => crate::chat_attachments::require_no_references(&transcript)?,
                }
                let child_run_id = kernel
                    .start_run(
                        Initiator::Run {
                            app_id: self.consumer_app_id.clone(),
                            parent_run_id: self.parent_run_id.clone(),
                        },
                        "chat fallback",
                    )
                    .map_err(|error| error.to_string())?;
                let (capability, input) =
                    llm_generate_input(&transcript, &state.tool_definitions, &state.model_settings);
                let data_scope = crate::llm_provider::invocation_data_scope_for_target(
                    kernel,
                    &self.consumer_app_id,
                    &capability,
                    state.model_settings.provider_profile_ref.as_deref(),
                    state.model_settings.provider_egress_zone,
                );
                let prepared = match kernel.prepare_invocation_with_timeout(
                    &child_run_id,
                    &capability,
                    app_host_kernel::invocation::InvocationRequest { input, data_scope },
                    state.timeout,
                ) {
                    Err(error) => {
                        let _ = kernel.end_run(&child_run_id, RunTerminalState::Failed);
                        self.failed = true;
                        return Ok(ChatStep::Complete(preparation_error_reply(
                            self.parent_run_id.clone(),
                            error.to_string(),
                        )));
                    }
                    Ok(PrepareInvocation::Prepared(prepared)) => prepared,
                    Ok(PrepareInvocation::Refused(result)) => {
                        let terminal_state = match &result {
                            InvocationResult::Completed { .. } => RunTerminalState::Completed,
                            InvocationResult::Failed { .. } => RunTerminalState::Failed,
                            // Only a genuine cancellation is Cancelled; a denial
                            // (no grant, revoked, approval denied) is a Failure —
                            // matching the agent-worker dispatch so the ledger is consistent.
                            InvocationResult::Refused {
                                reason: RefusalReason::Cancelled,
                            } => RunTerminalState::Cancelled,
                            InvocationResult::Refused { .. } => RunTerminalState::Failed,
                        };
                        let _ = kernel.end_run(&child_run_id, terminal_state);
                        self.failed = true;
                        let text = match result {
                            InvocationResult::Refused { reason } => tool_refusal_message(
                                &self.consumer_app_id,
                                &capability,
                                reason,
                                &DataScope::None,
                            ),
                            InvocationResult::Failed { error } => {
                                format!("Model provider failed before execution: {error}")
                            }
                            InvocationResult::Completed { .. } => {
                                "Model provider ended before execution.".into()
                            }
                        };
                        return Ok(ChatStep::Complete(ChatReply {
                            text,
                            reasoning: None,
                            run_id: Some(self.parent_run_id.clone()),
                            artifacts: std::mem::take(&mut state.artifacts),
                            truncated: false,
                        }));
                    }
                };
                Ok(ChatStep::Execute(Box::new(PreparedChatInvocation {
                    child_run_id,
                    prepared: Some(prepared),
                    parent_run_id: self.parent_run_id.clone(),
                    kind: ChatInvocationKind::LlmGenerate,
                })))
            }
        }
    }

    /// Finalize one child invocation. Plain LLM chat may queue more work until
    /// it either reaches a final assistant response or exhausts its limit.
    pub fn finalize_next(
        &mut self,
        kernel: &mut Kernel,
        invocation: PreparedChatInvocation,
        result: InvocationResult,
    ) -> Result<Option<ChatReply>, String> {
        let terminal_state = match &result {
            InvocationResult::Completed { .. } => RunTerminalState::Completed,
            InvocationResult::Failed { .. } => RunTerminalState::Failed,
            InvocationResult::Refused {
                reason: RefusalReason::Cancelled,
            } => RunTerminalState::Cancelled,
            InvocationResult::Refused { .. } => RunTerminalState::Failed,
        };
        kernel
            .end_run(&invocation.child_run_id, terminal_state)
            .map_err(|error| error.to_string())?;
        self.accept_result(invocation, result)
    }

    pub(crate) fn accept_result(
        &mut self,
        invocation: PreparedChatInvocation,
        result: InvocationResult,
    ) -> Result<Option<ChatReply>, String> {
        let parent_run_id = invocation.parent_run_id.clone();
        if matches!(
            &result,
            InvocationResult::Refused {
                reason: RefusalReason::Cancelled,
            }
        ) {
            let artifacts = match &mut self.mode {
                ChatMode::Plain(state) => std::mem::take(&mut state.artifacts),
                ChatMode::Agent { .. } => vec![],
            };
            return Ok(Some(ChatReply {
                text: "Request cancelled.".into(),
                reasoning: None,
                run_id: Some(parent_run_id),
                artifacts,
                truncated: false,
            }));
        }
        match (invocation.kind, result) {
            (ChatInvocationKind::AgentRun, InvocationResult::Completed { result, artifacts }) => {
                let reply: crate::agent_worker_protocol::AgentResult =
                    serde_json::from_value(result)
                        .map_err(|error| format!("failed to parse agent result: {error}"))?;
                if reply.text.trim().is_empty() {
                    self.failed = true;
                    let text = match reply.finish_reason {
                        crate::agent_worker_protocol::AgentFinishReason::MaxTurns => {
                            "The Agent Engine reached its turn limit without producing a visible reply. Retry with a narrower request or check the run ledger for details."
                        }
                        crate::agent_worker_protocol::AgentFinishReason::Stop => {
                            "The Agent Engine returned an empty reply. Retry the message or check the run ledger for details."
                        }
                    };
                    return Ok(Some(ChatReply {
                        text: text.into(),
                        reasoning: reply.reasoning,
                        run_id: Some(parent_run_id),
                        artifacts,
                        truncated: false,
                    }));
                }
                Ok(Some(ChatReply {
                    text: reply.text,
                    reasoning: reply.reasoning,
                    run_id: Some(parent_run_id),
                    artifacts,
                    truncated: false,
                }))
            }
            (ChatInvocationKind::AgentRun, InvocationResult::Refused { reason }) => {
                self.failed = true;
                let engine = &self.agent_engine_name;
                let text = match (reason, self.agent_engine_ref.as_ref()) {
                    (RefusalReason::ApprovalDenied, _) | (_, None) => {
                        format!("You did not allow this run, so {engine} did not start.")
                    }
                    (reason, Some(capability)) => tool_refusal_message(
                        &self.consumer_app_id,
                        capability,
                        reason,
                        &DataScope::None,
                    ),
                };
                Ok(Some(ChatReply {
                    text,
                    reasoning: None,
                    run_id: Some(parent_run_id),
                    artifacts: vec![],
                    truncated: false,
                }))
            }
            (ChatInvocationKind::AgentRun, InvocationResult::Failed { error }) => {
                self.failed = true;
                let engine = &self.agent_engine_name;
                let text = match crate::chat_attachments::agent_failure(&error) {
                    Some(reason) => reason.into(),
                    None => {
                        let error: String = error.chars().take(600).collect();
                        format!("{engine} could not complete this request. It reported: {error}")
                    }
                };
                Ok(Some(ChatReply {
                    text,
                    reasoning: None,
                    run_id: Some(parent_run_id),
                    artifacts: vec![],
                    truncated: false,
                }))
            }
            (
                ChatInvocationKind::LlmGenerate,
                InvocationResult::Completed { result, artifacts },
            ) => {
                let reply: LlmResponse = serde_json::from_value(result)
                    .map_err(|error| format!("failed to parse LLM response: {error}"))?;
                let ChatMode::Plain(state) = &mut self.mode else {
                    return Err("plain LLM state missing".into());
                };
                state.llm_iterations += 1;
                state.artifacts.extend(artifacts);
                if let Some(tool_calls) = reply.message.tool_calls.clone() {
                    if !tool_calls.is_empty() {
                        append_reasoning(&mut state.reasoning, reply.reasoning);
                        state.transcript.push(LlmChatMessage {
                            images: vec![],
                            role: "assistant".into(),
                            content: reply.message.content,
                            tool_calls: Some(tool_calls.clone()),
                            tool_call_id: None,
                            name: None,
                        });
                        queue_tool_calls(state, tool_calls);
                        return Ok(None);
                    }
                }
                let reasoning = take_reasoning(&mut state.reasoning, reply.reasoning);
                let truncated = reply.finish_reason == "length";
                let artifacts = std::mem::take(&mut state.artifacts);
                if reply.message.content.trim().is_empty() {
                    self.failed = true;
                    let text = empty_llm_reply_message(truncated, reasoning.is_some());
                    return Ok(Some(ChatReply {
                        text: text.into(),
                        reasoning,
                        run_id: Some(parent_run_id),
                        artifacts,
                        truncated: false,
                    }));
                }
                Ok(Some(ChatReply {
                    text: reply.message.content,
                    reasoning,
                    run_id: Some(parent_run_id),
                    artifacts,
                    truncated,
                }))
            }
            (
                ChatInvocationKind::ToolCall(pending),
                InvocationResult::Completed { result, artifacts },
            ) => {
                let ChatMode::Plain(state) = &mut self.mode else {
                    return Err("plain LLM state missing".into());
                };
                state.artifacts.extend(artifacts);
                state.transcript.push(LlmChatMessage {
                    images: vec![],
                    role: "tool".into(),
                    content: crate::tool_mapping::result_for_model(
                        &pending.capability,
                        &pending.tool_name,
                        result,
                    ),
                    tool_calls: None,
                    tool_call_id: Some(pending.tool_call_id),
                    name: Some(pending.tool_name),
                });
                Ok(None)
            }
            (ChatInvocationKind::ToolCall(pending), InvocationResult::Refused { reason }) => {
                let ChatMode::Plain(state) = &mut self.mode else {
                    return Err("plain LLM state missing".into());
                };
                if reason == RefusalReason::Cancelled {
                    return Ok(Some(ChatReply {
                        text: "Request cancelled.".into(),
                        reasoning: None,
                        run_id: Some(parent_run_id),
                        artifacts: std::mem::take(&mut state.artifacts),
                        truncated: false,
                    }));
                }
                let capability = &pending.capability;
                state.transcript.push(LlmChatMessage {
                    images: vec![],
                    role: "tool".into(),
                    content: tool_refusal_message(
                        &self.consumer_app_id,
                        capability,
                        reason,
                        &pending.data_scope,
                    ),
                    tool_calls: None,
                    tool_call_id: Some(pending.tool_call_id),
                    name: Some(pending.tool_name),
                });
                Ok(None)
            }
            (ChatInvocationKind::ToolCall(pending), InvocationResult::Failed { error }) => {
                let ChatMode::Plain(state) = &mut self.mode else {
                    return Err("plain LLM state missing".into());
                };
                state.transcript.push(LlmChatMessage {
                    images: vec![],
                    role: "tool".into(),
                    content: format!("{} failed: {error}", capability_label(&pending.capability)),
                    tool_calls: None,
                    tool_call_id: Some(pending.tool_call_id),
                    name: Some(pending.tool_name),
                });
                Ok(None)
            }
            (ChatInvocationKind::LlmGenerate, InvocationResult::Refused { reason }) => {
                Err(format!("LLM call refused: {reason:?}"))
            }
            (ChatInvocationKind::LlmGenerate, InvocationResult::Failed { error }) => {
                Err(format!("LLM call failed: {error}"))
            }
        }
    }
}

fn empty_llm_reply_message(truncated: bool, has_reasoning: bool) -> &'static str {
    match (truncated, has_reasoning) {
        (true, true) => {
            "The model reached its length limit while thinking and produced no visible reply. Start a new thread, shorten the conversation, or increase the model's context or output limit."
        }
        (true, false) => {
            "The model reached its length limit before producing a visible reply. Start a new thread, shorten the conversation, or increase the model's context or output limit."
        }
        (false, true) => {
            "The model finished thinking without producing a visible reply. Retry the message or try another model."
        }
        (false, false) => "The model returned an empty reply. Retry the message or try another model.",
    }
}

fn preparation_error_reply(parent_run_id: RunId, error: String) -> ChatReply {
    ChatReply {
        text: format!("Sorry, something went wrong: {error}"),
        reasoning: None,
        run_id: Some(parent_run_id),
        artifacts: vec![],
        truncated: false,
    }
}

fn queue_tool_calls(state: &mut PlainChatState, tool_calls: Vec<ToolCall>) {
    for tool_call in tool_calls {
        let ToolCall {
            id: tool_call_id,
            type_: _,
            function:
                ToolCallFunction {
                    name: tool_name,
                    arguments,
                },
        } = tool_call;
        let Some(binding) = state.tool_lookup.get(&tool_name).cloned() else {
            state.transcript.push(LlmChatMessage {
                images: vec![],
                role: "tool".into(),
                content: format!("tool {tool_name} is not available"),
                tool_calls: None,
                tool_call_id: Some(tool_call_id),
                name: Some(tool_name),
            });
            continue;
        };
        let arguments = match serde_json::from_str::<JsonObject>(&arguments) {
            Ok(arguments) => arguments,
            Err(error) => {
                state.transcript.push(LlmChatMessage {
                    images: vec![],
                    role: "tool".into(),
                    content: format!(
                        "{} rejected invalid arguments: {error}",
                        capability_label(&binding.capability)
                    ),
                    tool_calls: None,
                    tool_call_id: Some(tool_call_id),
                    name: Some(tool_name.clone()),
                });
                continue;
            }
        };
        state.pending_tool_calls.push_back(PendingToolCall {
            tool_call_id,
            tool_name,
            capability: binding.capability.clone(),
            arguments: binding.bind(arguments),
            data_scope: DataScope::None,
        });
    }
}

fn append_reasoning(reasoning: &mut Vec<String>, next: Option<String>) {
    if let Some(next) = next.filter(|value| !value.trim().is_empty()) {
        reasoning.push(next);
    }
}

fn take_reasoning(reasoning: &mut Vec<String>, final_reasoning: Option<String>) -> Option<String> {
    append_reasoning(reasoning, final_reasoning);
    if reasoning.is_empty() {
        None
    } else {
        Some(std::mem::take(reasoning).join("\n\n"))
    }
}

pub(super) fn llm_generate_input(
    transcript: &[LlmChatMessage],
    tool_definitions: &[ToolDefinition],
    model_settings: &ChatModelSettings,
) -> (CapabilityRef, JsonObject) {
    let mut input = JsonObject::new();
    input.insert(
        "messages".into(),
        serde_json::to_value(transcript).expect("chat transcript serialize"),
    );
    if let Some(profile) = &model_settings.provider_profile_ref {
        input.insert("profile".into(), Value::String(profile.clone()));
    }
    if let Some(model) = &model_settings.model {
        input.insert("model".into(), Value::String(model.clone()));
    }
    if let Some(reasoning) = &model_settings.reasoning {
        input.insert("reasoning".into(), Value::String(reasoning.clone()));
    }
    if let Some(temperature) = model_settings.temperature {
        input.insert("temperature".into(), Value::from(temperature));
    }
    if let Some(max_output_tokens) = model_settings.max_output_tokens {
        input.insert("max_output_tokens".into(), Value::from(max_output_tokens));
    }
    if !tool_definitions.is_empty() {
        input.insert(
            "tools".into(),
            serde_json::to_value(tool_definitions).expect("chat tools serialize"),
        );
    }
    (
        CapabilityRef {
            provider: AppId::new(LLM_PROVIDER),
            capability: CapabilityName::new(LLM_GENERATE),
        },
        input,
    )
}
