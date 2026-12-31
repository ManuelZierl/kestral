//! Single-owner remote transport for the host command surface.
//!
//! Tauri remains the default transport. This module calls the same command
//! functions with the same `Host` instance; it does not put localhost HTTP in
//! the desktop path or duplicate application logic.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, InstallApprovalDecision, InstallApprovalPrompt,
    TrustedChrome,
};
use axum::body::{to_bytes, Body, HttpBody};
use axum::extract::State;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
    ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONNECTION, CONTENT_TYPE, COOKIE, ORIGIN,
    SET_COOKIE, VARY,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::Router;
use chrono::Utc;
use futures_util::stream::{self, Stream};
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::approval_facts::ApprovalSources;
#[cfg(test)]
use crate::build_host;
use crate::chrome::{
    expiry, ChromeRequest, OAuthPublicEvent, PendingApprovals, Removal, ResolvedRequest,
    TrustedNoticeStore, CHROME_NOTICE_EVENT, CHROME_OAUTH_EVENT, CHROME_REQUEST_EVENT,
    CHROME_REQUEST_EXPIRED_EVENT, CHROME_REQUEST_RESOLVED_EVENT,
};
use crate::remote_auth::{AuthFailure, AuthenticationFinish, RegistrationFinish, RemoteOwnerAuth};
use crate::{host_paths::HostPaths, ChatStreamEvent, Host, HostState};

const DEFAULT_BIND: &str = "127.0.0.1:4310";
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;
const MAX_EVENTS: usize = 512;
const MAX_CONCURRENT_COMMANDS: usize = 6;
const HOST_STATE_CHANGED_EVENT: &str = "host-state:changed";

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
struct RemoteEvent {
    sequence: u64,
    event: String,
    payload: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
struct RemoteEventBatch {
    instance_id: String,
    oldest_sequence: u64,
    next_sequence: u64,
    events: Vec<RemoteEvent>,
}

#[derive(Clone, Serialize)]
#[serde(deny_unknown_fields)]
struct RemoteApprovalBatch {
    instance_id: String,
    requests: Vec<ChromeRequest>,
}

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
struct HostStateChanged {
    scopes: &'static [&'static str],
}

struct RemoteEventHub {
    instance_id: String,
    next_sequence: AtomicU64,
    events: Mutex<VecDeque<RemoteEvent>>,
    revision: tokio::sync::watch::Sender<u64>,
}

impl Default for RemoteEventHub {
    fn default() -> Self {
        Self {
            instance_id: Uuid::new_v4().to_string(),
            next_sequence: AtomicU64::new(0),
            events: Mutex::new(VecDeque::new()),
            revision: tokio::sync::watch::channel(0).0,
        }
    }
}

impl RemoteEventHub {
    fn publish<T: Serialize>(&self, event: &str, payload: &T) -> Result<(), String> {
        let payload = serde_json::to_value(payload)
            .map_err(|error| format!("serialize remote event failed: {error}"))?;
        let mut events = self
            .events
            .lock()
            .map_err(|_| "remote event queue lock poisoned".to_string())?;
        let record = RemoteEvent {
            sequence: self.next_sequence.fetch_add(1, Ordering::Relaxed),
            event: event.to_string(),
            payload,
        };
        events.push_back(record);
        while events.len() > MAX_EVENTS {
            let expendable = events
                .iter()
                .position(|event| event.event.starts_with("chat-stream:"));
            if let Some(index) = expendable {
                events.remove(index);
            } else {
                events.pop_front();
            }
        }
        drop(events);
        self.revision
            .send_replace(self.next_sequence.load(Ordering::Relaxed));
        Ok(())
    }

    /// A finished sign-in must not come back when a page replays events.
    fn publish_oauth(&self, event: &OAuthPublicEvent) -> Result<(), String> {
        if let Some(session_id) = event.ends() {
            self.forget_oauth_session(session_id)?;
        }
        self.publish(CHROME_OAUTH_EVENT, event)
    }

    fn forget_oauth_session(&self, session_id: &str) -> Result<(), String> {
        self.events
            .lock()
            .map_err(|_| "remote event queue lock poisoned".to_string())?
            .retain(|record| {
                record.event != CHROME_OAUTH_EVENT
                    || record.payload.get("session_id").and_then(Value::as_str) != Some(session_id)
            });
        Ok(())
    }

    fn since(&self, sequence: u64) -> Result<RemoteEventBatch, String> {
        self.events
            .lock()
            .map_err(|_| "remote event queue lock poisoned".to_string())
            .map(|events| {
                let next_sequence = self.next_sequence.load(Ordering::Relaxed);
                let oldest_sequence = events
                    .front()
                    .map(|event| event.sequence)
                    .unwrap_or(next_sequence);
                let events = events
                    .iter()
                    .filter(|event| event.sequence >= sequence)
                    .cloned()
                    .collect();
                RemoteEventBatch {
                    instance_id: self.instance_id.clone(),
                    oldest_sequence,
                    next_sequence,
                    events,
                }
            })
    }
}

fn event_stream(
    hub: Arc<RemoteEventHub>,
    after: u64,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let revision = hub.revision.subscribe();
    stream::unfold(
        (hub, revision, after, true, false),
        |(hub, mut revision, cursor, initial, terminal)| async move {
            if terminal {
                return None;
            }
            let batch = loop {
                match hub.since(cursor) {
                    Ok(batch)
                        if initial
                            || batch.next_sequence != cursor
                            || batch.oldest_sequence > cursor =>
                    {
                        break batch;
                    }
                    Ok(_) => {
                        if revision.changed().await.is_err() {
                            return None;
                        }
                    }
                    Err(error) => {
                        let event = Event::default().event("transport-error").data(error);
                        return Some((Ok(event), (hub, revision, cursor, false, true)));
                    }
                }
            };
            let next_cursor = batch.next_sequence;
            let event = Event::default()
                .id(next_cursor.to_string())
                .event("remote-events")
                .json_data(batch)
                .expect("remote event batch serializes");
            Some((Ok(event), (hub, revision, next_cursor, false, false)))
        },
    )
}

fn publish_removal(events: &RemoteEventHub, request_id: u64, removal: Removal) {
    let _ = match removal {
        Removal::Expired => events.publish(CHROME_REQUEST_EXPIRED_EVENT, &request_id),
        Removal::Answered { approved } => events.publish(
            CHROME_REQUEST_RESOLVED_EVENT,
            &ResolvedRequest {
                request_id,
                approved,
            },
        ),
    };
}

struct RemoteChrome {
    sources: Arc<ApprovalSources>,
    pending: Arc<PendingApprovals>,
    notices: Arc<Mutex<TrustedNoticeStore>>,
    events: Arc<RemoteEventHub>,
    next_request_id: AtomicU64,
}

impl RemoteChrome {
    fn ask(&self, request_id: u64, request: ChromeRequest) -> ApprovalDecision {
        let events = self.events.clone();
        self.pending.wait_for_decision(
            request_id,
            request.clone(),
            // The pending-approvals endpoint is the authoritative source for
            // the full prompt. The replay ring carries only a wake-up id so
            // validated invocation input is not retained after resolution and
            // an old event cannot resurrect a stale approval dialog.
            || {
                self.events
                    .publish(CHROME_REQUEST_EVENT, &request_id)
                    .is_ok()
            },
            move |removal| publish_removal(&events, request_id, removal),
        )
    }
}

impl TrustedChrome for RemoteChrome {
    fn confirm_grant(&self, prompt: GrantIssuancePrompt) -> ApprovalDecision {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.ask(
            request_id,
            ChromeRequest::GrantIssuance {
                request_id,
                expires_at: expiry(),
                prompt,
            },
        )
    }

    fn approve_capability(&self, mut prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        let input = std::mem::take(&mut prompt.input);
        let facts = self.sources.describe(&prompt.capability, &input);
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.ask(
            request_id,
            ChromeRequest::CapabilityApproval {
                request_id,
                expires_at: expiry(),
                prompt,
                facts: Box::new(facts),
                input: Arc::new(input),
            },
        )
    }

    fn show_notice(&self, notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        let record = self
            .notices
            .lock()
            .expect("trusted notice store lock poisoned")
            .record(notice)
            .map_err(|error| ChromeNoticeError::Persistence {
                message: error.to_string(),
            })?;
        self.events
            .publish(CHROME_NOTICE_EVENT, &record)
            .map_err(|error| ChromeNoticeError::Delivery {
                message: error.to_string(),
            })
    }

    fn confirm_event_subscriptions(&self, prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.ask(
            request_id,
            ChromeRequest::EventSubscription {
                request_id,
                expires_at: expiry(),
                prompt,
            },
        )
    }

    fn confirm_install(&self, prompt: InstallApprovalPrompt) -> InstallApprovalDecision {
        if prompt.event.is_none() && prompt.grants.is_empty() {
            return InstallApprovalDecision {
                event_decision: None,
                grant_decisions: Vec::new(),
            };
        }
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let denied = InstallApprovalDecision {
            event_decision: prompt.event.as_ref().map(|_| ApprovalDecision::Denied),
            grant_decisions: vec![ApprovalDecision::Denied; prompt.grants.len()],
        };
        let request = ChromeRequest::InstallApproval {
            request_id,
            expires_at: expiry(),
            prompt,
        };
        let events = self.events.clone();
        self.pending.wait_for_install_decision(
            request_id,
            request.clone(),
            denied,
            || {
                self.events
                    .publish(CHROME_REQUEST_EVENT, &request_id)
                    .is_ok()
            },
            move |removal| publish_removal(&events, request_id, removal),
        )
    }
}

fn argument<T: DeserializeOwned>(arguments: &Map<String, Value>, name: &str) -> Result<T, String> {
    let value = arguments
        .get(name)
        .cloned()
        .ok_or_else(|| format!("missing command argument '{name}'"))?;
    serde_json::from_value(value)
        .map_err(|error| format!("invalid command argument '{name}': {error}"))
}

fn optional_argument<T: DeserializeOwned>(
    arguments: &Map<String, Value>,
    name: &str,
) -> Result<Option<T>, String> {
    let Some(value) = arguments.get(name) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|error| format!("invalid command argument '{name}': {error}"))
}

use crate::command_error::CommandErrorCode;
use crate::CommandError;

fn output<T: Serialize>(value: T) -> Result<Value, CommandError> {
    serde_json::to_value(value)
        .map_err(|error| format!("serialize command result failed: {error}").into())
}

/// Route a remote command to the same command function the Tauri IPC layer
/// calls. Every arm here must correspond to an entry in the
/// `tauri::generate_handler!` list in `lib.rs::run()`; a command registered
/// there but missing here works in the desktop build and returns
/// `"unknown host command"` only in backend-only mode. The
/// `dispatch_covers_every_tauri_command` test enforces that parity so the
/// drift is caught at `cargo test`, not at runtime.
async fn dispatch(
    host: &Arc<Host>,
    events: &Arc<RemoteEventHub>,
    command: &str,
    arguments: Map<String, Value>,
) -> Result<Value, CommandError> {
    macro_rules! state {
        () => {
            HostState::direct(host)
        };
    }
    macro_rules! done {
        ($result:expr) => {
            output($result?)
        };
    }

    match command {
        "bootstrap_startup_apps" => done!(crate::bootstrap_startup_apps(state!()).await),
        "list_routines" => done!(crate::list_routines(state!()).await),
        "create_routine" => {
            done!(crate::create_routine(state!(), argument(&arguments, "request")?).await)
        }
        "update_routine" => done!(
            crate::update_routine(
                state!(),
                argument(&arguments, "id")?,
                argument(&arguments, "request")?
            )
            .await
        ),
        "delete_routine" => {
            done!(crate::delete_routine(state!(), argument(&arguments, "id")?).await)
        }
        "preview_routine" => {
            done!(crate::preview_routine(state!(), argument(&arguments, "request")?).await)
        }
        "set_routine_paused" => done!(
            crate::set_routine_paused(
                state!(),
                argument(&arguments, "id")?,
                argument(&arguments, "paused")?
            )
            .await
        ),
        "test_routine" => done!(crate::test_routine(state!(), argument(&arguments, "id")?).await),
        "list_notice_channels" => done!(crate::list_notice_channels(state!()).await),
        "send_test_notice" => {
            done!(crate::send_test_notice(state!(), argument(&arguments, "appId")?).await)
        }
        "get_push_status" => {
            done!(crate::get_push_status(state!(), argument(&arguments, "appId")?).await)
        }
        "add_push_device" => done!(
            crate::add_push_device(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "name")?,
                argument(&arguments, "subscription")?,
            )
            .await
        ),
        "remove_push_device" => done!(
            crate::remove_push_device(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "id")?,
            )
            .await
        ),
        "list_routine_approvals" => done!(crate::list_routine_approvals(state!()).await),
        "resolve_routine_approval" => done!(
            crate::resolve_routine_approval(
                state!(),
                argument(&arguments, "runId")?,
                argument(&arguments, "approved")?
            )
            .await
        ),
        "attach_chat_artifact" => {
            done!(
                crate::attach_chat_artifact(
                    state!(),
                    argument(&arguments, "threadId")?,
                    argument(&arguments, "artifactId")?,
                    argument(&arguments, "title")?
                )
                .await
            )
        }
        "list_chat_threads" => done!(crate::list_chat_threads(state!())),
        "put_chat_import_part" => {
            done!(crate::put_chat_import_part(
                state!(),
                argument(&arguments, "part")?
            ))
        }
        "finish_chat_import" => {
            done!(crate::finish_chat_import(state!(), argument(&arguments, "request")?).await)
        }
        "list_chat_imports" => done!(crate::list_chat_imports(state!())),
        "undo_chat_import" => {
            done!(crate::undo_chat_import(state!(), argument(&arguments, "importId")?).await)
        }
        "search_chats" => {
            done!(crate::search_chats(state!(), argument(&arguments, "search")?).await)
        }
        "get_chat_thread" => done!(crate::get_chat_thread(
            state!(),
            argument(&arguments, "threadId")?
        )),
        "get_chat_request_status" => done!(crate::get_chat_request_status(
            state!(),
            argument(&arguments, "threadId")?,
            argument(&arguments, "requestId")?
        )),
        "get_chat_prompt_preview" => done!(
            crate::get_chat_prompt_preview(
                state!(),
                optional_argument(&arguments, "candidateConfig")?,
                optional_argument(&arguments, "threadId")?
            )
            .await
        ),
        "list_chat_profiles" => done!(crate::list_chat_profiles(state!()).await),
        "list_chat_model_profiles" => done!(crate::list_chat_model_profiles(state!()).await),
        "list_chat_agent_engines" => done!(crate::list_chat_agent_engines(state!()).await),
        "set_chat_model_profile" => {
            done!(
                crate::set_chat_model_profile(
                    state!(),
                    argument(&arguments, "threadId")?,
                    optional_argument(&arguments, "profileRef")?
                )
                .await
            )
        }
        "set_chat_agent_engine" => {
            done!(
                crate::set_chat_agent_engine(
                    state!(),
                    argument(&arguments, "threadId")?,
                    optional_argument(&arguments, "appId")?
                )
                .await
            )
        }
        "set_chat_thread_profile" => {
            done!(
                crate::set_chat_thread_profile(
                    state!(),
                    argument(&arguments, "threadId")?,
                    argument(&arguments, "appId")?,
                    argument(&arguments, "profileName")?
                )
                .await
            )
        }
        "remove_chat_contribution" => {
            done!(
                crate::remove_chat_contribution(
                    state!(),
                    argument(&arguments, "threadId")?,
                    argument(&arguments, "sourceAppId")?,
                    argument(&arguments, "kind")?,
                    argument(&arguments, "itemId")?
                )
                .await
            )
        }
        "create_chat_thread" => {
            done!(
                crate::create_chat_thread(state!(), optional_argument(&arguments, "agentEngine")?)
                    .await
            )
        }
        "list_identities" => done!(crate::list_identities(state!()).await),
        "get_thread_identity" => {
            done!(crate::get_thread_identity(state!(), argument(&arguments, "threadId")?).await)
        }
        "update_identity" => {
            done!(
                crate::update_identity(
                    state!(),
                    argument(&arguments, "id")?,
                    argument(&arguments, "request")?
                )
                .await
            )
        }
        "create_identity" => {
            done!(crate::create_identity(state!(), argument(&arguments, "request")?).await)
        }
        "delete_identity" => {
            done!(crate::delete_identity(state!(), argument(&arguments, "id")?).await)
        }
        "bind_thread_identity" => done!(crate::bind_thread_identity(
            state!(),
            argument(&arguments, "threadId")?,
            argument(&arguments, "identityId")?
        )),
        "rename_chat_thread" => done!(crate::rename_chat_thread(
            state!(),
            argument(&arguments, "threadId")?,
            argument(&arguments, "title")?
        )),
        "delete_chat_thread" => {
            done!(crate::delete_chat_thread(state!(), argument(&arguments, "threadId")?).await)
        }
        "send_chat_message" => {
            let request_id: String = argument(&arguments, "requestId")?;
            let event_name = format!("chat-stream:{request_id}");
            let event_hub = events.clone();
            let progress = Arc::new(move |event: ChatStreamEvent| {
                let _ = event_hub.publish(&event_name, &event);
            });
            done!(
                crate::send_chat_message_with_progress(
                    state!(),
                    argument(&arguments, "threadId")?,
                    argument(&arguments, "message")?,
                    request_id,
                    progress
                )
                .await
            )
        }
        // The browser client's own browser decides capture; this host has no
        // webview to answer for.
        "arm_microphone_capture" => Err("microphone permission belongs to the browser here"
            .to_string()
            .into()),
        "transcribe_chat_audio" => done!(
            crate::transcribe_chat_audio(
                state!(),
                argument(&arguments, "provider")?,
                argument(&arguments, "requestId")?,
                argument(&arguments, "recording")?
            )
            .await
        ),
        "synthesize_chat_speech" => done!(
            crate::synthesize_chat_speech(
                state!(),
                argument(&arguments, "provider")?,
                argument(&arguments, "requestId")?,
                argument(&arguments, "part")?
            )
            .await
        ),
        "cancel_chat_speech" => {
            done!(crate::cancel_chat_speech(state!(), argument(&arguments, "requestId")?).await)
        }
        "put_chat_image_part" => done!(
            crate::put_chat_image_part(
                state!(),
                argument(&arguments, "threadId")?,
                argument(&arguments, "uploadId")?,
                argument(&arguments, "part")?
            )
            .await
        ),
        "cancel_chat_image_upload" => {
            crate::cancel_chat_image_upload(state!(), argument(&arguments, "uploadId")?);
            Ok(Value::Null)
        }
        "remove_chat_attachment" => done!(
            crate::remove_chat_attachment(
                state!(),
                argument(&arguments, "threadId")?,
                argument(&arguments, "sha256")?
            )
            .await
        ),
        "restore_chat_attachments" => done!(
            crate::restore_chat_attachments(
                state!(),
                argument(&arguments, "threadId")?,
                argument(&arguments, "messageId")?
            )
            .await
        ),
        "get_chat_attachment" => done!(
            crate::get_chat_attachment(
                state!(),
                argument(&arguments, "threadId")?,
                argument(&arguments, "sha256")?
            )
            .await
        ),
        "get_chat_context" => {
            done!(crate::get_chat_context(state!(), argument(&arguments, "threadId")?).await)
        }
        "change_chat_history" => done!(
            crate::change_chat_history(
                state!(),
                argument(&arguments, "threadId")?,
                argument(&arguments, "change")?,
            )
            .await
        ),
        "get_usage" => done!(crate::get_usage(state!(), argument(&arguments, "range")?)),
        "get_usage_export" => done!(crate::get_usage_export(
            state!(),
            argument(&arguments, "from")?,
            argument(&arguments, "to")?,
        )),
        "clear_usage" => done!(crate::clear_usage(state!())),
        "set_usage_budget" => done!(crate::set_usage_budget(
            state!(),
            argument(&arguments, "profile")?,
            optional_argument(&arguments, "budget")?,
        )),
        "allow_usage_over_budget" => done!(crate::allow_usage_over_budget(
            state!(),
            argument(&arguments, "profile")?,
        )),
        "get_chat_image_input" => {
            done!(crate::get_chat_image_input(state!(), argument(&arguments, "threadId")?).await)
        }
        "put_chat_document_part" => done!(crate::put_chat_document_part(
            state!(),
            argument(&arguments, "threadId")?,
            argument(&arguments, "uploadId")?,
            argument(&arguments, "part")?
        )),
        "add_chat_document" => done!(
            crate::add_chat_document(
                state!(),
                argument(&arguments, "threadId")?,
                argument(&arguments, "uploadId")?
            )
            .await
        ),
        "get_chat_document_progress" => done!(Ok::<_, String>(crate::get_chat_document_progress(
            state!(),
            argument(&arguments, "uploadId")?
        ))),
        "cancel_chat_document" => {
            crate::cancel_chat_document(state!(), argument(&arguments, "uploadId")?);
            Ok(Value::Null)
        }
        "get_chat_document_app" => done!(
            crate::get_chat_document_app(
                state!(),
                argument(&arguments, "threadId")?,
                argument(&arguments, "name")?,
            )
            .await
        ),
        "cancel_chat_audio" => {
            done!(crate::cancel_chat_audio(state!(), argument(&arguments, "requestId")?).await)
        }
        "cancel_chat_message" => {
            done!(crate::cancel_chat_message(state!(), argument(&arguments, "threadId")?).await)
        }
        "start_llm_oauth" => {
            done!(crate::start_llm_oauth(state!(), argument(&arguments, "connectorId")?).await)
        }
        "resolve_llm_oauth_prompt" => done!(crate::resolve_llm_oauth_prompt(
            state!(),
            argument(&arguments, "sessionId")?,
            argument(&arguments, "promptId")?,
            optional_argument(&arguments, "value")?,
            argument(&arguments, "cancelled")?
        )),
        "cancel_llm_oauth" => done!(crate::cancel_llm_oauth(
            state!(),
            argument(&arguments, "sessionId")?
        )),
        "list_apps" => done!(crate::list_apps(state!())),
        "list_installed_apps" => done!(crate::list_installed_apps(state!())),
        "list_publisher_trust" => done!(crate::list_publisher_trust(state!())),
        "list_managed_app_revisions" => done!(crate::list_managed_app_revisions(
            state!(),
            argument(&arguments, "appId")?
        )),
        "inspect_package" => done!(crate::inspect_package(
            state!(),
            argument(&arguments, "packageDir")?
        )),
        "inspect_git_package" => {
            done!(crate::inspect_git_package(state!(), argument(&arguments, "gitUrl")?).await)
        }
        "plan_managed_app_transition" => done!(crate::plan_managed_app_transition(
            state!(),
            argument(&arguments, "request")?
        )),
        "apply_managed_app_transition" => done!(
            crate::apply_managed_app_transition(state!(), argument(&arguments, "transitionId")?)
                .await
        ),
        "install_app" => done!(
            crate::install_app(
                state!(),
                argument(&arguments, "stagedId")?,
                argument(&arguments, "packageDigest")?
            )
            .await
        ),
        "set_app_enabled" => done!(
            crate::set_app_enabled(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "enabled")?
            )
            .await
        ),
        "trust_publisher_key" => done!(crate::trust_publisher_key(
            state!(),
            argument(&arguments, "request")?
        )),
        "revoke_publisher_key" => done!(crate::revoke_publisher_key(
            state!(),
            argument(&arguments, "request")?
        )),
        "uninstall_app" => done!(
            crate::uninstall_app(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "purgeSecrets")?,
                argument(&arguments, "purgeData")?
            )
            .await
        ),
        "get_host_config" => done!(crate::get_host_config(state!())),
        "get_portable_recovery_status" => {
            done!(crate::portable::recovery_status(host.paths.root()))
        }
        "get_config_storage_info" => done!(crate::get_config_storage_info(state!())),
        "get_active_kestral_profile" => done!(crate::get_active_kestral_profile(state!())),
        "request_system_reset" => {
            let confirmation: String = argument(&arguments, "confirmation")?;
            crate::system_reset::stage(&host.paths, &confirmation)?;
            done!(Ok::<_, String>(crate::SystemResetRequestResult {
                restart_required: true,
            }))
        }
        "get_system_reset_status" => done!(crate::get_system_reset_status(state!())),
        "cancel_system_reset" => done!(crate::cancel_system_reset(state!())),
        "dismiss_system_reset_notice" => {
            crate::dismiss_system_reset_notice(state!());
            done!(Ok::<_, String>(()))
        }
        "export_portable_profile" => done!(crate::portable::export(
            &host.paths,
            std::path::Path::new(&argument::<String>(&arguments, "destination")?),
            optional_argument(&arguments, "replaceExisting")?.unwrap_or(false)
        )),
        "import_portable_profile" => {
            let mut profiles = host
                .profiles
                .lock()
                .map_err(|_| "profile registry lock poisoned".to_string())?;
            done!(crate::portable::import(
                &host.paths,
                &mut profiles,
                std::path::Path::new(&argument::<String>(&arguments, "archivePath")?),
                argument(&arguments, "target")?
            ))
        }
        "update_host_config" => {
            done!(crate::update_host_config(state!(), argument(&arguments, "patch")?).await)
        }
        "get_app_config" => done!(crate::get_app_config(
            state!(),
            argument(&arguments, "appId")?
        )),
        "update_app_config" => done!(
            crate::update_app_config(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "config")?
            )
            .await
        ),
        "compare_and_update_app_config" => done!(
            crate::compare_and_update_app_config(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "expectedConfig")?,
                argument(&arguments, "config")?
            )
            .await
        ),
        "list_connector_configs" => done!(crate::list_connector_configs(state!())),
        "upsert_connector_config" => done!(
            crate::upsert_connector_config(
                state!(),
                argument(&arguments, "connector")?,
                argument(&arguments, "acknowledgeDataEgress")?
            )
            .await
        ),
        "delete_connector_config" => done!(
            crate::delete_connector_config(state!(), argument(&arguments, "connectorId")?).await
        ),
        "put_secret" => done!(
            crate::put_secret(
                state!(),
                argument(&arguments, "owner")?,
                argument(&arguments, "secretName")?,
                argument(&arguments, "value")?
            )
            .await
        ),
        "clear_secret" => done!(
            crate::clear_secret(
                state!(),
                argument(&arguments, "owner")?,
                argument(&arguments, "secretName")?
            )
            .await
        ),
        "list_timed_out_requests" => output(crate::list_timed_out_requests(state!())),
        "get_approval_input" => output(crate::get_approval_input(
            state!(),
            argument(&arguments, "requestId")?,
        )),
        "get_app_data_entry" => {
            done!(crate::get_app_data_entry(state!(), argument(&arguments, "resourceId")?).await)
        }
        "dismiss_timed_out_request" => {
            crate::dismiss_timed_out_request(state!(), argument(&arguments, "requestId")?);
            output(())
        }
        "check_credential_store" => done!(crate::check_credential_store(state!())),
        "has_secret" => done!(crate::has_secret(
            state!(),
            argument(&arguments, "owner")?,
            argument(&arguments, "secretName")?
        )),
        "list_file_resources" => done!(crate::list_file_resources(state!())),
        "list_kestral_profiles" => done!(crate::list_kestral_profiles(state!())),
        "list_trusted_file_resources" => done!(crate::list_trusted_file_resources(state!())),
        "register_file_resource" => {
            done!(crate::register_file_resource(state!(), argument(&arguments, "path")?).await)
        }
        "remove_file_resource" => {
            done!(crate::remove_file_resource(state!(), argument(&arguments, "resourceId")?).await)
        }
        "grant_file_resource_access" => done!(
            crate::grant_file_resource_access(
                state!(),
                argument(&arguments, "holder")?,
                argument(&arguments, "resourceId")?,
                argument(&arguments, "operations")?
            )
            .await
        ),
        "set_file_resource_watch" => done!(
            crate::set_file_resource_watch(
                state!(),
                argument(&arguments, "resourceId")?,
                argument(&arguments, "enabled")?
            )
            .await
        ),
        "grant_artifact_access" => done!(
            crate::grant_artifact_access(
                state!(),
                argument(&arguments, "holder")?,
                argument(&arguments, "target")?
            )
            .await
        ),
        "test_connector_config" => done!(
            crate::test_connector_config(state!(), argument(&arguments, "connectorId")?).await
        ),
        "discover_connector_models_draft" => done!(
            crate::discover_connector_models_draft(
                state!(),
                argument(&arguments, "kind")?,
                argument(&arguments, "baseUrl")?,
                optional_argument(&arguments, "defaultModel")?,
                optional_argument(&arguments, "apiKeySecretName")?
            )
            .await
        ),
        "list_mcp_servers" => done!(crate::list_mcp_servers(state!())),
        "upsert_mcp_server" => done!(crate::upsert_mcp_server(
            state!(),
            argument(&arguments, "server")?
        )),
        "delete_mcp_server" => done!(crate::delete_mcp_server(
            state!(),
            argument(&arguments, "serverId")?
        )),
        "put_mcp_http_auth_secret" => done!(crate::put_mcp_http_auth_secret(
            state!(),
            argument(&arguments, "serverId")?,
            argument(&arguments, "value")?
        )),
        "clear_mcp_http_auth_secret" => done!(crate::clear_mcp_http_auth_secret(
            state!(),
            argument(&arguments, "serverId")?
        )),
        "has_mcp_http_auth_secret" => done!(crate::has_mcp_http_auth_secret(
            state!(),
            argument(&arguments, "serverId")?
        )),
        "connect_mcp_server" => {
            done!(
                crate::connect_mcp_server(
                    state!(),
                    argument(&arguments, "serverId")?,
                    arguments
                        .get("allowUnsafeStdio")
                        .cloned()
                        .map(serde_json::from_value::<bool>)
                        .transpose()
                        .map_err(|error| format!("invalid allowUnsafeStdio: {error}"))?
                        .unwrap_or(false),
                )
                .await
            )
        }
        "start_mcp_sign_in" => {
            done!(crate::start_mcp_sign_in(state!(), argument(&arguments, "serverId")?).await)
        }
        "cancel_mcp_sign_in" => {
            crate::cancel_mcp_sign_in(state!(), argument(&arguments, "serverId")?);
            Ok(Value::Null)
        }
        "sign_out_mcp_server" => {
            done!(crate::sign_out_mcp_server(state!(), argument(&arguments, "serverId")?).await)
        }
        "get_mcp_sign_in_return_address" => output(crate::get_mcp_sign_in_return_address(state!())),
        "cancel_mcp_connect" => done!(crate::cancel_mcp_connect(
            state!(),
            argument(&arguments, "serverId")?
        )),
        "disconnect_mcp_server" => {
            done!(crate::disconnect_mcp_server(state!(), argument(&arguments, "serverId")?).await)
        }
        "list_mcp_export_profiles" => done!(crate::list_mcp_export_profiles(state!())),
        "list_mcp_shareable_capabilities" => {
            done!(crate::list_mcp_shareable_capabilities(state!()).await)
        }
        "upsert_mcp_export_profile" => done!(
            crate::upsert_mcp_export_profile(state!(), argument(&arguments, "profile")?).await
        ),
        "set_mcp_export_enabled" => done!(
            crate::set_mcp_export_enabled(
                state!(),
                argument(&arguments, "profileId")?,
                argument(&arguments, "enabled")?
            )
            .await
        ),
        "delete_mcp_export_profile" => done!(
            crate::delete_mcp_export_profile(state!(), argument(&arguments, "profileId")?).await
        ),
        "rotate_mcp_export_token" => done!(crate::rotate_mcp_export_token(
            state!(),
            argument(&arguments, "profileId")?
        )),
        "revoke_mcp_export_token" => done!(crate::revoke_mcp_export_token(
            state!(),
            argument(&arguments, "profileId")?
        )),
        "has_mcp_export_token" => done!(crate::has_mcp_export_token(
            state!(),
            argument(&arguments, "profileId")?
        )),
        "start_mcp_gateway" => done!(crate::start_mcp_gateway(state!())),
        "stop_mcp_gateway" => done!(crate::stop_mcp_gateway(state!())),
        "mcp_gateway_status" => done!(crate::mcp_gateway_status(state!())),
        "mcp_export_recent_activity" => output(crate::mcp_export_recent_activity(state!())),
        "available_capabilities_for" => {
            done!(crate::available_capabilities_for(state!(), argument(&arguments, "appId")?).await)
        }
        "validate_extension_context" => done!(
            crate::validate_extension_context(
                state!(),
                argument(&arguments, "targetApp")?,
                argument(&arguments, "extensionPoint")?,
                argument(&arguments, "context")?
            )
            .await
        ),
        "list_grants" => done!(crate::list_grants(state!())),
        "ledger_records" => done!(crate::ledger_records(state!())),
        "list_artifacts" => done!(crate::list_artifacts(state!())),
        "artifact_retention" => done!(crate::artifact_retention(state!()).await),
        "set_artifact_retention" => done!(
            crate::set_artifact_retention(
                state!(),
                argument(&arguments, "kind")?,
                optional_argument(&arguments, "days")?
            )
            .await
        ),
        "purge_artifact" => {
            done!(crate::purge_artifact(state!(), argument(&arguments, "artifactId")?).await)
        }
        "get_artifact_file" => done!(
            crate::get_artifact_file(
                state!(),
                argument(&arguments, "artifactId")?,
                argument(&arguments, "sha256")?,
            )
            .await
        ),
        "list_app_artifacts" => done!(crate::list_app_artifacts(
            state!(),
            argument(&arguments, "appId")?
        )),
        "event_inbox_status" => done!(crate::event_inbox_status(
            state!(),
            argument(&arguments, "binding")?
        )),
        "drain_event_inbox" => done!(crate::drain_event_inbox(
            state!(),
            argument(&arguments, "binding")?
        )),
        "app_surface_events" => done!(crate::app_surface_events(
            state!(),
            argument(&arguments, "appId")?
        )),
        "get_surface_ui" => done!(crate::get_surface_ui(
            state!(),
            argument(&arguments, "appId")?,
            argument(&arguments, "surface")?,
            true
        )),
        "get_surface_state" => done!(
            crate::get_surface_state(
                state!(),
                argument(&arguments, "binding")?,
                argument(&arguments, "key")?
            )
            .await
        ),
        "put_surface_state" => done!(
            crate::put_surface_state(
                state!(),
                argument(&arguments, "binding")?,
                argument(&arguments, "key")?,
                argument(&arguments, "expectedRevision")?,
                optional_argument(&arguments, "value")?
            )
            .await
        ),
        "list_surface_file_resources" => done!(crate::list_surface_file_resources(
            state!(),
            argument(&arguments, "binding")?
        )),
        "put_surface_file_part" => done!(
            crate::put_surface_file_part(
                state!(),
                argument(&arguments, "binding")?,
                argument(&arguments, "part")?
            )
            .await
        ),
        "read_surface_file" => done!(
            crate::read_surface_file(
                state!(),
                argument(&arguments, "binding")?,
                argument(&arguments, "request")?
            )
            .await
        ),
        "managed_data_request" => done!(
            crate::managed_data_request(
                state!(),
                argument(&arguments, "binding")?,
                argument(&arguments, "request")?
            )
            .await
        ),
        "open_surface" => done!(
            crate::open_surface(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "surface")?
            )
            .await
        ),
        "close_surface" => {
            done!(crate::close_surface(state!(), argument(&arguments, "binding")?).await)
        }
        "submit_action" => done!(
            crate::submit_action(
                state!(),
                argument(&arguments, "binding")?,
                argument(&arguments, "intent")?
            )
            .await
        ),
        "submit_action_with_progress" => {
            let request_id: String = argument(&arguments, "requestId")?;
            let event_name = format!("host-progress:submit_action_with_progress:{request_id}");
            let event_hub = events.clone();
            let progress = app_host_kernel::ProgressReporter::new_checked(move |value| {
                event_hub.publish(&event_name, &value).map_err(|_| ())
            });
            done!(
                crate::submit_action_inner(
                    host.clone(),
                    argument(&arguments, "binding")?,
                    argument(&arguments, "intent")?,
                    progress
                )
                .await
            )
        }
        "cancel_surface_action" => done!(
            crate::cancel_surface_action(
                state!(),
                argument(&arguments, "binding")?,
                argument(&arguments, "runId")?
            )
            .await
        ),
        "revoke_grant" => {
            done!(crate::revoke_grant(state!(), argument(&arguments, "grantId")?).await)
        }
        "request_app_grants" => {
            done!(crate::request_app_grants(state!(), argument(&arguments, "appId")?).await)
        }
        "list_package_permission_requests" => {
            done!(crate::list_package_permission_requests(state!()))
        }
        "request_package_permission" => done!(
            crate::request_package_permission(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "holder")?,
                argument(&arguments, "request")?,
            )
            .await
        ),
        "request_manifest_grant" => done!(
            crate::request_manifest_grant(
                state!(),
                argument(&arguments, "appId")?,
                argument(&arguments, "request")?
            )
            .await
        ),
        "submit_permission_proposal" => done!(
            crate::submit_permission_proposal(state!(), argument(&arguments, "artifactId")?).await
        ),
        "create_kestral_profile" => done!(crate::create_kestral_profile(
            state!(),
            argument(&arguments, "request")?
        )),
        "issue_editor_grant" => {
            done!(crate::issue_editor_grant(state!(), argument(&arguments, "request")?).await)
        }
        "replace_grant" => done!(
            crate::replace_grant(
                state!(),
                argument(&arguments, "grantId")?,
                argument(&arguments, "request")?
            )
            .await
        ),
        "list_trusted_notices" => done!(crate::list_trusted_notices(state!())),
        "delete_kestral_profile" => done!(crate::delete_kestral_profile(
            state!(),
            argument(&arguments, "profileId")?
        )),
        "resolve_approval" => done!(crate::resolve_approval(
            state!(),
            argument(&arguments, "requestId")?,
            argument(&arguments, "approved")?
        )),
        "resolve_install_approval" => done!(crate::resolve_install_approval(
            state!(),
            argument(&arguments, "requestId")?,
            optional_argument(&arguments, "eventApproved")?,
            argument(&arguments, "grantApprovals")?
        )),
        _ => Err(format!("unknown host command '{command}'").into()),
    }
}

/// Where a provider sends the browser after a tool server sign-in.
const MCP_SIGN_IN_PATH: &str = "/api/mcp-oauth/callback";

struct ServerState {
    host: Arc<Host>,
    events: Arc<RemoteEventHub>,
    auth: Mutex<RemoteOwnerAuth>,
    auth_revision: tokio::sync::watch::Sender<u64>,
    allowed_origin: String,
    active_commands: AtomicUsize,
}

struct ActiveCommandGuard(Arc<ServerState>);

impl Drop for ActiveCommandGuard {
    fn drop(&mut self) {
        self.0.active_commands.fetch_sub(1, Ordering::Release);
    }
}

/// Run an accepted command to its end even if the client goes away. The HTTP
/// server drops the request future when the connection closes, which would
/// otherwise abandon a Chat send between steps whenever a phone locks or
/// changes networks, leaving it neither finished nor safe to repeat.
async fn run_command(
    host: Arc<Host>,
    events: Arc<RemoteEventHub>,
    active_command: Option<ActiveCommandGuard>,
    command: String,
    arguments: Map<String, Value>,
) -> Result<Value, CommandError> {
    tokio::spawn(async move {
        let _active_command = active_command;
        let result = dispatch(&host, &events, &command, arguments).await;
        // A command may fail after committing a change (e.g. status refresh).
        // Invalidate conservatively; this event never authorizes a replay.
        if let Some(scopes) = state_change_scopes(&command) {
            let _ = events.publish(HOST_STATE_CHANGED_EVENT, &HostStateChanged { scopes });
        }
        result
    })
    .await
    .map_err(|error| format!("host command stopped unexpectedly: {error}"))?
}

fn state_change_scopes(command: &str) -> Option<&'static [&'static str]> {
    match command {
        "bootstrap_startup_apps"
        | "apply_managed_app_transition"
        | "install_app"
        | "set_app_enabled"
        | "uninstall_app"
        | "connect_mcp_server"
        | "disconnect_mcp_server" => {
            Some(&["apps", "artifacts", "chat", "config", "grants", "records"])
        }
        "create_chat_thread"
        | "rename_chat_thread"
        | "delete_chat_thread"
        | "finish_chat_import"
        | "change_chat_history"
        | "undo_chat_import"
        | "attach_chat_artifact"
        | "set_chat_model_profile"
        | "set_chat_thread_profile"
        | "set_chat_agent_engine"
        | "put_chat_image_part"
        | "add_chat_document"
        | "remove_chat_attachment"
        | "restore_chat_attachments"
        | "remove_chat_contribution" => Some(&["chat"]),
        "create_identity" | "update_identity" | "delete_identity" | "bind_thread_identity" => {
            Some(&["apps", "chat", "config", "grants", "records"])
        }
        // A send may issue the chosen model's permission.
        "send_chat_message" => Some(&["artifacts", "chat", "grants", "records"]),
        "cancel_chat_message" => Some(&["artifacts", "chat", "records"]),
        // An event-triggered routine installs its host subscription app.
        "create_routine" | "update_routine" => Some(&["apps", "grants", "records", "routines"]),
        "add_push_device" | "remove_push_device" | "send_test_notice" => {
            Some(&["records", "routines"])
        }
        "delete_routine" => Some(&["records", "routines"]),
        "set_routine_paused" => Some(&["routines"]),
        "test_routine" | "resolve_routine_approval" => Some(&["artifacts", "records", "routines"]),
        "transcribe_chat_audio"
        | "cancel_chat_audio"
        | "synthesize_chat_speech"
        | "cancel_chat_speech" => Some(&["artifacts", "records"]),
        "update_host_config"
        | "update_app_config"
        | "compare_and_update_app_config"
        | "upsert_connector_config"
        | "delete_connector_config"
        | "put_secret"
        | "clear_secret"
        | "upsert_mcp_server"
        | "delete_mcp_server"
        | "put_mcp_http_auth_secret"
        | "clear_mcp_http_auth_secret"
        | "sign_out_mcp_server" => Some(&["config"]),
        "register_file_resource"
        | "remove_file_resource"
        | "grant_file_resource_access"
        | "set_file_resource_watch" => Some(&["config", "grants"]),
        "grant_artifact_access" => Some(&["grants", "records"]),
        "purge_artifact" | "set_artifact_retention" => Some(&["artifacts"]),
        "submit_action"
        | "submit_action_with_progress"
        | "cancel_surface_action"
        | "read_surface_file" => Some(&["artifacts", "records"]),
        "revoke_grant"
        | "request_app_grants"
        | "request_manifest_grant"
        | "request_package_permission"
        | "submit_permission_proposal"
        | "issue_editor_grant"
        | "replace_grant" => Some(&["grants", "records"]),
        "trust_publisher_key" | "revoke_publisher_key" => Some(&["publisher-trust"]),
        "start_mcp_gateway"
        | "stop_mcp_gateway"
        | "upsert_mcp_export_profile"
        | "set_mcp_export_enabled"
        | "delete_mcp_export_profile"
        | "rotate_mcp_export_token"
        | "revoke_mcp_export_token" => Some(&["mcp-export"]),
        "create_kestral_profile" | "delete_kestral_profile" | "import_portable_profile" => {
            Some(&["profiles"])
        }
        "request_system_reset" | "cancel_system_reset" | "dismiss_system_reset_notice" => {
            Some(&["system-reset"])
        }
        // Reads and operations with private state or their own event channel.
        // Command parity tests require an explicit choice for each addition.
        "app_surface_events"
        | "arm_microphone_capture"
        | "available_capabilities_for"
        | "cancel_llm_oauth"
        | "cancel_mcp_connect"
        | "start_mcp_sign_in"
        | "cancel_mcp_sign_in"
        | "get_mcp_sign_in_return_address"
        | "close_surface"
        | "discover_connector_models_draft"
        | "drain_event_inbox"
        | "event_inbox_status"
        | "export_portable_profile"
        | "get_active_kestral_profile"
        | "get_app_config"
        | "get_chat_image_input"
        | "get_chat_context"
        | "get_usage"
        | "get_usage_export"
        | "clear_usage"
        | "set_usage_budget"
        | "allow_usage_over_budget"
        | "cancel_chat_image_upload"
        | "put_chat_document_part"
        | "get_chat_document_progress"
        | "cancel_chat_document"
        | "get_chat_document_app"
        | "get_chat_attachment"
        | "get_artifact_file"
        | "get_chat_prompt_preview"
        | "get_chat_request_status"
        | "get_chat_thread"
        | "get_config_storage_info"
        | "get_host_config"
        | "get_portable_recovery_status"
        | "get_push_status"
        | "get_surface_state"
        | "get_surface_ui"
        | "get_thread_identity"
        | "has_mcp_export_token"
        | "has_mcp_http_auth_secret"
        | "check_credential_store"
        | "list_surface_file_resources"
        | "list_timed_out_requests"
        | "get_approval_input"
        | "get_app_data_entry"
        | "dismiss_timed_out_request"
        | "has_secret"
        | "inspect_git_package"
        | "inspect_package"
        | "ledger_records"
        | "list_app_artifacts"
        | "list_apps"
        | "list_artifacts"
        | "artifact_retention"
        | "list_chat_agent_engines"
        | "list_chat_model_profiles"
        | "list_chat_profiles"
        | "list_chat_threads"
        | "search_chats"
        | "put_chat_import_part"
        | "list_chat_imports"
        | "list_connector_configs"
        | "list_file_resources"
        | "list_grants"
        | "list_identities"
        | "list_installed_apps"
        | "list_package_permission_requests"
        | "list_kestral_profiles"
        | "list_managed_app_revisions"
        | "list_mcp_export_profiles"
        | "list_mcp_servers"
        | "list_publisher_trust"
        | "list_notice_channels"
        | "list_routine_approvals"
        | "list_routines"
        | "preview_routine"
        | "list_trusted_file_resources"
        | "list_trusted_notices"
        | "managed_data_request"
        | "mcp_export_recent_activity"
        | "list_mcp_shareable_capabilities"
        | "mcp_gateway_status"
        | "open_surface"
        | "plan_managed_app_transition"
        | "put_surface_file_part"
        | "put_surface_state"
        | "get_system_reset_status"
        | "resolve_approval"
        | "resolve_install_approval"
        | "resolve_llm_oauth_prompt"
        | "start_llm_oauth"
        | "test_connector_config"
        | "validate_extension_context" => None,
        _ => None,
    }
}

fn backend_default_root(data_dir: Option<OsString>, current_dir: PathBuf) -> PathBuf {
    data_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| current_dir.join("host-data"))
}

fn json_response(status: u16, value: Value, allowed_origin: Option<&str>) -> Response<Body> {
    json_response_with_headers(status, value, allowed_origin, HeaderMap::new())
}

fn json_response_with_headers(
    status: u16,
    value: Value,
    allowed_origin: Option<&str>,
    mut headers: HeaderMap,
) -> Response<Body> {
    let body = serde_json::to_vec(&value).expect("JSON value serializes");
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(origin) = allowed_origin {
        headers.insert(
            ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_str(origin).expect("validated remote origin is a header value"),
        );
        headers.insert(
            ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        headers.insert(VARY, HeaderValue::from_static("Origin"));
    }
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::from_u16(status).expect("valid response status");
    *response.headers_mut() = headers;
    response
}

async fn mcp_sign_in_response(state: &Arc<ServerState>, query: &str) -> Response<Body> {
    use crate::mcp::sign_in::{page_html, Page, PAGE_HEADERS};
    let sign_ins = state.host.mcp_sign_ins.clone();
    let callback = mcp_adapter::oauth::Callback::from_query(query);
    let page = tokio::task::spawn_blocking(move || sign_ins.complete(callback))
        .await
        .unwrap_or_else(|_| Page::Failed("Try again.".into()));
    PAGE_HEADERS
        .iter()
        .fold(
            Response::builder().status(page.status()),
            |response, (name, value)| response.header(*name, *value),
        )
        .body(Body::from(page_html(&page)))
        .expect("host-authored page headers are valid")
}

fn request_origin(state: &ServerState, headers: &HeaderMap) -> Result<Option<String>, ()> {
    let origin = match headers.get(ORIGIN) {
        None => None,
        Some(value) => Some(value.to_str().map_err(|_| ())?.to_string()),
    };
    match &origin {
        None => Ok(None),
        Some(origin) if origin == &state.allowed_origin => Ok(Some(origin.clone())),
        _ => Err(()),
    }
}

async fn read_json_body<T: DeserializeOwned>(body: &mut Body) -> Result<T, AuthFailure> {
    let body = to_bytes(std::mem::take(body), MAX_REQUEST_BYTES as usize)
        .await
        .map_err(|_| AuthFailure {
            status: 413,
            message: "request body is too large".into(),
            code: None,
        })?;
    serde_json::from_slice(&body)
        .map_err(|error| AuthFailure::bad_request(format!("invalid request body: {error}")))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationStartRequest {
    pairing_code: String,
}

fn auth_failure_response(failure: AuthFailure, origin: Option<&str>) -> Response<Body> {
    let body = match failure.code {
        Some(code) => json!(CommandError::new(code, failure.message)),
        None => json!({ "error": failure.message }),
    };
    json_response(failure.status, body, origin)
}

fn cookie_header(headers: &HeaderMap) -> Option<&str> {
    headers.get(COOKIE).and_then(|value| value.to_str().ok())
}

fn preflight_response(origin: Option<&str>) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    let headers = response.headers_mut();
    headers.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Content-Type"),
    );
    headers.insert(
        ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    if let Some(origin) = origin {
        headers.insert(
            ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_str(origin).expect("validated remote origin is a header value"),
        );
    }
    response
}

fn sse_response(
    state: &Arc<ServerState>,
    headers: &HeaderMap,
    query: Option<&str>,
    origin: Option<&str>,
) -> Response<Body> {
    let query_cursor = query
        .and_then(|query| {
            query
                .split('&')
                .find_map(|part| part.strip_prefix("after="))
        })
        .and_then(|value| value.parse::<u64>().ok());
    let last_event_cursor = headers
        .get(HeaderName::from_static("last-event-id"))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let after = last_event_cursor.or(query_cursor).unwrap_or(0);
    let session_cookie = cookie_header(headers).unwrap_or_default().to_string();
    let mut absolute_deadline = match state.auth.lock() {
        Ok(mut auth) => match auth.authenticate_cookie_until(Some(&session_cookie)) {
            Some(deadline) => deadline,
            None => {
                return json_response(
                    401,
                    json!({ "error": "owner session is missing or expired" }),
                    origin,
                );
            }
        },
        Err(_) => {
            return json_response(
                500,
                json!({ "error": "remote owner authentication lock poisoned" }),
                origin,
            );
        }
    };
    let session_state = state.clone();
    let mut auth_revision = state.auth_revision.subscribe();
    let session_ended = async move {
        loop {
            let until_absolute = (absolute_deadline - Utc::now())
                .to_std()
                .unwrap_or(Duration::ZERO);
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                changed = auth_revision.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                _ = tokio::time::sleep(until_absolute) => break,
            }
            let next_deadline = match session_state.auth.lock() {
                Ok(mut auth) => auth.authenticate_cookie_until(Some(&session_cookie)),
                Err(_) => None,
            };
            let Some(next_deadline) = next_deadline else {
                break;
            };
            absolute_deadline = next_deadline;
        }
    };
    let stream = event_stream(state.events.clone(), after).take_until(session_ended);
    let mut response = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    if let Some(origin) = origin {
        response.headers_mut().insert(
            ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_str(origin).expect("validated remote origin is a header value"),
        );
        response.headers_mut().insert(
            ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        response
            .headers_mut()
            .insert(VARY, HeaderValue::from_static("Origin"));
    }
    response
}

/// The server closes a connection whose request body was not read to its end.
/// Unless the response says so, a reverse proxy reuses that connection and the
/// owner's next command fails with HTTP 502.
async fn handle_request(
    State(state): State<Arc<ServerState>>,
    request: Request<Body>,
) -> Response<Body> {
    let (parts, mut body) = request.into_parts();
    let mut response = route_request(&state, parts, &mut body).await;
    if !body.is_end_stream() || response.status() == StatusCode::PAYLOAD_TOO_LARGE {
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

async fn route_request(
    state: &Arc<ServerState>,
    parts: axum::http::request::Parts,
    body: &mut Body,
) -> Response<Body> {
    // The provider sends the browser here from its own page, so neither the
    // owner's cookie nor an origin comes along. The secret in the address is
    // what names the sign-in.
    if parts.method == Method::GET && parts.uri.path() == MCP_SIGN_IN_PATH {
        return mcp_sign_in_response(state, parts.uri.query().unwrap_or_default()).await;
    }
    let origin = match request_origin(state, &parts.headers) {
        Ok(origin) => origin,
        Err(()) => {
            let failure =
                CommandError::new(CommandErrorCode::OriginNotAllowed, "origin not allowed");
            return json_response(403, json!(failure), None);
        }
    };
    if parts.method == Method::OPTIONS {
        return preflight_response(origin.as_deref());
    }

    let path = parts.uri.path();
    let cookie = cookie_header(&parts.headers);
    if parts.method == Method::GET && path == "/api/auth/status" {
        let result = state
            .auth
            .lock()
            .map(|mut auth| {
                let authenticated = auth.authenticate_cookie(cookie);
                // The accepted page address lets a browser that reaches the
                // API through another one say where to go.
                let mut status = json!({
                    "paired": auth.is_paired(),
                    "authenticated": authenticated,
                    "origin": state.allowed_origin,
                });
                if authenticated {
                    status["draft_scope"] = json!(auth.draft_scope(cookie));
                }
                status
            })
            .map_err(|_| AuthFailure {
                status: 500,
                message: "remote owner authentication lock poisoned".into(),
                code: None,
            });
        return match result {
            Ok(value) => json_response(200, value, origin.as_deref()),
            Err(failure) => auth_failure_response(failure, origin.as_deref()),
        };
    }
    if path.starts_with("/api/auth/") && parts.method != Method::POST {
        return json_response(
            405,
            json!({ "error": "method not allowed" }),
            origin.as_deref(),
        );
    }
    if parts.method == Method::POST && path.starts_with("/api/auth/") {
        if origin.is_none() {
            return json_response(403, json!({ "error": "browser origin required" }), None);
        }
        return match path {
            "/api/auth/register/start" => {
                let input = match read_json_body::<RegistrationStartRequest>(body).await {
                    Ok(input) => input,
                    Err(failure) => return auth_failure_response(failure, origin.as_deref()),
                };
                let result = state
                    .auth
                    .lock()
                    .map_err(|_| AuthFailure {
                        status: 500,
                        message: "remote owner authentication lock poisoned".into(),
                        code: None,
                    })
                    .and_then(|mut auth| auth.start_registration(&input.pairing_code));
                match result {
                    Ok(start) => json_response(200, json!(start), origin.as_deref()),
                    Err(failure) => auth_failure_response(failure, origin.as_deref()),
                }
            }
            "/api/auth/register/finish" => {
                let input = match read_json_body::<RegistrationFinish>(body).await {
                    Ok(input) => input,
                    Err(failure) => return auth_failure_response(failure, origin.as_deref()),
                };
                let result = state
                    .auth
                    .lock()
                    .map_err(|_| AuthFailure {
                        status: 500,
                        message: "remote owner authentication lock poisoned".into(),
                        code: None,
                    })
                    .and_then(|mut auth| {
                        let token = auth.finish_registration(input)?;
                        let cookie = auth.session_cookie(&token);
                        Ok((auth.draft_scope(Some(&cookie)).map(str::to_owned), cookie))
                    });
                match result {
                    Ok((draft_scope, cookie)) => {
                        state.auth_revision.send_modify(|revision| *revision += 1);
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            SET_COOKIE,
                            HeaderValue::from_str(&cookie)
                                .expect("session cookie is a header value"),
                        );
                        json_response_with_headers(
                            200,
                            json!({ "authenticated": true, "draft_scope": draft_scope }),
                            origin.as_deref(),
                            headers,
                        )
                    }
                    Err(failure) => auth_failure_response(failure, origin.as_deref()),
                }
            }
            "/api/auth/login/start" => {
                let result = state
                    .auth
                    .lock()
                    .map_err(|_| AuthFailure {
                        status: 500,
                        message: "remote owner authentication lock poisoned".into(),
                        code: None,
                    })
                    .and_then(|mut auth| auth.start_authentication());
                match result {
                    Ok(start) => json_response(200, json!(start), origin.as_deref()),
                    Err(failure) => auth_failure_response(failure, origin.as_deref()),
                }
            }
            "/api/auth/login/finish" => {
                let input = match read_json_body::<AuthenticationFinish>(body).await {
                    Ok(input) => input,
                    Err(failure) => return auth_failure_response(failure, origin.as_deref()),
                };
                let result = state
                    .auth
                    .lock()
                    .map_err(|_| AuthFailure {
                        status: 500,
                        message: "remote owner authentication lock poisoned".into(),
                        code: None,
                    })
                    .and_then(|mut auth| {
                        let token = auth.finish_authentication(input)?;
                        let cookie = auth.session_cookie(&token);
                        Ok((auth.draft_scope(Some(&cookie)).map(str::to_owned), cookie))
                    });
                match result {
                    Ok((draft_scope, cookie)) => {
                        state.auth_revision.send_modify(|revision| *revision += 1);
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            SET_COOKIE,
                            HeaderValue::from_str(&cookie)
                                .expect("session cookie is a header value"),
                        );
                        json_response_with_headers(
                            200,
                            json!({ "authenticated": true, "draft_scope": draft_scope }),
                            origin.as_deref(),
                            headers,
                        )
                    }
                    Err(failure) => auth_failure_response(failure, origin.as_deref()),
                }
            }
            "/api/auth/logout" => {
                let result = state.auth.lock().map(|mut auth| {
                    auth.logout_cookie(cookie);
                    auth.clear_session_cookie()
                });
                match result {
                    Ok(cookie) => {
                        state.auth_revision.send_modify(|revision| *revision += 1);
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            SET_COOKIE,
                            HeaderValue::from_str(&cookie)
                                .expect("session cookie is a header value"),
                        );
                        json_response_with_headers(
                            200,
                            json!({ "authenticated": false }),
                            origin.as_deref(),
                            headers,
                        )
                    }
                    Err(_) => json_response(
                        500,
                        json!({ "error": "remote owner authentication lock poisoned" }),
                        origin.as_deref(),
                    ),
                }
            }
            _ => json_response(404, json!({ "error": "not found" }), origin.as_deref()),
        };
    }

    let authenticated = match state.auth.lock() {
        Ok(mut auth) => Ok(auth.authenticate_cookie(cookie)),
        Err(_) => Err(()),
    };
    match authenticated {
        Ok(true) => {}
        Ok(false) => {
            return json_response(
                401,
                json!({ "error": "owner session is missing or expired" }),
                origin.as_deref(),
            );
        }
        Err(_) => {
            return json_response(
                500,
                json!({ "error": "remote owner authentication lock poisoned" }),
                origin.as_deref(),
            );
        }
    }

    if parts.method == Method::GET && path == "/api/health" {
        return json_response(200, json!({ "ok": true }), origin.as_deref());
    }
    if parts.method == Method::GET {
        if let Some(route_token) = path.strip_prefix("/api/surfaces/") {
            let document = match state.host.surface_ui.lock() {
                Ok(registry) => registry.document(route_token),
                Err(_) => {
                    return Response::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
                        .header(CACHE_CONTROL, "no-store")
                        .body(Body::from("surface UI registry lock poisoned"))
                        .expect("static surface error response is valid");
                }
            };
            let Some(document) = document else {
                return Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .header(CONTENT_TYPE, "text/plain; charset=utf-8")
                    .header(CACHE_CONTROL, "no-store")
                    .body(Body::from("surface document not found"))
                    .expect("static surface error response is valid");
            };
            return Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "text/html; charset=utf-8")
                .header(CACHE_CONTROL, "no-store")
                .header(
                    "Content-Security-Policy",
                    format!("{}; frame-ancestors {}", document.csp, state.allowed_origin),
                )
                .header("Referrer-Policy", "no-referrer")
                .header("X-Content-Type-Options", "nosniff")
                .body(Body::from(document.html))
                .expect("host-authored surface response headers are valid");
        }
    }
    if parts.method == Method::GET && path == "/api/approvals" {
        return json_response(
            200,
            json!(RemoteApprovalBatch {
                instance_id: state.events.instance_id.clone(),
                requests: state.host.pending.pending_requests(),
            }),
            origin.as_deref(),
        );
    }
    if parts.method == Method::GET && path == "/api/events" {
        let after = parts
            .uri
            .query()
            .and_then(|query| {
                query
                    .split('&')
                    .find_map(|part| part.strip_prefix("after="))
            })
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        return match state.events.since(after) {
            Ok(events) => json_response(200, json!(events), origin.as_deref()),
            Err(error) => json_response(500, json!({ "error": error }), origin.as_deref()),
        };
    }
    if parts.method == Method::GET && path == "/api/events/stream" {
        return sse_response(state, &parts.headers, parts.uri.query(), origin.as_deref());
    }
    let Some(command) = path.strip_prefix("/api/invoke/") else {
        return json_response(404, json!({ "error": "not found" }), origin.as_deref());
    };
    if parts.method != Method::POST {
        return json_response(
            405,
            json!({ "error": "method not allowed" }),
            origin.as_deref(),
        );
    }
    let active_command = if matches!(
        command,
        "get_chat_request_status"
            | "resolve_approval"
            | "resolve_install_approval"
            | "cancel_chat_message"
            | "cancel_chat_audio"
            | "cancel_chat_speech"
            | "resolve_llm_oauth_prompt"
            | "cancel_llm_oauth"
            | "cancel_mcp_connect"
            | "cancel_mcp_sign_in"
    ) {
        None
    } else {
        if state.active_commands.fetch_add(1, Ordering::Acquire) >= MAX_CONCURRENT_COMMANDS {
            state.active_commands.fetch_sub(1, Ordering::Release);
            return json_response(
                429,
                json!({ "error": "too many host commands are already running" }),
                origin.as_deref(),
            );
        }
        Some(ActiveCommandGuard(state.clone()))
    };
    let arguments = match read_json_body::<Map<String, Value>>(body).await {
        Ok(arguments) => arguments,
        Err(failure) => return auth_failure_response(failure, origin.as_deref()),
    };
    let result = run_command(
        state.host.clone(),
        state.events.clone(),
        active_command,
        command.to_string(),
        arguments,
    )
    .await;
    match result {
        Ok(value) => json_response(200, value, origin.as_deref()),
        Err(error) => {
            let mut body = json!(error);
            body["error"] = Value::String(error.message);
            json_response(400, body, origin.as_deref())
        }
    }
}

/// Routines must run before any browser connects. Bootstrapping startup apps
/// is what starts the scheduler, so do it here when routines exist.
pub(crate) async fn start_background_routines(host: Arc<crate::Host>) -> Result<(), String> {
    if crate::routines::list(&host.routines)?.is_empty() {
        return Ok(());
    }
    crate::bootstrap_startup_apps(crate::HostState::direct(&host)).await
}

pub fn run_from_env() -> Result<(), String> {
    let bind = std::env::var("HOST_REMOTE_BIND").unwrap_or_else(|_| DEFAULT_BIND.into());
    let requested: SocketAddr = bind
        .parse()
        .map_err(|_| format!("invalid HOST_REMOTE_BIND address: {bind}"))?;
    if !requested.ip().is_loopback()
        && !std::env::var("HOST_REMOTE_ALLOW_INSECURE_HTTP")
            .map(|value| value.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    {
        return Err(
            "non-loopback HTTP requires TLS termination; set HOST_REMOTE_ALLOW_INSECURE_HTTP=true only on a trusted private network"
                .into(),
        );
    }
    let current_dir = std::env::current_dir().map_err(|error| error.to_string())?;
    let default_root = backend_default_root(std::env::var_os("KESTRAL_DATA_DIR"), current_dir);
    let registry_lock = crate::kernel_state::ProfileRegistryLock::acquire(&default_root)?;
    let host_paths = HostPaths::resolve_startup(default_root)?;
    let profile_lock = crate::kernel_state::ProfileLock::acquire_for_startup(
        host_paths.kernel_state_path(),
        registry_lock,
    )?;
    crate::portable::apply_pending(&host_paths)?;
    crate::profile_migration::run(&host_paths)?;
    let reset_applied = crate::system_reset::apply_pending(&host_paths)?;
    if std::env::var_os("KESTRAL_WORKER_RESOURCE_DIR").is_none() {
        if let Some(resource_dir) = std::env::var_os("HOST_RESOURCE_DIR") {
            std::env::set_var("KESTRAL_WORKER_RESOURCE_DIR", resource_dir);
        }
    }
    let allowed_origin = std::env::var("HOST_REMOTE_ORIGIN")
        .map_err(|_| "HOST_REMOTE_ORIGIN is required for backend-only mode".to_string())?;
    let auth = RemoteOwnerAuth::open(
        host_paths.remote_owner_auth_path(),
        host_paths.remote_owner_pairing_path(),
        &allowed_origin,
        std::env::var("HOST_REMOTE_RP_ID").ok().as_deref(),
    )?;
    let allowed_origin = auth.origin().to_string();
    let pending = Arc::new(PendingApprovals::default());
    let notices = Arc::new(Mutex::new(
        TrustedNoticeStore::new(host_paths.notices_path().to_path_buf())
            .map_err(|error| error.to_string())?,
    ));
    let events = Arc::new(RemoteEventHub::default());
    let sources = Arc::new(ApprovalSources::default());
    let chrome = Arc::new(RemoteChrome {
        sources: sources.clone(),
        pending: pending.clone(),
        notices: notices.clone(),
        events: events.clone(),
        next_request_id: AtomicU64::new(0),
    });
    let host = crate::build_host_with_lock(host_paths, profile_lock, chrome, pending, notices)?;
    host.completed_reset.record(reset_applied);
    sources.attach(host.file_resources.clone());
    let oauth_events = events.clone();
    host.oauth
        .set_publisher(Arc::new(move |event| oauth_events.publish_oauth(event)))?;
    host.mcp_sign_ins
        .use_page(format!("{allowed_origin}{MCP_SIGN_IN_PATH}"));
    let state = Arc::new(ServerState {
        host,
        events,
        auth: Mutex::new(auth),
        auth_revision: tokio::sync::watch::channel(0).0,
        allowed_origin,
        active_commands: AtomicUsize::new(0),
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("build remote API runtime failed: {error}"))?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(requested)
            .await
            .map_err(|error| format!("remote API failed to bind {bind}: {error}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|error| format!("read remote API listen address failed: {error}"))?;
        eprintln!("Kestral backend listening on http://{local_addr}");
        let host = state.host.clone();
        tokio::spawn(async move {
            if let Err(error) = start_background_routines(host).await {
                eprintln!("Background routine startup failed: {error}");
            }
        });
        let app = Router::new().fallback(handle_request).with_state(state);
        axum::serve(listener, app)
            .await
            .map_err(|error| format!("remote API server failed: {error}"))
    })
}

pub fn create_owner_pairing_code_from_env() -> Result<(), String> {
    let current_dir = std::env::current_dir().map_err(|error| error.to_string())?;
    let default_root = backend_default_root(std::env::var_os("KESTRAL_DATA_DIR"), current_dir);
    let host_paths = HostPaths::resolve_startup(default_root)?;
    let code = crate::remote_auth::create_pairing_code(&host_paths.remote_owner_pairing_path())?;
    println!("Kestral owner pairing code (valid for 10 minutes): {code}");
    Ok(())
}

pub fn reset_owner_authentication_from_env() -> Result<(), String> {
    let current_dir = std::env::current_dir().map_err(|error| error.to_string())?;
    let default_root = backend_default_root(std::env::var_os("KESTRAL_DATA_DIR"), current_dir);
    let registry_lock =
        crate::kernel_state::ProfileRegistryLock::acquire(&default_root).map_err(|error| {
            format!("stop the backend before resetting owner authentication: {error}")
        })?;
    let host_paths = HostPaths::resolve_startup(default_root)?;
    let _profile_lock = crate::kernel_state::ProfileLock::acquire_for_startup(
        host_paths.kernel_state_path(),
        registry_lock,
    )
    .map_err(|error| format!("stop the backend before resetting owner authentication: {error}"))?;
    crate::profile_migration::run(&host_paths)?;
    let auth_path = host_paths.remote_owner_auth_path();
    if !auth_path.exists() {
        return Err("no remote owner passkeys are registered for this profile".into());
    }
    let pairing_path = host_paths.remote_owner_pairing_path();
    match std::fs::remove_file(pairing_path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("remove remote owner pairing code failed: {error}")),
    }
    std::fs::remove_file(&auth_path)
        .map_err(|error| format!("remove remote owner passkeys failed: {error}"))?;
    println!("Removed every remote owner passkey. Start the backend and pair a new browser.");
    Ok(())
}

#[cfg(test)]
mod tests;
