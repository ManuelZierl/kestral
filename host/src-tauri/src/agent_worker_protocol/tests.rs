use super::*;

struct FakeBridge;

impl AgentHostBridge for FakeBridge {
    fn generate(
        &self,
        _request: AgentLlmRequest,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<LlmResponse, String> {
        Ok(LlmResponse {
            message: ChatMessage {
                role: "assistant".into(),
                content: "hello from the real worker".into(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            },
            reasoning: None,
            usage: None,
            provider_metrics: None,
            finish_reason: "stop".into(),
        })
    }

    fn invoke_tool(
        &self,
        _tool_name: &str,
        _arguments: JsonObject,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<ToolInvocationOutcome, String> {
        Err("no tool expected".into())
    }
}

struct UsageBridge;

impl AgentHostBridge for UsageBridge {
    fn generate(
        &self,
        _request: AgentLlmRequest,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<LlmResponse, String> {
        Ok(LlmResponse {
            message: ChatMessage {
                role: "assistant".into(),
                content: "usage stays host-side".into(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            },
            reasoning: None,
            usage: Some(crate::llm_client::Usage {
                prompt_tokens: Some(1),
                completion_tokens: Some(2),
                total_tokens: Some(3),
                cache_read_tokens: None,
                cache_write_tokens: None,
                cost: None,
            }),
            provider_metrics: None,
            finish_reason: "stop".into(),
        })
    }

    fn invoke_tool(
        &self,
        _tool_name: &str,
        _arguments: JsonObject,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<ToolInvocationOutcome, String> {
        Err("no tool expected".into())
    }
}

#[test]
fn worker_events_reject_unknown_fields() {
    let error = serde_json::from_str::<AgentWorkerEvent>(
        r#"{"type":"ready","protocol_version":1,"credential":"no"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("unknown field `credential`"));
}

#[test]
fn agent_apps_reuse_provider_runtime() {
    let root = env::temp_dir().join(format!("agent-worker-client-{}", Uuid::new_v4()));
    let manifest = root.join("host/src-tauri");
    let node = root
        .join("host/provider-worker/runtime")
        .join(if cfg!(windows) { "node.exe" } else { "node" });
    std::fs::create_dir_all(node.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&manifest).unwrap();
    std::fs::write(&node, b"node").unwrap();

    let resolved = resolve_agent_node(&manifest, root.join("target/host"), None).unwrap();

    assert_eq!(resolved, node);
    std::fs::remove_dir_all(root).unwrap();
}

struct WorkerFixture {
    paths: WorkerPaths,
    root: PathBuf,
}

impl WorkerFixture {
    fn new() -> Self {
        let root = env::temp_dir().join(format!("agent-worker-fixture-{}", Uuid::new_v4()));
        let worker = root.join("worker.mjs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            &worker,
            r#"import { createInterface } from "node:readline";

function send(message) {
  process.stdout.write(`${JSON.stringify(message)}\n`);
}

send({ type: "ready", protocol_version: 1 });
const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  const command = JSON.parse(line);
  if (command.command === "agent-run") {
    send({
      type: "llm-request",
      request_id: command.request_id,
      call_id: "fixture-call",
      model: command.model ?? "fixture-model",
      messages: command.messages,
      tools: command.tools,
      reasoning: command.reasoning,
    });
  } else if (command.command === "llm-completed") {
    if (Object.hasOwn(command.response, "usage")) {
      send({ type: "failed", request_id: command.request_id, code: "usage-leak", message: "host-only usage crossed the worker boundary" });
      return;
    }
    send({
      type: "completed",
      request_id: command.request_id,
      text: command.response.message.content,
      reasoning: command.response.reasoning,
      finish_reason: command.response.finish_reason,
      turns: 1,
      transcript: [command.response.message],
    });
  } else if (command.command === "shutdown") {
    send({ type: "acknowledged", request_id: command.request_id, command: "shutdown" });
    process.exit(0);
  }
});
"#,
        )
        .unwrap();
        let paths = resolve_package_agent_worker_paths(worker).unwrap();
        Self { paths, root }
    }
}

impl Drop for WorkerFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn agent_worker_protocol_round_trips_model_calls_without_credentials() {
    let fixture = WorkerFixture::new();
    let result = run_agent_job_with_paths(
        fixture.paths.clone(),
        1,
        AgentJob {
            system_prompt: Some("Reply briefly".into()),
            messages: vec![ChatMessage {
                role: "user".into(),
                content: "hello".into(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            }],
            tools: vec![],
            model: None,
            reasoning: None,
            max_turns: 2,
            max_duration: Duration::from_secs(60),
        },
        &FakeBridge,
        &ProgressReporter::default(),
        &|| false,
    )
    .unwrap();

    assert_eq!(result.text, "hello from the real worker");
    assert_eq!(result.turns, 1);
}

#[test]
fn agent_worker_protocol_does_not_receive_host_only_usage() {
    let fixture = WorkerFixture::new();
    let result = run_agent_job_with_paths(
        fixture.paths.clone(),
        1,
        AgentJob {
            system_prompt: None,
            messages: vec![ChatMessage {
                role: "user".into(),
                content: "hello".into(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            }],
            tools: vec![],
            model: None,
            reasoning: None,
            max_turns: 2,
            max_duration: Duration::from_secs(60),
        },
        &UsageBridge,
        &ProgressReporter::default(),
        &|| false,
    )
    .unwrap();

    assert_eq!(result.text, "usage stays host-side");
}

/// A worker whose behavior after `ready` is the given `handle(command, send)`.
fn scripted_worker(protocol_version: u32, handle: &str) -> WorkerFixture {
    let root = env::temp_dir().join(format!("agent-worker-script-{}", Uuid::new_v4()));
    let worker = root.join("worker.mjs");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        &worker,
        format!(
            r#"import {{ createInterface }} from "node:readline";
const send = message => process.stdout.write(JSON.stringify(message) + "\n");
const completed = (request_id, text) => send({{ type: "completed", request_id, text, finish_reason: "stop", turns: 1, transcript: [] }});
let job;
send({{ type: "ready", protocol_version: {protocol_version} }});
createInterface({{ input: process.stdin }}).on("line", line => {{
  const command = JSON.parse(line);
  if (command.command === "shutdown") {{
    send({{ type: "acknowledged", request_id: command.request_id, command: "shutdown" }});
    process.exit(0);
  }}
  {handle}
}});
"#
        ),
    )
    .unwrap();
    let paths = resolve_package_agent_worker_paths(worker).unwrap();
    WorkerFixture { paths, root }
}

struct DecidingBridge(ActionDecision);

impl AgentHostBridge for DecidingBridge {
    fn generate(
        &self,
        _request: AgentLlmRequest,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<LlmResponse, String> {
        Err("no model call expected".into())
    }

    fn invoke_tool(
        &self,
        _tool_name: &str,
        _arguments: JsonObject,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<ToolInvocationOutcome, String> {
        Err("no tool expected".into())
    }

    fn approve_action(
        &self,
        action: JsonObject,
        _timeout: Duration,
    ) -> Result<ActionDecision, String> {
        assert_eq!(action["command"], "make");
        Ok(self.0.clone())
    }
}

fn run_script(
    protocol_version: u32,
    fixture: &WorkerFixture,
    bridge: &dyn AgentHostBridge,
    progress: &ProgressReporter,
) -> Result<AgentResult, String> {
    run_agent_job_with_paths(
        fixture.paths.clone(),
        protocol_version,
        AgentJob {
            system_prompt: None,
            messages: vec![],
            tools: vec![],
            model: None,
            reasoning: None,
            max_turns: 1,
            max_duration: Duration::from_secs(60),
        },
        bridge,
        progress,
        &|| false,
    )
}

const ASKS_ONCE: &str = r#"
  if (command.command === "agent-run") {
    job = command.request_id;
    send({ type: "approval-request", request_id: job, approval_id: "a1", action: { title: "Build", kind: "execute", command: "make" } });
  } else if (command.command === "approval-result" && command.target_request_id === job && command.approval_id === "a1") {
    completed(job, command.approved ? "ran" : `stopped: ${command.message}`);
  }"#;

#[test]
fn a_native_action_waits_for_the_host_decision() {
    let fixture = scripted_worker(2, ASKS_ONCE);
    let run = |decision| {
        run_script(
            2,
            &fixture,
            &DecidingBridge(decision),
            &ProgressReporter::default(),
        )
        .unwrap()
        .text
    };
    assert_eq!(run(ActionDecision::Approved), "ran");
    assert_eq!(
        run(ActionDecision::Rejected("no grant".into())),
        "stopped: no grant"
    );
}

#[test]
fn a_bridge_without_mediation_rejects_native_actions() {
    let fixture = scripted_worker(2, ASKS_ONCE);
    let result = run_script(2, &fixture, &FakeBridge, &ProgressReporter::default()).unwrap();
    assert_eq!(
        result.text,
        "stopped: native actions are not supported here"
    );
}

#[test]
fn text_deltas_reach_chat_as_one_stream() {
    let fixture = scripted_worker(
        2,
        r#"
  if (command.command === "agent-run") {
    for (const text of ["Hel", "lo"]) send({ type: "text-delta", request_id: command.request_id, text });
    completed(command.request_id, "Hello");
  }"#,
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let sink = seen.clone();
    let progress = ProgressReporter::new(move |value| sink.lock().unwrap().push(value));
    let result = run_script(2, &fixture, &FakeBridge, &progress).unwrap();
    assert_eq!(result.text, "Hello");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            json!({"kind": "llm-stream-start"}),
            json!({"kind": "llm-stream-delta", "content": "Hel", "reasoning": ""}),
            json!({"kind": "llm-stream-delta", "content": "lo", "reasoning": ""}),
        ]
    );
}

#[test]
fn a_worker_is_held_to_the_protocol_its_package_declared() {
    let newer = scripted_worker(2, "");
    let error = run_script(1, &newer, &FakeBridge, &ProgressReporter::default()).unwrap_err();
    assert!(error.contains("declares 1"), "{error}");

    let older = scripted_worker(1, ASKS_ONCE);
    let error = run_script(1, &older, &FakeBridge, &ProgressReporter::default()).unwrap_err();
    assert!(error.contains("unexpected event"), "{error}");
}

#[test]
fn an_account_capability_runs_in_its_own_worker() {
    let fixture = scripted_worker(
        2,
        r#"
  if (command.command === "invoke" && command.capability === "agent.account-status") {
    send({ type: "result", request_id: command.request_id, output: { state: "signed-out", billing_source: "unknown" } });
  } else if (command.command === "invoke" && command.capability === "agent.connect") {
    send({ type: "failed", request_id: command.request_id, code: "x", message: "No browser" });
  }"#,
    );
    let invoke = |capability: &str, timeout, cancelled: bool| {
        invoke_worker_capability(fixture.paths.clone(), 2, capability, timeout, &|| cancelled)
    };
    let long = Duration::from_secs(30);
    assert_eq!(
        invoke("agent.account-status", long, false).unwrap()["state"],
        "signed-out"
    );
    assert_eq!(
        invoke("agent.connect", long, false).unwrap_err(),
        "No browser"
    );
    let error = invoke("agent.disconnect", Duration::from_secs(1), false).unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    let error = invoke("agent.disconnect", long, true).unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
}
