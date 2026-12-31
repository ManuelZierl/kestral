//! Credential-free bridge to an invocation-scoped agent worker.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use app_host_kernel::ids::{AppId, CapabilityName};
use app_host_kernel::invocation::ProgressReporter;
use app_host_kernel::primitives::capability::CapabilityEffect;
use app_host_kernel::primitives::grant::GrantCondition;
use app_host_kernel::JsonObject;
use mcp_adapter::stdio::SandboxedProcess;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::agent_worker::WorkerIsolation;
use crate::llm_client::{ChatMessage, LlmResponse, ToolDefinition};
use crate::node_worker::{NodeWorkerProcess, WorkerPaths};

/// An engine that would silently answer without the images is not started.
pub(crate) const IMAGES_UNSUPPORTED: &str = "agent worker cannot read images";
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Trusted chrome waits five minutes for an answer.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(310);
const CANCEL_GRACE: Duration = Duration::from_secs(1);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone)]
pub(crate) struct AgentJob {
    pub(crate) system_prompt: Option<String>,
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) tools: Vec<ToolDefinition>,
    /// Contract of each tool, by tool name. Sent only to a worker that asks.
    pub(crate) tool_contracts: BTreeMap<String, ToolContract>,
    pub(crate) model: Option<String>,
    pub(crate) reasoning: Option<String>,
    pub(crate) max_turns: u8,
    pub(crate) max_duration: Duration,
}

/// What the initiating app may do with one tool, as facts from the kernel. The
/// worker can plan with them; they grant nothing and are checked again on use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ToolContract {
    pub(crate) provider: AppId,
    pub(crate) capability: CapabilityName,
    pub(crate) effect: CapabilityEffect,
    /// The least interactive condition among the live grants for this tool.
    pub(crate) condition: GrantCondition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) output_schema: Option<JsonObject>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AgentResult {
    pub(crate) text: String,
    pub(crate) reasoning: Option<String>,
    pub(crate) finish_reason: AgentFinishReason,
    pub(crate) turns: u32,
    #[serde(default)]
    pub(crate) transcript: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum AgentFinishReason {
    Stop,
    MaxTurns,
}

#[derive(Debug, Clone)]
pub(crate) struct AgentLlmRequest {
    pub(crate) model: String,
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) tools: Vec<ToolDefinition>,
    pub(crate) reasoning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ToolInvocationOutcome {
    Completed(String),
    Refused(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActionDecision {
    Approved,
    Rejected(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolInvocation {
    pub(crate) outcome: ToolInvocationOutcome,
    /// The complete result, unless it is too large to pass on.
    pub(crate) value: Option<Value>,
    /// Whether provider code may have been entered. `false` is a guarantee.
    pub(crate) dispatched: bool,
}

pub(crate) trait AgentHostBridge: Send + Sync {
    fn generate(
        &self,
        request: AgentLlmRequest,
        timeout: Duration,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<LlmResponse, String>;

    fn invoke_tool(
        &self,
        tool_name: &str,
        arguments: JsonObject,
        timeout: Duration,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<ToolInvocation, String>;

    /// Decide one native action of the engine before it runs. Rejected unless
    /// the bridge can route it through grants and trusted chrome.
    fn approve_action(
        &self,
        _action: JsonObject,
        _timeout: Duration,
    ) -> Result<ActionDecision, String> {
        Ok(ActionDecision::Rejected(
            "native actions are not supported here".into(),
        ))
    }

    /// Total time callbacks spent waiting in the routine approval inbox. The
    /// routine's own deadline bounds it, so it does not use up the agent's.
    fn approval_wait(&self) -> Duration {
        Duration::ZERO
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "kebab-case", deny_unknown_fields)]
enum AgentWorkerCommand {
    AgentRun {
        request_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        system_prompt: Option<String>,
        messages: Vec<ChatMessage>,
        tools: Vec<ToolDefinition>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tool_contracts: Option<BTreeMap<String, ToolContract>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        max_turns: u8,
    },
    ToolResult {
        request_id: String,
        target_request_id: String,
        tool_call_id: String,
        outcome: ToolOutcomeKind,
        content: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        dispatched: Option<bool>,
    },
    LlmCompleted {
        request_id: String,
        call_id: String,
        response: AgentWorkerLlmResponse,
    },
    LlmFailed {
        request_id: String,
        call_id: String,
        message: String,
    },
    ApprovalResult {
        request_id: String,
        target_request_id: String,
        approval_id: String,
        approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Invoke {
        request_id: String,
        capability: String,
    },
    Cancel {
        request_id: String,
        target_request_id: String,
    },
    Shutdown {
        request_id: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ToolOutcomeKind {
    Completed,
    Refused,
    Failed,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentWorkerLlmResponse {
    message: ChatMessage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning: Option<String>,
    finish_reason: String,
}

impl From<LlmResponse> for AgentWorkerLlmResponse {
    fn from(response: LlmResponse) -> Self {
        Self {
            message: response.message,
            reasoning: response.reasoning,
            finish_reason: response.finish_reason,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
enum AgentWorkerEvent {
    Ready {
        protocol_version: u32,
        #[serde(default)]
        tool_contracts: bool,
        /// The worker passes `images` of user messages on to its model calls.
        #[serde(default)]
        images: bool,
    },
    LlmRequest {
        request_id: String,
        call_id: String,
        model: String,
        messages: Vec<ChatMessage>,
        tools: Vec<ToolDefinition>,
        #[serde(default)]
        reasoning: Option<String>,
    },
    ToolRequest {
        request_id: String,
        tool_call_id: String,
        tool_name: String,
        arguments: JsonObject,
    },
    AgentEvent {
        request_id: String,
        event: String,
        #[serde(default)]
        tool_call_id: Option<String>,
        #[serde(default)]
        tool_name: Option<String>,
    },
    TextDelta {
        request_id: String,
        text: String,
    },
    ApprovalRequest {
        request_id: String,
        approval_id: String,
        action: JsonObject,
    },
    Result {
        request_id: String,
        output: JsonObject,
    },
    Completed {
        request_id: String,
        text: String,
        #[serde(default)]
        reasoning: Option<String>,
        finish_reason: AgentFinishReason,
        turns: u32,
        transcript: Vec<ChatMessage>,
    },
    Failed {
        request_id: String,
        code: String,
        message: String,
    },
    Acknowledged {
        request_id: String,
        command: AcknowledgedCommand,
        #[serde(default)]
        target_request_id: Option<String>,
    },
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum AcknowledgedCommand {
    Cancel,
    Shutdown,
}

/// One packaged worker: its files, the protocol its package declares, and how
/// it is confined.
pub(crate) struct PackageWorker {
    pub(crate) paths: WorkerPaths,
    pub(crate) protocol_version: u32,
    pub(crate) isolation: WorkerIsolation,
}

pub(crate) fn run_agent_job(
    package: &PackageWorker,
    job: AgentJob,
    bridge: &dyn AgentHostBridge,
    progress: &ProgressReporter,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<AgentResult, String> {
    let started = Instant::now();
    let deadline = || started + job.max_duration + bridge.approval_wait();
    let (mut worker, wants) = spawn_ready_worker(package)?;
    if !wants.images
        && job
            .messages
            .iter()
            .any(|message| !message.images.is_empty())
    {
        return Err(IMAGES_UNSUPPORTED.into());
    }

    let request_id = Uuid::new_v4().to_string();
    send_until(
        &mut worker,
        &AgentWorkerCommand::AgentRun {
            request_id: request_id.clone(),
            system_prompt: job.system_prompt,
            messages: job.messages,
            tools: job.tools,
            tool_contracts: wants.tool_contracts.then_some(job.tool_contracts),
            model: job.model,
            reasoning: job.reasoning,
            max_turns: job.max_turns,
        },
        deadline(),
        is_cancelled,
    )?;
    let mut idle_deadline = Instant::now() + IDLE_TIMEOUT;
    let mut cancellation_sent = false;
    let mut streaming = false;
    loop {
        if is_cancelled() && !cancellation_sent {
            send(
                &mut worker,
                &AgentWorkerCommand::Cancel {
                    request_id: Uuid::new_v4().to_string(),
                    target_request_id: request_id.clone(),
                },
            )?;
            cancellation_sent = true;
            idle_deadline = Instant::now() + CANCEL_GRACE;
        }
        let now = Instant::now();
        let total_deadline = deadline();
        let total_remaining = total_deadline.saturating_duration_since(now);
        if total_remaining.is_zero() {
            return Err("agent request duration limit exceeded".into());
        }
        let idle_remaining = idle_deadline.saturating_duration_since(now);
        if idle_remaining.is_zero() {
            return Err(if cancellation_sent {
                "agent request cancelled".into()
            } else {
                "agent worker idle timeout".into()
            });
        }
        let Some(event) =
            worker.try_recv(idle_remaining.min(total_remaining).min(POLL_INTERVAL))?
        else {
            continue;
        };
        if cancellation_sent {
            continue;
        }
        idle_deadline = Instant::now() + IDLE_TIMEOUT;
        match event {
            AgentWorkerEvent::LlmRequest {
                request_id: event_request_id,
                call_id,
                model,
                messages,
                tools,
                reasoning,
            } if event_request_id == request_id => {
                let response = bridge.generate(
                    AgentLlmRequest {
                        model,
                        messages,
                        tools,
                        reasoning,
                    },
                    crate::llm_client::INVOCATION_TIMEOUT
                        .min(total_deadline.saturating_duration_since(Instant::now())),
                    is_cancelled,
                );
                let command = match response {
                    Ok(response) => AgentWorkerCommand::LlmCompleted {
                        request_id: request_id.clone(),
                        call_id,
                        response: response.into(),
                    },
                    Err(message) => AgentWorkerCommand::LlmFailed {
                        request_id: request_id.clone(),
                        call_id,
                        message,
                    },
                };
                send_until(&mut worker, &command, deadline(), is_cancelled)?;
                idle_deadline = Instant::now() + IDLE_TIMEOUT;
            }
            AgentWorkerEvent::ToolRequest {
                request_id: event_request_id,
                tool_call_id,
                tool_name,
                arguments,
            } if event_request_id == request_id => {
                let invocation = bridge.invoke_tool(
                    &tool_name,
                    arguments,
                    IDLE_TIMEOUT.min(total_deadline.saturating_duration_since(Instant::now())),
                    is_cancelled,
                )?;
                let (outcome, content) = match invocation.outcome {
                    ToolInvocationOutcome::Completed(content) => {
                        (ToolOutcomeKind::Completed, content)
                    }
                    ToolInvocationOutcome::Refused(content) => (ToolOutcomeKind::Refused, content),
                    ToolInvocationOutcome::Failed(content) => (ToolOutcomeKind::Failed, content),
                };
                send_until(
                    &mut worker,
                    &AgentWorkerCommand::ToolResult {
                        request_id: Uuid::new_v4().to_string(),
                        target_request_id: request_id.clone(),
                        tool_call_id,
                        outcome,
                        content,
                        value: invocation.value.filter(|_| wants.tool_contracts),
                        dispatched: wants.tool_contracts.then_some(invocation.dispatched),
                    },
                    deadline(),
                    is_cancelled,
                )?;
                idle_deadline = Instant::now() + IDLE_TIMEOUT;
            }
            AgentWorkerEvent::AgentEvent {
                request_id: event_request_id,
                event,
                tool_call_id,
                tool_name,
            } if event_request_id == request_id => {
                progress.report(json!({
                    "kind": "agent-event",
                    "event": event,
                    "tool_call_id": tool_call_id,
                    "tool_name": tool_name,
                }));
            }
            AgentWorkerEvent::TextDelta {
                request_id: event_request_id,
                text,
            } if event_request_id == request_id && package.protocol_version >= 2 => {
                if !streaming {
                    progress.report(json!({"kind": "llm-stream-start"}));
                    streaming = true;
                }
                progress.report(json!({
                    "kind": "llm-stream-delta",
                    "content": text,
                    "reasoning": "",
                }));
            }
            AgentWorkerEvent::ApprovalRequest {
                request_id: event_request_id,
                approval_id,
                action,
            } if event_request_id == request_id && package.protocol_version >= 2 => {
                let decision = bridge.approve_action(
                    action,
                    APPROVAL_TIMEOUT.min(total_deadline.saturating_duration_since(Instant::now())),
                );
                // Let the loop send the ordinary cancel: the worker still has
                // to stop its own engine cleanly.
                if is_cancelled() {
                    continue;
                }
                let (approved, message) = match decision? {
                    ActionDecision::Approved => (true, None),
                    ActionDecision::Rejected(message) => (false, Some(message)),
                };
                send_until(
                    &mut worker,
                    &AgentWorkerCommand::ApprovalResult {
                        request_id: Uuid::new_v4().to_string(),
                        target_request_id: request_id.clone(),
                        approval_id,
                        approved,
                        message,
                    },
                    deadline(),
                    is_cancelled,
                )?;
                // The owner's thinking time is not worker idleness.
                idle_deadline = Instant::now() + IDLE_TIMEOUT;
            }
            AgentWorkerEvent::Completed {
                request_id: event_request_id,
                text,
                reasoning,
                finish_reason,
                turns,
                transcript,
            } if event_request_id == request_id => {
                let result = AgentResult {
                    text,
                    reasoning,
                    finish_reason,
                    turns,
                    transcript,
                };
                // The reply is already fully received. A slow or failed
                // graceful shutdown must not discard it — `NodeWorkerProcess`
                // force-kills any lingering child on drop.
                let _ = shutdown(&mut worker);
                return Ok(result);
            }
            AgentWorkerEvent::Failed {
                request_id: event_request_id,
                code,
                message,
            } if event_request_id == request_id => return Err(format!("{code}: {message}")),
            AgentWorkerEvent::Acknowledged {
                command: AcknowledgedCommand::Cancel,
                target_request_id: Some(target),
                ..
            } if target == request_id => {}
            _ => return Err("agent worker emitted an unexpected event".into()),
        }
    }
}

/// What a worker asked for in its `ready` event.
struct WorkerWishes {
    tool_contracts: bool,
    images: bool,
}

/// Start a worker and require the exact protocol its package declared.
fn spawn_ready_worker(
    package: &PackageWorker,
) -> Result<(NodeWorkerProcess<AgentWorkerEvent>, WorkerWishes), String> {
    let declared = package.protocol_version;
    let worker = spawn_worker(&package.paths, &package.isolation)?;
    match worker.recv(READY_TIMEOUT)? {
        AgentWorkerEvent::Ready {
            protocol_version,
            tool_contracts,
            images,
        } if protocol_version == declared => Ok((
            worker,
            WorkerWishes {
                tool_contracts,
                images,
            },
        )),
        AgentWorkerEvent::Ready {
            protocol_version, ..
        } => Err(format!(
            "agent worker speaks protocol version {protocol_version}, but its package declares {declared}"
        )),
        _ => Err("agent worker did not emit ready first".into()),
    }
}

/// Run one reserved capability in its own worker process.
pub(crate) fn invoke_worker_capability(
    package: &PackageWorker,
    capability: &str,
    timeout: Duration,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<JsonObject, String> {
    let deadline = Instant::now() + timeout;
    let (mut worker, _) = spawn_ready_worker(package)?;
    let request_id = Uuid::new_v4().to_string();
    send_until(
        &mut worker,
        &AgentWorkerCommand::Invoke {
            request_id: request_id.clone(),
            capability: capability.to_string(),
        },
        deadline,
        is_cancelled,
    )?;
    loop {
        // Dropping the worker kills its whole process group.
        if is_cancelled() {
            return Err("agent request cancelled".into());
        }
        if Instant::now() >= deadline {
            return Err(format!("{capability} timed out"));
        }
        match worker.try_recv(POLL_INTERVAL)? {
            None => {}
            Some(AgentWorkerEvent::Result {
                request_id: event_request_id,
                output,
            }) if event_request_id == request_id => {
                let _ = shutdown(&mut worker);
                return Ok(output);
            }
            Some(AgentWorkerEvent::Failed {
                request_id: event_request_id,
                message,
                ..
            }) if event_request_id == request_id => return Err(message),
            Some(_) => return Err("agent worker emitted an unexpected event".into()),
        }
    }
}

fn spawn_worker(
    paths: &WorkerPaths,
    isolation: &WorkerIsolation,
) -> Result<NodeWorkerProcess<AgentWorkerEvent>, String> {
    const DISPLAY_NAME: &str = "agent worker";
    match isolation {
        WorkerIsolation::Unsandboxed => NodeWorkerProcess::spawn(paths, DISPLAY_NAME),
        WorkerIsolation::Sandboxed {
            app_id,
            payload_dir,
        } => {
            let process = SandboxedProcess::spawn_worker(
                app_id.as_str(),
                &paths.node,
                &paths.worker,
                payload_dir,
            )
            .map_err(|error| format!("failed to start sandboxed {DISPLAY_NAME}: {error}"))?;
            NodeWorkerProcess::from_sandboxed(process, DISPLAY_NAME)
        }
    }
}

fn send(
    worker: &mut NodeWorkerProcess<AgentWorkerEvent>,
    command: &AgentWorkerCommand,
) -> Result<(), String> {
    send_until(worker, command, Instant::now() + SHUTDOWN_TIMEOUT, &|| {
        false
    })
}

fn send_until(
    worker: &mut NodeWorkerProcess<AgentWorkerEvent>,
    command: &AgentWorkerCommand,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let encoded = serde_json::to_vec(command)
        .map_err(|error| format!("agent worker request serialization failed: {error}"))?;
    serde_json::from_slice::<AgentWorkerCommand>(&encoded)
        .map_err(|error| format!("agent worker request validation failed: {error}"))?;
    worker.send_until(encoded, deadline, cancelled)
}

fn shutdown(worker: &mut NodeWorkerProcess<AgentWorkerEvent>) -> Result<(), String> {
    let request_id = Uuid::new_v4().to_string();
    send(
        worker,
        &AgentWorkerCommand::Shutdown {
            request_id: request_id.clone(),
        },
    )?;
    match worker.recv(SHUTDOWN_TIMEOUT)? {
        AgentWorkerEvent::Acknowledged {
            request_id: event_request_id,
            command: AcknowledgedCommand::Shutdown,
            target_request_id: None,
        } if event_request_id == request_id => worker.wait_for_exit(SHUTDOWN_TIMEOUT),
        _ => Err("agent worker emitted an unexpected shutdown event".into()),
    }
}

pub(crate) fn resolve_package_agent_worker_paths(worker: PathBuf) -> Result<WorkerPaths, String> {
    crate::node_worker::validate_worker_paths(package_node()?, worker, "agent app worker")
}

/// The Node runtime that comes with Kestral, for the code of packages.
pub(crate) fn package_node() -> Result<PathBuf, String> {
    match env::var_os("KESTRAL_AGENT_NODE") {
        Some(node) => Ok(PathBuf::from(node)),
        None => resolve_agent_node(
            Path::new(env!("CARGO_MANIFEST_DIR")),
            env::current_exe()
                .map_err(|error| format!("failed to resolve current executable: {error}"))?,
            env::var_os("KESTRAL_WORKER_RESOURCE_DIR").map(PathBuf::from),
        ),
    }
}

fn resolve_agent_node(
    manifest_dir: &Path,
    current_exe: PathBuf,
    resource_dir: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let node_name = if cfg!(windows) { "node.exe" } else { "node" };
    let repository_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "failed to resolve repository root".to_string())?;
    let source = repository_root
        .join("host/provider-worker/runtime")
        .join(node_name);
    if cfg!(debug_assertions) && source.is_file() {
        return Ok(source);
    }
    Ok(resource_dir
        .unwrap_or_else(|| {
            current_exe
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default()
        })
        .join("provider-worker/runtime")
        .join(node_name))
}

#[cfg(test)]
mod tests;
