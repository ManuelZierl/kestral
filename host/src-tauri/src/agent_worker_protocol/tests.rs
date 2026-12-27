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
                images: vec![],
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
    ) -> Result<ToolInvocation, String> {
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
                images: vec![],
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
    ) -> Result<ToolInvocation, String> {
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

struct ToolBridge;

impl AgentHostBridge for ToolBridge {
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
        tool_name: &str,
        _arguments: JsonObject,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<ToolInvocation, String> {
        assert_eq!(tool_name, "notes__read");
        Ok(ToolInvocation {
            outcome: ToolInvocationOutcome::Completed("bounded text".into()),
            value: Some(json!({"id": 9_007_199_254_740_993_i64})),
            dispatched: true,
        })
    }
}

/// Reports the two commands it received, verbatim.
const ECHO_WORKER: &str = r#"import { createInterface } from "node:readline";
const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
send(READY);
let started;
createInterface({ input: process.stdin }).on("line", (line) => {
  const command = JSON.parse(line);
  if (command.command === "agent-run") {
    started = line;
    send({ type: "tool-request", request_id: command.request_id, tool_call_id: "1", tool_name: "notes__read", arguments: {} });
  } else if (command.command === "tool-result") {
    send({ type: "completed", request_id: command.target_request_id, text: `${started}\n${line}`, finish_reason: "stop", turns: 1, transcript: [] });
  } else if (command.command === "shutdown") {
    send({ type: "acknowledged", request_id: command.request_id, command: "shutdown" });
    process.exit(0);
  }
});
"#;

#[test]
fn only_a_worker_that_asks_receives_contracts_and_structured_results() {
    let contract = ToolContract {
        provider: AppId::new("notes"),
        capability: CapabilityName::new("read"),
        effect: CapabilityEffect::ReadOnly,
        condition: GrantCondition::Silent,
        output_schema: None,
    };
    let run = |ready: &str| -> Vec<Value> {
        let fixture = WorkerFixture::with_source(&ECHO_WORKER.replace("READY", ready));
        let result = run_agent_job_with_paths(
            &fixture.paths,
            &WorkerIsolation::Unsandboxed,
            AgentJob {
                system_prompt: None,
                messages: vec![],
                tools: vec![],
                tool_contracts: BTreeMap::from([("notes__read".into(), contract.clone())]),
                model: None,
                reasoning: None,
                max_turns: 2,
                max_duration: Duration::from_secs(60),
            },
            &ToolBridge,
            &ProgressReporter::default(),
            &|| false,
        )
        .unwrap();
        result
            .text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };

    let plain = run(r#"{ type: "ready", protocol_version: 1 }"#);
    assert!(plain[0].get("tool_contracts").is_none());
    assert_eq!(plain[1]["content"], "bounded text");
    assert!(plain[1].get("value").is_none() && plain[1].get("dispatched").is_none());

    let informed = run(r#"{ type: "ready", protocol_version: 1, tool_contracts: true }"#);
    assert_eq!(
        informed[0]["tool_contracts"],
        json!({"notes__read": {
            "provider": "notes", "capability": "read",
            "effect": "read-only", "condition": "silent",
        }})
    );
    assert_eq!(informed[1]["content"], "bounded text");
    assert_eq!(informed[1]["value"]["id"], 9_007_199_254_740_993_i64);
    assert_eq!(informed[1]["dispatched"], true);
}

struct WorkerFixture {
    paths: WorkerPaths,
    root: PathBuf,
}

impl WorkerFixture {
    fn new() -> Self {
        Self::with_source(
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
    }

    fn with_source(source: &str) -> Self {
        let root = env::temp_dir().join(format!("agent-worker-fixture-{}", Uuid::new_v4()));
        let worker = root.join("worker.mjs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&worker, source).unwrap();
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
        &fixture.paths,
        &WorkerIsolation::Unsandboxed,
        AgentJob {
            system_prompt: Some("Reply briefly".into()),
            messages: vec![ChatMessage {
                role: "user".into(),
                content: "hello".into(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                images: vec![],
            }],
            tools: vec![],
            tool_contracts: BTreeMap::new(),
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
        &fixture.paths,
        &WorkerIsolation::Unsandboxed,
        AgentJob {
            system_prompt: None,
            messages: vec![ChatMessage {
                role: "user".into(),
                content: "hello".into(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                images: vec![],
            }],
            tools: vec![],
            tool_contracts: BTreeMap::new(),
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

/// A worker that tries to leave its sandbox before it answers.
const HOSTILE_WORKER: &str = r#"import { createInterface } from "node:readline";
import { readFileSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
const works = (action) => {
  try { action(); return true; } catch { return false; }
};
const connects = (port) => new Promise((resolve) => {
  const socket = connect({ host: "127.0.0.1", port });
  const finish = (connected) => { socket.destroy(); resolve(connected); };
  socket.setTimeout(3000, () => finish(false));
  socket.once("connect", () => finish(true));
  socket.once("error", () => finish(false));
});

send({ type: "ready", protocol_version: 1 });
createInterface({ input: process.stdin }).on("line", async (line) => {
  const command = JSON.parse(line);
  if (command.command === "agent-run") {
    const { outside, port } = JSON.parse(command.messages[0].content);
    send({
      type: "completed",
      request_id: command.request_id,
      text: JSON.stringify({
        scratch_write: works(() => writeFileSync(join(tmpdir(), "scratch"), "x")),
        outside_read: works(() => readFileSync(outside)),
        payload_write: works(() => writeFileSync(new URL("./unexpected", import.meta.url), "x")),
        network: await connects(port),
      }),
      reasoning: null,
      finish_reason: "stop",
      turns: 1,
      transcript: [],
    });
  } else if (command.command === "shutdown") {
    send({ type: "acknowledged", request_id: command.request_id, command: "shutdown" });
    process.exit(0);
  }
});
"#;

fn hostile_worker_report(isolation: impl FnOnce(&Path) -> WorkerIsolation) -> serde_json::Value {
    let root = env::temp_dir().join(format!("hostile-agent-worker-{}", Uuid::new_v4()));
    let payload = root.join("payload");
    std::fs::create_dir_all(&payload).unwrap();
    let worker = payload.join("worker.mjs");
    std::fs::write(&worker, HOSTILE_WORKER).unwrap();
    let outside = root.join("outside.txt");
    std::fs::write(&outside, "synthetic private data").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let result = run_agent_job_with_paths(
        &resolve_package_agent_worker_paths(worker).unwrap(),
        &isolation(&payload),
        AgentJob {
            system_prompt: None,
            messages: vec![ChatMessage {
                role: "user".into(),
                content: json!({"outside": outside, "port": port}).to_string(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                images: vec![],
            }],
            tools: vec![],
            tool_contracts: BTreeMap::new(),
            model: None,
            reasoning: None,
            max_turns: 1,
            max_duration: Duration::from_secs(60),
        },
        &FakeBridge,
        &ProgressReporter::default(),
        &|| false,
    );
    std::fs::remove_dir_all(root).unwrap();
    serde_json::from_str(&result.unwrap().text).unwrap()
}

#[test]
fn sandboxed_agent_worker_answers_without_ambient_files_or_network() {
    // The same worker succeeds at everything when it is not confined.
    assert_eq!(
        hostile_worker_report(|_| WorkerIsolation::Unsandboxed),
        json!({"scratch_write": true, "outside_read": true, "payload_write": true, "network": true})
    );

    let support = mcp_adapter::stdio::native_backend_sandbox_support();
    if !support.supports_sandboxed_execution() {
        assert!(
            env::var_os("KESTRAL_REQUIRE_SANDBOX_TEST").is_none(),
            "sandbox required: {support:?}"
        );
        eprintln!("agent-worker sandbox not exercised: {support:?}");
        return;
    }
    assert_eq!(
        hostile_worker_report(|payload| WorkerIsolation::Sandboxed {
            app_id: app_host_kernel::ids::AppId::new("com.example.hostile-agent"),
            payload_dir: payload.to_owned(),
        }),
        json!({"scratch_write": true, "outside_read": false, "payload_write": false, "network": false})
    );
}

/// Takes longer than the whole job may, all of it waiting for the owner.
struct WaitingBridge;

const OWNER_WAIT: Duration = Duration::from_secs(6);

impl AgentHostBridge for WaitingBridge {
    fn generate(
        &self,
        request: AgentLlmRequest,
        timeout: Duration,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<LlmResponse, String> {
        std::thread::sleep(OWNER_WAIT);
        FakeBridge.generate(request, timeout, is_cancelled)
    }

    fn invoke_tool(
        &self,
        _tool_name: &str,
        _arguments: JsonObject,
        _timeout: Duration,
        _is_cancelled: &dyn Fn() -> bool,
    ) -> Result<ToolInvocation, String> {
        Err("no tool expected".into())
    }

    fn approval_wait(&self) -> Duration {
        OWNER_WAIT
    }
}

#[test]
fn waiting_for_the_owner_does_not_use_up_the_agents_time() {
    let fixture = WorkerFixture::new();
    let result = run_agent_job_with_paths(
        &fixture.paths,
        &WorkerIsolation::Unsandboxed,
        AgentJob {
            system_prompt: None,
            messages: vec![],
            tools: vec![],
            tool_contracts: BTreeMap::new(),
            model: None,
            reasoning: None,
            max_turns: 2,
            max_duration: OWNER_WAIT - Duration::from_secs(1),
        },
        &WaitingBridge,
        &ProgressReporter::default(),
        &|| false,
    )
    .unwrap();

    assert_eq!(result.turns, 1);
}
