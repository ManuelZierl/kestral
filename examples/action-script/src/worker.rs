//! The `agent-worker` protocol, version 1, as a pure state machine: one input
//! line in, output lines out. See `docs/agent-workers.md`.
//!
//! JSON text crosses this boundary unparsed, so JavaScript never rounds a
//! number on its way between two tools.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::catalog::{signature, Catalog, ToolContract, ToolDefinition};
use crate::compile::compile;
use crate::journal::{Next, Outcome, Run};
use crate::{reject, write, Rejected};

pub const READY: &str = r#"{"type":"ready","protocol_version":1,"tool_contracts":true}"#;

/// What the last user message of `agent.run` asks for, as JSON text.
#[derive(Debug, Deserialize)]
#[serde(tag = "job", rename_all = "kebab-case", deny_unknown_fields)]
enum Job {
    /// List the tools a script may use.
    Tools {
        #[serde(default)]
        local_apps: BTreeSet<String>,
    },
    /// Have the configured model write a script. Runs none of it.
    Write {
        goal: String,
        #[serde(default)]
        local_apps: BTreeSet<String>,
    },
    /// Check a script and open a run. Runs no step.
    Start {
        key: String,
        source: String,
        #[serde(default)]
        local_apps: BTreeSet<String>,
    },
    /// Report where a saved run stands. Runs no step.
    Show {
        journal: String,
        #[serde(default)]
        local_apps: BTreeSet<String>,
    },
    /// Run exactly one step of a saved run.
    Step {
        journal: String,
        operation: String,
        /// Names this try. The report repeats it as `answers`, so a caller
        /// that lost the reply can tell it from an earlier try's.
        attempt: String,
        #[serde(default)]
        repeat: bool,
        #[serde(default)]
        local_apps: BTreeSet<String>,
    },
    /// Run a whole script without checkpoints, for callers that keep no
    /// state. An interrupted run cannot continue.
    Run {
        key: String,
        source: String,
        #[serde(default)]
        local_apps: BTreeSet<String>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "command", rename_all = "kebab-case")]
enum Command {
    AgentRun {
        request_id: String,
        messages: Vec<Value>,
        tools: Vec<ToolDefinition>,
        #[serde(default)]
        tool_contracts: Option<BTreeMap<String, ToolContract>>,
    },
    ToolResult {
        target_request_id: String,
        tool_call_id: String,
        outcome: String,
        content: String,
        #[serde(default)]
        value: Option<Value>,
        #[serde(default)]
        dispatched: Option<bool>,
    },
    LlmCompleted {
        request_id: String,
        response: LlmResponse,
    },
    LlmFailed {
        request_id: String,
        message: String,
    },
    Cancel {
        request_id: String,
        target_request_id: String,
    },
    Shutdown {
        request_id: String,
    },
}

#[derive(Debug, Deserialize)]
struct LlmResponse {
    message: LlmMessage,
}

#[derive(Debug, Deserialize)]
struct LlmMessage {
    content: String,
}

enum Phase {
    Idle,
    Running {
        request_id: String,
        run: Box<Run>,
        operation: String,
        /// The try to answer, or `None` to continue with the whole script.
        attempt: Option<String>,
    },
    Writing {
        request_id: String,
        catalog: Catalog,
        local_apps: BTreeSet<String>,
        messages: Vec<Value>,
        corrected: bool,
    },
}

pub struct Worker {
    phase: Phase,
}

#[derive(Debug, Default, PartialEq)]
pub struct Reply {
    pub lines: Vec<String>,
    /// The host asked for shutdown.
    pub stop: bool,
}

impl Default for Worker {
    fn default() -> Self {
        Self { phase: Phase::Idle }
    }
}

impl Worker {
    pub fn handle(&mut self, line: &str) -> Reply {
        let command = match serde_json::from_str(line) {
            Ok(command) => command,
            // Without a request ID there is nothing to answer to; ending the
            // process fails the invocation visibly.
            Err(_) => {
                return Reply {
                    lines: Vec::new(),
                    stop: true,
                }
            }
        };
        let mut stop = false;
        let lines = match command {
            Command::AgentRun {
                request_id,
                messages,
                tools,
                tool_contracts,
            } => match (&self.phase, tool_contracts) {
                (Phase::Idle, Some(contracts)) => {
                    self.start(request_id, &messages, Catalog::new(tools, contracts))
                }
                (Phase::Idle, None) => vec![failed(
                    &request_id,
                    "this version of Kestral does not describe its tools to agent workers",
                )],
                _ => vec![failed(&request_id, "another request is active")],
            },
            Command::ToolResult {
                target_request_id,
                tool_call_id,
                outcome,
                content,
                value,
                dispatched,
            } => {
                let outcome = match (outcome.as_str(), value, dispatched) {
                    ("completed", Some(result), _) => Outcome::Completed { result },
                    ("completed", None, _) => Outcome::Failed {
                        detail: "The step finished, but its result is too large to keep".into(),
                    },
                    ("refused", _, Some(false)) => Outcome::NotRun { reason: content },
                    _ => Outcome::Failed { detail: content },
                };
                self.tool_result(&target_request_id, &tool_call_id, outcome)
            }
            Command::LlmCompleted {
                request_id,
                response,
            } => self.model_reply(&request_id, &response.message.content),
            Command::LlmFailed {
                request_id,
                message,
            } => {
                self.phase = Phase::Idle;
                vec![failed(&request_id, &message)]
            }
            Command::Cancel {
                request_id,
                target_request_id,
            } => {
                self.phase = Phase::Idle;
                vec![json!({
                    "type": "acknowledged", "request_id": request_id, "command": "cancel",
                    "target_request_id": target_request_id,
                })
                .to_string()]
            }
            Command::Shutdown { request_id } => {
                stop = true;
                vec![json!({
                    "type": "acknowledged", "request_id": request_id, "command": "shutdown",
                })
                .to_string()]
            }
        };
        Reply { lines, stop }
    }

    fn start(&mut self, request_id: String, messages: &[Value], catalog: Catalog) -> Vec<String> {
        let job = messages
            .iter()
            .rev()
            .find(|message| message["role"] == "user")
            .and_then(|message| message["content"].as_str())
            .map(serde_json::from_str::<Job>);
        let job = match job {
            Some(Ok(job)) => job,
            Some(Err(error)) => {
                return vec![failed(
                    &request_id,
                    &format!("not an action-script job: {error}"),
                )]
            }
            None => return vec![failed(&request_id, "the request has no user message")],
        };
        let outcome = match job {
            Job::Tools { local_apps } => Ok(completed(&request_id, &tools(&catalog, &local_apps))),
            Job::Write { goal, local_apps } => {
                let messages = vec![
                    json!({"role": "system", "content": write::system_prompt(&catalog)}),
                    json!({"role": "user", "content": format!("Request: {goal}\nScript:")}),
                ];
                let line = llm_request(&request_id, &messages);
                self.phase = Phase::Writing {
                    request_id: request_id.clone(),
                    catalog,
                    local_apps,
                    messages,
                    corrected: false,
                };
                Ok(line)
            }
            Job::Start {
                key,
                source,
                local_apps,
            } => Run::start(&key, &source, &catalog, &local_apps)
                .and_then(|run| progress(&run, None))
                .map(|report| completed(&request_id, &report)),
            Job::Show {
                journal,
                local_apps,
            } => resume(&journal, &catalog, &local_apps)
                .and_then(|run| progress(&run, None))
                .map(|report| completed(&request_id, &report)),
            Job::Step {
                journal,
                operation,
                attempt,
                repeat,
                local_apps,
            } => resume(&journal, &catalog, &local_apps)
                .and_then(|run| self.dispatch(&request_id, run, &operation, repeat, Some(attempt))),
            Job::Run {
                key,
                source,
                local_apps,
            } => Run::start(&key, &source, &catalog, &local_apps)
                .and_then(|run| self.advance(&request_id, run)),
        };
        vec![outcome.unwrap_or_else(|error| completed(&request_id, &rejected(&error)))]
    }

    /// Ask the host for one step. The run waits in `phase` for the answer.
    fn dispatch(
        &mut self,
        request_id: &str,
        run: Run,
        operation: &str,
        repeat: bool,
        attempt: Option<String>,
    ) -> Result<String, Rejected> {
        let proposal = run.begin(operation, repeat)?;
        let line = json!({
            "type": "tool-request", "request_id": request_id, "tool_call_id": operation,
            "tool_name": proposal.step.tool, "arguments": proposal.arguments,
        })
        .to_string();
        self.phase = Phase::Running {
            request_id: request_id.into(),
            run: Box::new(run),
            operation: operation.into(),
            attempt,
        };
        Ok(line)
    }

    /// Continue a whole-script run, or report where it stands.
    fn advance(&mut self, request_id: &str, run: Run) -> Result<String, Rejected> {
        let next = match run.next()? {
            Next::Step(proposal) if proposal.previous.is_none() => Some(proposal.operation),
            _ => None,
        };
        match next {
            Some(operation) => self.dispatch(request_id, run, &operation, false, None),
            None => Ok(completed(request_id, &progress(&run, None)?)),
        }
    }

    fn tool_result(&mut self, target: &str, call: &str, outcome: Outcome) -> Vec<String> {
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        let Phase::Running {
            request_id,
            mut run,
            operation,
            attempt,
        } = phase
        else {
            return vec![failed(target, "unexpected tool result")];
        };
        if request_id != target || operation != call {
            return vec![failed(target, "unexpected tool result")];
        }
        let line = run.record(outcome).and_then(|()| {
            if attempt.is_none() {
                self.advance(&request_id, *run)
            } else {
                progress(&run, attempt.as_deref()).map(|report| completed(&request_id, &report))
            }
        });
        // The step ran, so "rejected" would wrongly say that nothing happened.
        vec![line.unwrap_or_else(|error| failed(&request_id, &error.0))]
    }

    fn model_reply(&mut self, target: &str, reply: &str) -> Vec<String> {
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        let Phase::Writing {
            request_id,
            catalog,
            local_apps,
            mut messages,
            corrected,
        } = phase
        else {
            return vec![failed(target, "unexpected model reply")];
        };
        if request_id != target {
            return vec![failed(target, "unexpected model reply")];
        }
        let source = write::script(reply);
        let error = compile(&source, &catalog, &local_apps).err();
        if let (Some(error), false) = (&error, corrected) {
            messages.push(json!({"role": "assistant", "content": source}));
            messages.push(json!({"role": "user", "content": write::correction(&error.0)}));
            let line = llm_request(&request_id, &messages);
            self.phase = Phase::Writing {
                request_id,
                catalog,
                local_apps,
                messages,
                corrected: true,
            };
            return vec![line];
        }
        vec![completed(
            &request_id,
            &json!({
                "kind": "written", "source": source, "corrected": corrected,
                "error": error.map(|error| error.0),
            }),
        )]
    }
}

fn resume(
    journal: &str,
    catalog: &Catalog,
    local_apps: &BTreeSet<String>,
) -> Result<Run, Rejected> {
    let journal = serde_json::from_str(journal)
        .map_err(|error| Rejected(format!("the saved run is unreadable: {error}")))?;
    Run::resume(journal, catalog, local_apps)
}

fn tools(catalog: &Catalog, local_apps: &BTreeSet<String>) -> Value {
    let tools: Vec<Value> = catalog
        .tools
        .iter()
        .map(|(alias, tool)| {
            json!({
                "alias": alias, "signature": signature(alias, tool),
                "description": tool.description, "provider": tool.provider,
                "effect": tool.effect, "asks": tool.asks,
                "local": local_apps.contains(&tool.provider),
            })
        })
        .collect();
    json!({"kind": "tools", "tools": tools, "unavailable": catalog.unavailable})
}

fn progress(run: &Run, answers: Option<&str>) -> Result<Value, Rejected> {
    let next = match run.next()? {
        Next::Done(result) => json!({"kind": "done", "result": display(&result)}),
        Next::Step(proposal) => json!({
            "kind": "step",
            "operation": proposal.operation,
            "number": proposal.index + 1,
            "alias": proposal.step.alias,
            "provider": proposal.step.provider,
            "effect": proposal.step.effect,
            "asks": proposal.step.asks,
            "sources": proposal.step.sources,
            "arguments": display(&Value::Object(proposal.arguments)),
            "previous": proposal.previous.map(|outcome| match outcome {
                Outcome::Completed { .. } => unreachable!("a completed step is not next"),
                Outcome::NotRun { reason } => json!({"kind": "not-run", "detail": reason}),
                Outcome::Failed { detail } => json!({"kind": "failed", "detail": detail}),
            }),
        }),
    };
    let steps: Vec<Value> = run
        .plan()
        .steps
        .iter()
        .map(|step| {
            json!({"alias": step.alias, "effect": step.effect, "asks": step.asks, "sources": step.sources})
        })
        .collect();
    let journal = serde_json::to_string(run.journal())
        .or_else(|error| reject(format!("the run cannot be saved: {error}")))?;
    Ok(json!({
        "kind": "progress", "answers": answers, "steps": steps, "next": next, "journal": journal,
    }))
}

/// Indented, unless deep nesting would make that far longer than the value.
fn display(value: &Value) -> String {
    let compact = value.to_string();
    match serde_json::to_string_pretty(value) {
        Ok(pretty) if pretty.len() <= 2 * compact.len() + 1024 => pretty,
        _ => compact,
    }
}

fn rejected(error: &Rejected) -> Value {
    json!({"kind": "rejected", "error": error.0})
}

fn llm_request(request_id: &str, messages: &[Value]) -> String {
    json!({
        "type": "llm-request", "request_id": request_id, "call_id": format!("write-{}", messages.len()),
        "model": "default", "messages": messages, "tools": [],
    })
    .to_string()
}

fn completed(request_id: &str, report: &Value) -> String {
    let text = report.to_string();
    json!({
        "type": "completed", "request_id": request_id, "text": text, "finish_reason": "stop",
        "turns": 1, "transcript": [{"role": "assistant", "content": text}],
    })
    .to_string()
}

fn failed(request_id: &str, message: &str) -> String {
    json!({
        "type": "failed", "request_id": request_id, "code": "action-script", "message": message,
    })
    .to_string()
}
