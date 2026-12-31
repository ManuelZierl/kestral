pub(crate) mod app_call;
mod documents;
pub(crate) mod long_chats;
mod planning;
mod recall;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use app_host_kernel::ids::{AppId, CapabilityName, ResourceId, RunId};
use app_host_kernel::invocation::RefusalReason;
use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::{DataScope, DenialReason, GrantStatus};
use app_host_kernel::primitives::run::{InvocationRecord, RunTerminalState};
use app_host_kernel::services::ledger::{LedgerEvent, LedgerRecord};
use app_host_kernel::services::router::AppDataChangeKind;
use sha2::Digest;

use crate::agent_worker::KernelInvokerClient;
use crate::chat_app;
use crate::chat_attachments::ImageUploads;
use crate::chat_import::ImportUploads;
use crate::chat_operations::{Admission, ChatOperations};
use crate::chat_store::{
    AuthorizedChatInjectedContext, ChatAttachment, ChatCompositionReceipt, ChatContribution,
    ChatInjectedContext, ChatMessage, ChatMessageRole, ChatMessageStatus, ChatPromptReceiptLayer,
    ChatStore, ContributionIdentity,
};
use crate::config::HostConfigService;
use crate::file_resources::SharedFileResources;
use crate::kernel_access::with_kernel_blocking;
use crate::stored_files::StoredFiles;
use crate::surface_files::SurfaceFiles;
use crate::{identities, ChatStreamEvent, ChatStreamEventKind, SendChatMessageResult};
use planning::{plan_send, SendPlan};

/// What Chat may touch: sending, its threads and the settings a send reads.
pub(crate) struct ChatHost {
    pub(crate) kernel: Arc<Mutex<Kernel>>,
    pub(crate) kernel_invoker: KernelInvokerClient,
    pub(crate) config: Arc<Mutex<HostConfigService>>,
    pub(crate) chat_store: Arc<Mutex<ChatStore>>,
    pub(crate) chat_operations: Arc<ChatOperations>,
    pub(crate) file_resources: SharedFileResources,
    pub(crate) identities: Arc<Mutex<identities::Store>>,
    pub(crate) files: StoredFiles,
    pub(crate) image_uploads: ImageUploads,
    pub(crate) chat_imports: ImportUploads,
    pub(crate) known_models: crate::model_facts::KnownModels,
    pub(crate) app_files: Arc<SurfaceFiles>,
    pub(crate) usage: Arc<crate::usage::UsageStore>,
}

impl ChatHost {
    pub(crate) fn store(&self) -> Result<MutexGuard<'_, ChatStore>, String> {
        self.chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())
    }
}

pub(crate) async fn send_chat_message_with_progress(
    host: Arc<ChatHost>,
    thread_id: String,
    message: String,
    request_id: String,
    on_event: Arc<dyn Fn(ChatStreamEvent) + Send + Sync>,
) -> Result<SendChatMessageResult, String> {
    let trimmed = message.trim().to_string();
    if request_id.trim().is_empty() {
        return Err("chat request id must not be empty".into());
    }
    if request_id.len() > 128 {
        return Err("chat request id must be at most 128 characters".into());
    }

    let cancelled = Arc::new(AtomicBool::new(false));
    let _send_guard = match host.chat_operations.admit(
        &host.chat_store,
        &thread_id,
        &request_id,
        &trimmed,
        cancelled.clone(),
    )? {
        Admission::Started(guard) => guard,
        Admission::Completed(thread) => return Ok(SendChatMessageResult { thread: *thread }),
    };
    if trimmed.is_empty()
        && host
            .store()?
            .get_thread(&thread_id)?
            .draft_attachments
            .is_empty()
    {
        return Err("chat message must not be empty".into());
    }

    let on_event: Arc<dyn Fn(ChatStreamEvent) + Send + Sync> = {
        let operations = host.chat_operations.clone();
        let thread_id = thread_id.clone();
        Arc::new(move |event| {
            operations.record_stream(&thread_id, &event);
            on_event(event);
        })
    };

    let SendPlan {
        contributions,
        contribution_receipt,
        attachments,
        session,
    } = plan_send(&host, &thread_id).await?;
    let attachment_receipt: Vec<_> = attachments
        .iter()
        .map(|attachment| match attachment {
            ChatAttachment::Image { sha256, .. } => format!("image/{sha256}"),
            ChatAttachment::Document { sha256, .. } => format!("document/{sha256}"),
            ChatAttachment::File { sha256, .. } => format!("file/{sha256}"),
        })
        .collect();
    let earlier = host.store()?.get_thread(&thread_id)?.messages();
    let recent = recall::last_exchange(&earlier);
    let model_message = crate::chat_attachments::with_document_names(&trimmed, &attachments);
    host.store()?.append_user_message_with(
        &thread_id,
        trimmed.clone(),
        attachments.clone(),
        request_id.clone(),
    )?;
    let holder = session.consumer_app_id();
    let added = async {
        let mut added = documents::excerpts_for_message(
            &host,
            &thread_id,
            &trimmed,
            &recent,
            holder.clone(),
            (&earlier, &attachments),
            &cancelled,
        )
        .await?;
        let recalled =
            recall::recall_for_message(&host, &thread_id, &trimmed, &recent, holder, &cancelled)
                .await?;
        added.contexts.extend(recalled.contexts);
        added.receipts.extend(recalled.receipts);
        Ok::<_, String>(added)
    }
    .await;
    let mut history_receipt = None;
    let (prepared_chat, recalls) = match added {
        Ok(added) => {
            let earlier = session
                .earlier_messages(
                    &host,
                    &thread_id,
                    &model_message,
                    &added.contexts,
                    &cancelled,
                    || {
                        on_event(ChatStreamEvent {
                            kind: ChatStreamEventKind::Summarizing,
                            content: String::new(),
                            reasoning: String::new(),
                        })
                    },
                )
                .await;
            let prepared = match earlier {
                Ok(earlier) => {
                    history_receipt = earlier.receipt;
                    session
                        .start(
                            &host,
                            &thread_id,
                            &model_message,
                            earlier.messages,
                            added.contexts,
                        )
                        .await
                }
                Err(error) => Err(error),
            };
            (prepared, added.receipts)
        }
        Err(error) => (Err(error), vec![]),
    };

    // Kept here so a cancelled or failed reply does not lose what was shown.
    let partial = Arc::new(Mutex::new(PartialReply::default()));
    let on_event: Arc<dyn Fn(ChatStreamEvent) + Send + Sync> = {
        let partial = partial.clone();
        Arc::new(move |event| {
            if let Ok(mut partial) = partial.lock() {
                partial.record(&event);
            }
            on_event(event);
        })
    };

    // The parent run of a send that failed, so the message can link to it.
    let mut failed_run = None;
    let run_outcome = match prepared_chat {
        Err(error) => Err(error),
        Ok(chat_app::ChatStart::Immediate(reply)) => {
            with_kernel_blocking(host.kernel.clone(), move |kernel| {
                Ok((
                    build_assistant_messages(kernel.records(), reply, None),
                    None,
                ))
            })
            .await
        }
        Ok(chat_app::ChatStart::Active(session)) => {
            execute_chat_session(
                host.clone(),
                on_event,
                cancelled,
                thread_id.clone(),
                *session,
                &mut failed_run,
            )
            .await
        }
    };

    match run_outcome {
        Ok((mut messages, prompt_receipt)) => {
            if let Ok(partial) = partial.lock() {
                keep_partial_reply(&mut messages, &partial);
            }
            let identities: Vec<ContributionIdentity> = contributions
                .iter()
                .map(ContributionIdentity::from)
                .collect();
            let thread = {
                let mut store = host
                    .chat_store
                    .lock()
                    .map_err(|_| "chat store lock poisoned".to_string())?;
                store.complete_request_with_prompt_receipt_and_consumed_contributions(
                    &thread_id,
                    &request_id,
                    messages,
                    prompt_receipt.map(|mut receipt| {
                        receipt.context_block_digests = contribution_receipt
                            .iter()
                            .map(|item| item.digest.clone())
                            .collect();
                        receipt.attachment_refs = contribution_receipt
                            .iter()
                            .map(|item| format!("{}/{}", item.source_app_id, item.item_id))
                            .chain(attachment_receipt)
                            .collect();
                        receipt.recalls = recalls;
                        receipt.history = history_receipt;
                        receipt
                    }),
                    &identities,
                )?
            };
            crate::chat_threads::publish_chat_thread_change(
                &host,
                thread.resource_id.clone(),
                thread.revision,
                AppDataChangeKind::Completed,
            )
            .await;
            Ok(SendChatMessageResult { thread })
        }
        Err(error) => {
            let status = if was_cancelled(&error) {
                ChatMessageStatus::Cancelled
            } else {
                ChatMessageStatus::Failed
            };
            let tools_ran = match failed_run.clone() {
                Some(run_id) => with_kernel_blocking(host.kernel.clone(), move |kernel| {
                    Ok(tool_feedback(kernel.records(), run_id.as_str())
                        .iter()
                        .any(|message| message.status == Some(ChatMessageStatus::Completed)))
                })
                .await
                .unwrap_or(false),
                None => false,
            };
            let mut responses = vec![ChatMessage {
                attachments: vec![],
                imported: None,
                message_id: String::new(),
                role: ChatMessageRole::Assistant,
                status: Some(status),
                text: user_facing_chat_error(&error, tools_ran),
                reasoning: None,
                run_id: failed_run.map(|run_id| run_id.as_str().to_string()),
                artifact_ids: vec![],
                client_request_id: None,
                created_at: chrono::Utc::now().to_rfc3339(),
                completed_at: None,
            }];
            if let Ok(partial) = partial.lock() {
                keep_partial_reply(&mut responses, &partial);
            }
            let thread = {
                let mut store = host
                    .chat_store
                    .lock()
                    .map_err(|_| "chat store lock poisoned".to_string())?;
                store.complete_request(&thread_id, &request_id, responses)?
            };
            crate::chat_threads::publish_chat_thread_change(
                &host,
                thread.resource_id.clone(),
                thread.revision,
                AppDataChangeKind::Completed,
            )
            .await;
            Ok(SendChatMessageResult { thread })
        }
    }
}

#[derive(Default)]
struct PartialReply {
    text: String,
    reasoning: String,
}

impl PartialReply {
    fn record(&mut self, event: &ChatStreamEvent) {
        if event.kind == ChatStreamEventKind::LlmStreamStart {
            *self = Self::default();
        }
        if matches!(
            event.kind,
            ChatStreamEventKind::AppCall | ChatStreamEventKind::Summarizing
        ) {
            return;
        }
        self.text.push_str(&event.content);
        self.reasoning.push_str(&event.reasoning);
    }
}

/// A cancelled or failed turn keeps the text that had already arrived: it is
/// stored ahead of the explanation, with the same status.
fn keep_partial_reply(messages: &mut Vec<ChatMessage>, partial: &PartialReply) {
    if partial.text.trim().is_empty() {
        return;
    }
    let Some(index) = messages.iter().rposition(|message| {
        message.role == ChatMessageRole::Assistant
            && matches!(
                message.status,
                Some(ChatMessageStatus::Cancelled | ChatMessageStatus::Failed)
            )
            && message.text != partial.text
    }) else {
        return;
    };
    let mut shown = messages[index].clone();
    shown.text = partial.text.clone();
    shown.reasoning = Some(partial.reasoning.clone()).filter(|text| !text.is_empty());
    shown.artifact_ids = vec![];
    messages[index].text = format!(
        "{} {}",
        chat_app::INCOMPLETE_REPLY_PREFIX,
        messages[index].text
    );
    messages.insert(index, shown);
}

pub(crate) fn authorize_injected_contexts(
    kernel: &app_host_kernel::kernel::Kernel,
    thread_resource_id: &str,
    contexts: Vec<ChatInjectedContext>,
) -> Result<Vec<AuthorizedChatInjectedContext>, String> {
    let capability = CapabilityRef {
        provider: chat_app::chat_app_id(),
        capability: CapabilityName::new(chat_app::CHAT_INJECT_USER_CONTEXT),
    };
    let requested_scope = DataScope::Resources {
        resource_ids: vec![ResourceId::new(thread_resource_id)],
    };
    let mut authorized = Vec::new();
    for context in contexts {
        let digest = format!("{:x}", sha2::Sha256::digest(context.content.as_bytes()));
        if digest != context.content_digest {
            return Err(format!(
                "stored injected context digest mismatch for {}/{}",
                context.source_app_id, context.item_id
            ));
        }
        let source = AppId::new(context.source_app_id.clone());
        let Ok(installed) = kernel.installed_app(&source) else {
            continue;
        };
        if installed.content_hash != context.source_app_content_hash {
            continue;
        }
        let source_run_id = RunId::new(context.source_run_id.clone());
        let Ok(run) = kernel.run_view(&source_run_id) else {
            continue;
        };
        if run.initiating_app() != &source
            || run.terminal_state != Some(RunTerminalState::Completed)
        {
            continue;
        }
        let Some((grant_id, invocation_scope)) = run.invocations.iter().find_map(|invocation| {
            if let InvocationRecord::Completed {
                capability: invoked,
                grant_id,
                data_scope,
            } = invocation
            {
                (invoked == &capability).then_some((grant_id, data_scope))
            } else {
                None
            }
        }) else {
            continue;
        };
        if !invocation_scope.covers(&requested_scope) {
            continue;
        }
        let grant_is_active = kernel
            .grant_statuses_for(&source)
            .into_iter()
            .any(|status| {
                status.grant.grant_id == *grant_id
                    && status.status == GrantStatus::Active
                    && status.grant.scope.covers(&capability)
                    && status.grant.data_scope.covers(&requested_scope)
            });
        if !grant_is_active {
            continue;
        }
        authorized.push(AuthorizedChatInjectedContext {
            context,
            source_app_name: installed.manifest.display_name.clone(),
            grant_id: grant_id.to_string(),
        });
    }
    Ok(authorized)
}

async fn execute_chat_session(
    host: Arc<ChatHost>,
    on_event: Arc<dyn Fn(ChatStreamEvent) + Send + Sync>,
    cancelled: Arc<AtomicBool>,
    thread_id: String,
    session: chat_app::ChatSession,
    failed_run: &mut Option<app_host_kernel::ids::RunId>,
) -> Result<(Vec<ChatMessage>, Option<ChatCompositionReceipt>), String> {
    let prompt_receipt = prompt_receipt(&session);
    let images = session.images();
    let mut prompt_was_sent = false;
    let session = Arc::new(Mutex::new(session));
    let parent_run_id = session
        .lock()
        .map_err(|_| "chat session lock poisoned".to_string())?
        .parent_run_id()
        .clone();
    *failed_run = Some(parent_run_id.clone());
    let status_message = session
        .lock()
        .map_err(|_| "chat session lock poisoned".to_string())?
        .status_message();

    host.chat_operations
        .track(&thread_id, parent_run_id.clone());
    host.usage.link_thread(parent_run_id.as_str(), &thread_id);

    let mut reply = None;
    let mut failure = None;
    loop {
        if cancelled.load(Ordering::Acquire) {
            failure = Some("chat request cancelled".into());
            break;
        }
        let step = with_kernel_blocking(host.kernel.clone(), {
            let session = session.clone();
            move |kernel| {
                session
                    .lock()
                    .map_err(|_| "chat session lock poisoned".to_string())?
                    .prepare_next(kernel)
            }
        })
        .await;

        let step = match step {
            Err(error) => {
                failure = Some(error);
                break;
            }
            Ok(step) => step,
        };

        match step {
            chat_app::ChatStep::Complete(completed) => {
                reply = Some(completed);
                break;
            }
            chat_app::ChatStep::Continue => continue,
            chat_app::ChatStep::Execute(mut invocation) => {
                let uses_system_prompt = invocation.uses_system_prompt();
                let child_run_id = invocation.child_run_id.clone();
                host.chat_operations.track(&thread_id, child_run_id.clone());

                if cancelled.load(Ordering::Acquire) {
                    let cleanup = with_kernel_blocking(host.kernel.clone(), move |kernel| {
                        if let Some(token) = invocation.prepared.take() {
                            kernel
                                .abort_prepared_invocation(token)
                                .map_err(|error| error.to_string())?;
                        }
                        kernel
                            .end_run(
                                &invocation.child_run_id,
                                app_host_kernel::primitives::run::RunTerminalState::Cancelled,
                            )
                            .map_err(|error| error.to_string())
                    })
                    .await;
                    failure = Some(match cleanup {
                        Ok(()) => "chat request cancelled".into(),
                        Err(error) => format!("chat request cancelled; cleanup failed: {error}"),
                    });
                    break;
                }

                let _chat_tool_context = if invocation.is_agent_run() {
                    match host.kernel_invoker.bind_chat_thread(
                        &child_run_id,
                        &thread_id,
                        images.clone(),
                    ) {
                        Ok(binding) => Some(binding),
                        Err(error) => {
                            // The invocation is already prepared. Dropping it
                            // here would leak the kernel-side reservation for
                            // a run we are about to fail, so release it the
                            // same way the cancellation branch above does.
                            let abort = with_kernel_blocking(host.kernel.clone(), move |kernel| {
                                let mut invocation = invocation;
                                if let Some(token) = invocation.prepared.take() {
                                    kernel
                                        .abort_prepared_invocation(token)
                                        .map_err(|error| error.to_string())?;
                                }
                                Ok::<(), String>(())
                            })
                            .await;
                            let mut message =
                                fail_child_run(host.clone(), child_run_id.clone(), error).await;
                            if let Err(abort_error) = abort {
                                message = format!(
                                    "{message}; releasing the prepared invocation failed: \
                                     {abort_error}"
                                );
                            }
                            failure = Some(message);
                            break;
                        }
                    }
                } else {
                    None
                };

                let kernel = host.kernel.clone();
                let token = invocation
                    .prepared
                    .take()
                    .expect("chat invocation token is present");
                if let Some(app_id) = invocation.tool_provider() {
                    on_event(ChatStreamEvent {
                        kind: ChatStreamEventKind::AppCall,
                        content: app_id.to_string(),
                        reasoning: String::new(),
                    });
                }
                let on_event = Arc::clone(&on_event);
                let progress = app_host_kernel::ProgressReporter::new(move |value| {
                    let Some(Ok(kind)) = value
                        .get("kind")
                        .map(<ChatStreamEventKind as serde::Deserialize>::deserialize)
                    else {
                        return;
                    };
                    on_event(ChatStreamEvent {
                        kind,
                        content: value
                            .get("content")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        reasoning: value
                            .get("reasoning")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    });
                });
                let outcome = tauri::async_runtime::spawn_blocking(move || {
                    crate::invocation_executor::execute(
                        &kernel,
                        &child_run_id,
                        Ok(app_host_kernel::PrepareInvocation::Prepared(token)),
                        app_host_kernel::primitives::run::RunTerminalState::Failed,
                        |authorized| authorized.execute_with_progress(progress),
                    )
                    .map_err(crate::invocation_executor::Failure::message)
                })
                .await
                .map_err(|error| {
                    format!("chat invocation task failed; check the Run before retrying: {error}")
                })
                .and_then(|result| result);
                let finalized = outcome.and_then(|outcome| {
                    let reply = session
                        .lock()
                        .map_err(|_| "chat session lock poisoned".to_string())?
                        .accept_result(*invocation, outcome.result)?;
                    if outcome.dispatched && uses_system_prompt {
                        prompt_was_sent = true;
                    }
                    Ok(reply)
                });
                match finalized {
                    Ok(Some(completed)) => {
                        reply = Some(completed);
                        break;
                    }
                    Ok(None) => continue,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
        }
    }

    // The session can be marked failed without a `failure` string (e.g. a
    // finalize that produced an apology reply), so fold that into the run's
    // terminal state; the rest of the teardown is shared with the early-return
    // paths above.
    let session_failed = session
        .lock()
        .map(|session| session.failed())
        .unwrap_or(true);
    let rejected = session
        .lock()
        .map(|mut session| session.take_rejected_tool_calls())
        .unwrap_or_default();
    let mut messages = finish_chat_session(
        host,
        parent_run_id,
        cancelled,
        failure.is_some() || session_failed,
        failure,
        reply,
        status_message,
    )
    .await?;
    // Ahead of the reply, with the other tool notes.
    let reply_at = messages.len().saturating_sub(1);
    messages.splice(reply_at..reply_at, rejected);
    Ok((messages, prompt_was_sent.then_some(prompt_receipt)))
}

fn prompt_receipt(session: &chat_app::ChatSession) -> ChatCompositionReceipt {
    let preview = session.prompt_preview();
    ChatCompositionReceipt {
        system_prompt_digest: preview.digest.clone(),
        assistant_profile_ref: session.assistant_profile_ref(),
        assistant_profile_digest: session.assistant_profile_digest(),
        enabled_skill_digests: session.enabled_skill_digests(),
        context_block_digests: vec![],
        attachment_refs: vec![],
        available_capability_refs: session.available_capability_refs(),
        provider_profile_ref: session.provider_profile_ref(),
        model_profile: session.model_profile_receipt(),
        agent_engine_ref: session.agent_engine_ref(),
        agent_engine_version: session.agent_engine_version(),
        agent_engine_features: session.agent_engine_features(),
        assistant_capability_refs: session.assistant_capability_refs(),
        created_at: String::new(),
        system_prompt: preview.system_prompt.clone(),
        layers: preview
            .layers
            .iter()
            .filter(|layer| layer.included)
            .map(|layer| ChatPromptReceiptLayer {
                id: layer.id.clone(),
                kind: serde_json::to_value(&layer.kind)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_string))
                    .unwrap_or_else(|| "unknown".into()),
                title: layer.title.clone(),
                source: layer.source.clone(),
                content: layer.content.clone(),
            })
            .collect(),
        injected_context: session.injected_context_receipt(),
        recalls: vec![],
        history: None,
    }
}

fn receipt_for_contributions(
    contributions: &[ChatContribution],
) -> Result<Vec<ChatContribution>, String> {
    for contribution in contributions {
        if contribution.completeness == crate::chat_store::ChatContributionCompleteness::Unavailable
        {
            return Err(format!(
                "{} / {} is unavailable",
                contribution.source_app_id, contribution.item_id
            ));
        }
        if contribution.kind == crate::chat_store::ChatContributionKind::ResourceRef {
            let body = contribution.body.as_object().ok_or_else(|| {
                format!(
                    "{} / {} has invalid resource contribution body",
                    contribution.source_app_id, contribution.item_id
                )
            })?;
            if body
                .get("resource_id")
                .and_then(serde_json::Value::as_str)
                .is_none()
            {
                return Err(format!(
                    "{} / {} needs a resolvable resource reference",
                    contribution.source_app_id, contribution.item_id
                ));
            }
        }
    }
    Ok(contributions.to_vec())
}

// Close out a chat parent run and build its assistant messages. `failed` sets
// the run's terminal state and may be true even when `failure` is None — a run
// can end Failed while still returning a reply (e.g. an internal build error
// that produced an apology). `failure: Some(_)` means no reply is returned.
async fn finish_chat_session(
    host: Arc<ChatHost>,
    parent_run_id: app_host_kernel::ids::RunId,
    cancelled: Arc<AtomicBool>,
    failed: bool,
    failure: Option<String>,
    reply: Option<chat_app::ChatReply>,
    status_message: Option<ChatMessage>,
) -> Result<Vec<ChatMessage>, String> {
    let end_result = with_kernel_blocking(host.kernel.clone(), {
        let parent_run_id = parent_run_id.clone();
        move |kernel| {
            let terminal_state = if cancelled.load(Ordering::Acquire) {
                app_host_kernel::primitives::run::RunTerminalState::Cancelled
            } else if failed {
                app_host_kernel::primitives::run::RunTerminalState::Failed
            } else {
                app_host_kernel::primitives::run::RunTerminalState::Completed
            };
            kernel
                .end_run(&parent_run_id, terminal_state)
                .map_err(|error| error.to_string())?;
            Ok(kernel.records().to_vec())
        }
    })
    .await;
    match (reply, failure, end_result) {
        (Some(reply), None, Ok(records)) => {
            Ok(build_assistant_messages(&records, reply, status_message))
        }
        (_, Some(error), _) => Err(error),
        (_, _, Err(error)) => Err(error),
        _ => Err("chat session ended without a reply".into()),
    }
}

async fn fail_child_run(
    host: Arc<ChatHost>,
    run_id: app_host_kernel::ids::RunId,
    error: String,
) -> String {
    match with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .end_run(
                &run_id,
                app_host_kernel::primitives::run::RunTerminalState::Failed,
            )
            .map_err(|value| value.to_string())
    })
    .await
    {
        Ok(()) => error,
        Err(end_error) => format!("{error}; failed to close child run: {end_error}"),
    }
}

pub(crate) fn build_assistant_messages(
    records: &[LedgerRecord],
    reply: chat_app::ChatReply,
    status_message: Option<ChatMessage>,
) -> Vec<ChatMessage> {
    let run_id = reply
        .run_id
        .as_ref()
        .map(|run_id| run_id.as_str().to_string());
    let status = derive_run_status(records, run_id.as_deref());
    let truncated = reply.truncated;
    let assistant = ChatMessage {
        attachments: vec![],
        imported: None,
        message_id: String::new(),
        role: ChatMessageRole::Assistant,
        status: Some(status),
        text: reply.text,
        reasoning: reply.reasoning,
        run_id: run_id.clone(),
        artifact_ids: reply
            .artifacts
            .iter()
            .map(|artifact| artifact.artifact_id.as_str().to_string())
            .collect(),
        client_request_id: None,
        created_at: chrono::Utc::now().to_rfc3339(),
        completed_at: None,
    };
    // Chronological order: an optional permission/status note, then the tool
    // activity that ran during the turn, then the assistant's final reply,
    // followed by a system notice if the reply was cut off by a length limit.
    // (Previously the tool feedback was appended after the reply, inverting the
    // narrative it exists to convey.)
    let mut messages = Vec::new();
    if let Some(status_message) = status_message {
        messages.push(status_message);
    }
    if let Some(run_id) = run_id.as_deref() {
        messages.extend(tool_feedback(records, run_id));
    }
    messages.push(assistant);
    if truncated {
        messages.push(ChatMessage {
            attachments: vec![],
            imported: None,
            message_id: String::new(),
            role: ChatMessageRole::System,
            status: Some(ChatMessageStatus::Completed),
            text: "This reply was cut off because the model reached its context or output length limit."
                .into(),
            reasoning: None,
            run_id,
            artifact_ids: vec![],
            client_request_id: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            completed_at: None,
        });
    }
    messages
}

pub(crate) fn capability_label(
    capability: &app_host_kernel::primitives::capability::CapabilityRef,
) -> String {
    format!(
        "{} / {}",
        capability.provider.as_str(),
        capability.capability.as_str()
    )
}

fn tool_completed_message(
    capability: &app_host_kernel::primitives::capability::CapabilityRef,
    artifact_count: usize,
) -> String {
    let label = capability_label(capability);
    match artifact_count {
        0 => format!("Used {label}."),
        1 => format!("Used {label} and produced 1 artifact."),
        count => format!("Used {label} and produced {count} artifacts."),
    }
}

fn derive_run_status(records: &[LedgerRecord], run_id: Option<&str>) -> ChatMessageStatus {
    let Some(run_id) = run_id else {
        return ChatMessageStatus::Completed;
    };
    let mut status = ChatMessageStatus::Completed;
    for record in records {
        if record.event.run_id().as_str() != run_id {
            continue;
        }
        match &record.event {
            LedgerEvent::InvocationRefused { .. }
            | LedgerEvent::ApprovalDenied { .. }
            | LedgerEvent::ApprovalExpired { .. } => {
                return ChatMessageStatus::Failed;
            }
            LedgerEvent::CapabilityFailed { .. }
            | LedgerEvent::RunEnded {
                terminal_state: app_host_kernel::primitives::run::RunTerminalState::Failed,
                ..
            } => status = ChatMessageStatus::Failed,
            LedgerEvent::RunEnded {
                terminal_state: app_host_kernel::primitives::run::RunTerminalState::Cancelled,
                ..
            } => status = ChatMessageStatus::Cancelled,
            _ => {}
        }
    }
    status
}

pub(crate) fn tool_feedback(records: &[LedgerRecord], root_run_id: &str) -> Vec<ChatMessage> {
    let run_ids = descendant_run_ids(records, root_run_id);
    let holder = records
        .iter()
        .find_map(|record| match &record.event {
            LedgerEvent::RunStarted {
                run_id, initiator, ..
            } if run_id.as_str() == root_run_id => Some(initiator.app_id().clone()),
            _ => None,
        })
        .unwrap_or_else(chat_app::chat_app_id);
    let mut artifact_counts = std::collections::BTreeMap::<String, usize>::new();
    for record in records {
        if !run_ids.contains(record.event.run_id().as_str()) {
            continue;
        }
        if let LedgerEvent::ArtifactProduced { .. } = &record.event {
            *artifact_counts
                .entry(record.event.run_id().as_str().to_string())
                .or_default() += 1;
        }
    }
    let mut messages = vec![];
    for record in records {
        if !run_ids.contains(record.event.run_id().as_str()) {
            continue;
        }
        match &record.event {
            LedgerEvent::CapabilityCompleted { capability, .. }
                if is_model_visible_tool(capability) =>
            {
                messages.push(ChatMessage {
                    attachments: vec![],
                    imported: None,
                    message_id: String::new(),
                    role: ChatMessageRole::ToolStatus,
                    reasoning: None,
                    status: Some(ChatMessageStatus::Completed),
                    text: tool_completed_message(
                        capability,
                        artifact_counts
                            .get(record.event.run_id().as_str())
                            .copied()
                            .unwrap_or_default(),
                    ),
                    run_id: Some(record.event.run_id().as_str().to_string()),
                    artifact_ids: vec![],
                    client_request_id: None,
                    created_at: chrono::Utc::now().to_rfc3339(),
                    completed_at: None,
                })
            }
            LedgerEvent::InvocationRefused {
                capability,
                reason,
                data_scope,
                ..
            } if is_model_visible_tool(capability) => messages.push(ChatMessage {
                attachments: vec![],
                imported: None,
                message_id: String::new(),
                role: ChatMessageRole::ToolStatus,
                reasoning: None,
                status: Some(ChatMessageStatus::Failed),
                text: tool_refusal_message(
                    &holder,
                    capability,
                    match reason {
                        DenialReason::NoGrant => RefusalReason::NoGrant,
                        DenialReason::Expired => RefusalReason::GrantExpired,
                        DenialReason::Revoked => RefusalReason::GrantRevoked,
                        DenialReason::DataEgressBlocked => RefusalReason::DataEgressBlocked,
                    },
                    data_scope,
                ),
                run_id: Some(record.event.run_id().as_str().to_string()),
                artifact_ids: vec![],
                client_request_id: None,
                created_at: chrono::Utc::now().to_rfc3339(),
                completed_at: None,
            }),
            LedgerEvent::ApprovalDenied {
                capability,
                data_scope,
                ..
            } if is_model_visible_tool(capability) => messages.push(ChatMessage {
                attachments: vec![],
                imported: None,
                message_id: String::new(),
                role: ChatMessageRole::ToolStatus,
                reasoning: None,
                status: Some(ChatMessageStatus::Failed),
                text: tool_refusal_message(
                    &holder,
                    capability,
                    RefusalReason::ApprovalDenied,
                    data_scope,
                ),
                run_id: Some(record.event.run_id().as_str().to_string()),
                artifact_ids: vec![],
                client_request_id: None,
                created_at: chrono::Utc::now().to_rfc3339(),
                completed_at: None,
            }),
            LedgerEvent::CapabilityFailed {
                capability, error, ..
            } if is_model_visible_tool(capability) => messages.push(ChatMessage {
                attachments: vec![],
                imported: None,
                message_id: String::new(),
                role: ChatMessageRole::ToolStatus,
                reasoning: None,
                status: Some(ChatMessageStatus::Failed),
                text: format!("{} failed: {error}", capability_label(capability)),
                run_id: Some(record.event.run_id().as_str().to_string()),
                artifact_ids: vec![],
                client_request_id: None,
                created_at: chrono::Utc::now().to_rfc3339(),
                completed_at: None,
            }),
            _ => {}
        }
    }
    messages
}

fn is_model_visible_tool(
    capability: &app_host_kernel::primitives::capability::CapabilityRef,
) -> bool {
    capability.provider != AppId::new("llm-provider")
        && capability.capability != app_host_kernel::ids::CapabilityName::new("agent.run")
        // An approved native action is a permission, not a tool result.
        && !crate::agent_account::is_reserved(capability.capability.as_str())
}

pub(crate) fn tool_refusal_message(
    holder: &AppId,
    capability: &app_host_kernel::primitives::capability::CapabilityRef,
    reason: RefusalReason,
    data_scope: &DataScope,
) -> String {
    let capability_name = format!(
        "{}/{}",
        capability.provider.as_str(),
        capability.capability.as_str()
    );
    // Name the principal that lacks the grant: granting it to Chat instead
    // would not help a named identity and would widen Chat's authority.
    let (subject, object) = if holder == &chat_app::chat_app_id() {
        ("Chat", "Chat")
    } else {
        ("This identity", "this identity")
    };
    match (reason, data_scope) {
        (RefusalReason::DataEgressBlocked, _) => format!("Local-only data cannot be shared through {capability_name}."),
        (
            RefusalReason::NoGrant | RefusalReason::GrantRevoked,
            DataScope::Resources { .. },
        ) if capability.provider == crate::file_resources::file_broker_app_id() => format!(
            "{subject} cannot access the requested file resource with {capability_name}. Add or review the resource in Settings -> File resources, then grant {object} this operation."
        ),
        (
            RefusalReason::NoGrant | RefusalReason::GrantRevoked,
            DataScope::Resources { .. },
        ) => format!(
            "{subject} has no active permission that covers {capability_name} for the requested resource. Review its resource access in Settings -> Permissions."
        ),
        (RefusalReason::NoGrant, DataScope::None)
            if capability.provider == crate::llm_provider::llm_provider_app_id() =>
        {
            "No model is set up for Chat. Add a provider and choose it under Settings -> Model providers.".into()
        }
        (RefusalReason::NoGrant, _) => format!(
            "{subject} has no active permission for {capability_name}. Open Settings -> Permissions to review grants."
        ),
        (RefusalReason::GrantRevoked, _) => format!(
            "{subject}'s permission for {capability_name} was revoked. Open Settings -> Permissions to grant it again."
        ),
        (RefusalReason::GrantExpired, _) => format!(
            "{capability_name} is no longer permitted because its grant expired. Open Settings -> Permissions to review grants."
        ),
        (RefusalReason::ApprovalDenied, _) => format!(
            "You declined approval for {capability_name}. No action was performed."
        ),
        (RefusalReason::ApprovalExpired, _) => format!(
            "The approval request for {capability_name} expired. No action was performed."
        ),
        (RefusalReason::Cancelled, _) => "Request cancelled.".into(),
    }
}

fn descendant_run_ids(records: &[LedgerRecord], root_run_id: &str) -> BTreeSet<String> {
    let mut run_ids = BTreeSet::from([root_run_id.to_string()]);
    let mut changed = true;
    while changed {
        changed = false;
        for record in records {
            let LedgerEvent::RunStarted {
                run_id,
                initiator: app_host_kernel::primitives::run::Initiator::Run { parent_run_id, .. },
                ..
            } = &record.event
            else {
                continue;
            };
            if run_ids.contains(parent_run_id.as_str())
                && run_ids.insert(run_id.as_str().to_string())
            {
                changed = true;
            }
        }
    }
    run_ids
}

fn provider_failure_code(error: &str) -> Option<&str> {
    let (_, failure) = error.split_once("LLM call failed: ")?;
    let (code, _) = failure.split_once(": ")?;
    code.starts_with("provider_").then_some(code)
}

/// Text after a provider code is the provider's own wording and decides
/// nothing: "your subscription was cancelled" is not the owner's Cancel.
fn was_cancelled(error: &str) -> bool {
    provider_failure_code(error).is_none() && error.contains("cancelled")
}

/// One sentence per cause the provider worker can name. The code is the
/// worker's own, never read from the provider's wording.
fn provider_failure_sentence(error: &str) -> &'static str {
    match provider_failure_code(error).unwrap_or_default() {
        "provider_auth" => "The model provider refused the API key or sign-in. Check it in Settings -> Model providers.",
        "provider_rate_limit" => "The model provider is limiting requests (rate limit or quota). Wait before sending again, or check your plan with the provider.",
        "provider_server" => "The model provider had an internal error. Try again later.",
        crate::chat_attachments::MODEL_WITHOUT_IMAGES => crate::chat_attachments::MODEL_WITHOUT_IMAGES_SENTENCE,
        "provider_context_overflow" => "This request is longer than the model accepts. Under Model context, choose fewer earlier messages or a summary, shorten your message, or use a model that takes more.",
        "provider_rejected" => "The model provider rejected the request. Check the model and address in Settings -> Model providers.",
        "provider_redirect" => "The provider address redirects elsewhere, which Kestral does not follow. Enter the final address in Settings -> Model providers.",
        "provider_unreachable" => "Kestral could not reach the model provider. Check the address in Settings -> Model providers and that the server is running.",
        "provider_disconnected" => "The connection to the model provider dropped before the reply was complete. Send the message again.",
        "provider_not_api" => "The provider address answered, but not like a model API. Check the address in Settings -> Model providers.",
        "provider_invalid_response" => "The model provider sent data Kestral could not read. Check that the provider type matches the server.",
        _ => "The selected model provider could not complete the request. Check its settings in Settings -> Model providers.",
    }
}

fn user_facing_chat_error(error: &str, tools_ran: bool) -> String {
    let history = if tools_ran {
        " Completed tool calls remain in the run history."
    } else {
        ""
    };
    // The executor's post-dispatch recording failure outranks every other
    // cause: the call may have had effects that no Run records.
    if error.contains("may have executed, but recording failed") {
        return "A model or tool call may have run, but Kestral could not record it. Restart Kestral and check System before retrying.".into();
    }
    if error.contains(crate::usage::USED_UP) {
        return format!("The budget for this model provider is used up, so Kestral did not ask the model. Open Settings -> Usage to allow more or change the budget.{history}");
    }
    if provider_failure_code(error).is_some() {
        return format!("{}{history}", provider_failure_sentence(error));
    }
    if was_cancelled(error) {
        return "You cancelled this request. Work that completed before cancellation remains in the run history.".into();
    }
    if error.contains(crate::llm_provider::NO_PROVIDER_CONFIGURED_ERROR) {
        return "I can't generate a model response because no model provider is configured. Use Configure model provider below or open Settings -> Model providers, then add a profile and select it as the default for Chat.".into();
    }
    if error.contains("chat has no available execution path") {
        return "Chat has no available model execution path. Configure a model provider or restore Chat's model or agent permission in Settings -> Permissions.".into();
    }
    if error.contains("pi-ai worker response timed out") {
        return format!(
            "The model provider did not respond within {} seconds.{history}",
            crate::llm_client::RESPONSE_TIMEOUT.as_secs()
        );
    }
    if error.contains("deadline") || error.contains("timed out") {
        return format!("The request timed out before Chat could finish.{history}");
    }
    if error.contains("kernel busy") {
        return "The host is waiting on another trusted decision. Finish that prompt and try again.".into();
    }
    if error.contains("LLM call refused: ApprovalDenied") {
        return format!("You did not allow the model request, so there is no reply.{history}");
    }
    if error.contains("LLM call refused: ApprovalExpired") {
        return format!("The model request waited too long for your approval. Send the message again to decide.{history}");
    }
    if error.contains("LLM call refused:") {
        return "Chat's model permission is no longer available. Open Settings -> Permissions to review it, then try again.".into();
    }
    if error.contains("LLM call failed:") {
        return format!("{}{history}", provider_failure_sentence(error));
    }
    "The request failed before Chat could finish. Open System for run and grant details.".into()
}

#[cfg(test)]
mod tests;
