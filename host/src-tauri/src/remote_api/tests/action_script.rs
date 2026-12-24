//! The built Action Scripts package against a real host: package install, the
//! Node worker, trusted-chrome prompts, a bridged stdio MCP server and a host
//! restart. Build it first: `node examples/action-script/build.mjs`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::Instant;

use super::*;

const APP: &str = "com.ma-zierl.action-script";
const SEND: &str =
    "let person = mcp_people.lookup(\"Anna\");\nreturn mcp_people.send(person.address, \"Hi\");";

/// Two ordinary MCP tools. Writes each call to a file before it answers.
const SERVER: &str = r#"
import { appendFileSync } from "node:fs";
import { createInterface } from "node:readline";
const text = { type: "string" };
const schema = (properties) => ({ type: "object", properties, required: Object.keys(properties), additionalProperties: false });
const tools = [
  { name: "lookup", description: "Find an address", inputSchema: schema({ name: text }), outputSchema: schema({ address: text }) },
  { name: "send", description: "Send a message", inputSchema: schema({ to: text, body: text }), outputSchema: schema({ sent: { type: "boolean" } }) },
];
const send = (id, body) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...body }) + "\n");
const answer = (id, data) => send(id, { result: { content: [{ type: "text", text: JSON.stringify(data) }], structuredContent: data } });
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  if (method === "initialize") send(id, { result: { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "people", version: "1" } } });
  else if (method === "tools/list") send(id, { result: { tools } });
  else {
    appendFileSync(process.argv[2], params.name + "\n");
    if (params.arguments.name === "missing") send(id, { error: { code: -32000, message: "no such person" } });
    else if (params.arguments.body === "crash") process.exit(1);
    else answer(id, params.name === "lookup" ? { address: "anna@example.com" } : { sent: true });
  }
}).on("close", () => process.exit(0));
"#;

/// Approves installs and grants. Answers capability prompts from `answers`;
/// without an answer the prompt stays open.
struct Owner {
    answers: Arc<Mutex<VecDeque<bool>>>,
    prompts: Arc<Mutex<Vec<CapabilityApprovalPrompt>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Owner {
    fn new(pending: Arc<PendingApprovals>) -> Self {
        let answers = Arc::new(Mutex::new(VecDeque::new()));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (answers, prompts, stop) = (answers.clone(), prompts.clone(), stop.clone());
            move || {
                let mut seen = HashSet::new();
                while !stop.load(Ordering::Relaxed) {
                    for request in pending.pending_requests() {
                        match request {
                            ChromeRequest::GrantIssuance { request_id, .. }
                            | ChromeRequest::EventSubscription { request_id, .. } => {
                                let _ = pending.resolve(request_id, true);
                            }
                            ChromeRequest::InstallApproval {
                                request_id, prompt, ..
                            } => {
                                let _ = pending.resolve_install(
                                    request_id,
                                    prompt.event.map(|_| true),
                                    vec![true; prompt.grants.len()],
                                );
                            }
                            ChromeRequest::CapabilityApproval {
                                request_id, prompt, ..
                            } => {
                                if seen.insert(request_id) {
                                    prompts.lock().unwrap().push(prompt);
                                }
                                if let Some(answer) = answers.lock().unwrap().pop_front() {
                                    let _ = pending.resolve(request_id, answer);
                                }
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        Self {
            answers,
            prompts,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

struct Session {
    host: Arc<Host>,
    events: Arc<RemoteEventHub>,
    owner: Owner,
    runtime: tokio::runtime::Runtime,
    binding: Value,
}

struct Fixture {
    root: PathBuf,
    session: Option<Session>,
    attempts: u32,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("action-script-{}", Uuid::new_v4()));
        std::fs::create_dir_all(root.join("profile")).unwrap();
        std::fs::write(root.join("server.mjs"), SERVER).unwrap();
        let mut fixture = Self {
            root,
            session: None,
            attempts: 0,
        };
        fixture.boot();
        let package = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/action-script/dist")
            .canonicalize()
            .expect("run `node examples/action-script/build.mjs` first");
        let inspected = fixture.call("inspect_package", json!({"packageDir": package}));
        assert_eq!(inspected["installable"], true, "{inspected}");
        fixture.call(
            "install_app",
            json!({
                "stagedId": inspected["staged_id"], "packageDigest": inspected["package_digest"],
            }),
        );
        let server = json!({
            "id": "people", "display_name": "People",
            "transport": {
                "kind": "stdio", "command": "node",
                "args": [fixture.root.join("server.mjs"), fixture.log_path()],
            },
        });
        fixture.call("upsert_mcp_server", json!({"server": server}));
        fixture.connect();
        fixture.allow_tools(APP);
        fixture.open();
        fixture
    }

    /// Starts a host on the same profile, as after a restart of Kestral.
    fn boot(&mut self) {
        let events = Arc::new(RemoteEventHub::default());
        let pending = Arc::new(PendingApprovals::default());
        let profile = self.root.join("profile");
        let notices = Arc::new(Mutex::new(
            TrustedNoticeStore::new(profile.join("trusted-notices.json")).unwrap(),
        ));
        let chrome = Arc::new(RemoteChrome {
            sources: Default::default(),
            pending: pending.clone(),
            notices: notices.clone(),
            events: events.clone(),
            next_request_id: AtomicU64::new(0),
        });
        let paths =
            HostPaths::resolve_startup_from(profile, std::iter::empty::<OsString>(), |_| None)
                .unwrap();
        self.session = Some(Session {
            host: build_host(paths, chrome, pending.clone(), notices).unwrap(),
            events,
            owner: Owner::new(pending),
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
            binding: Value::Null,
        });
        self.call("bootstrap_startup_apps", json!({}));
    }

    /// Connects the MCP server. Its tool permissions survive a restart.
    fn connect(&self) {
        self.call(
            "connect_mcp_server",
            json!({"serverId": "people", "allowUnsafeStdio": true}),
        );
    }

    /// Lets `holder` use both tools, asking each time: the only condition
    /// Kestral offers for them without a warning.
    fn allow_tools(&self, holder: &str) {
        for capability in ["lookup", "send"] {
            self.allow(holder, "mcp-people", capability, "requires-approval");
        }
    }

    fn allow(&self, holder: &str, provider: &str, capability: &str, condition: &str) {
        self.call(
            "issue_editor_grant",
            json!({"request": {
                "holder": holder,
                "scope": {
                    "kind": "exact-capability", "provider": provider, "capability": capability,
                },
                "data_scope": {"kind": "none"}, "condition": condition,
                "duration": {"kind": "non-expiring"}, "reason": "test",
                "allow_all_provider_scope": false,
            }}),
        );
    }

    fn open(&mut self) {
        let binding = self.call("open_surface", json!({"appId": APP, "surface": "scripts"}));
        self.session.as_mut().unwrap().binding = binding;
    }

    fn session(&self) -> &Session {
        self.session.as_ref().unwrap()
    }

    fn try_call(&self, command: &str, arguments: Value) -> Result<Value, String> {
        let session = self.session();
        let arguments = arguments.as_object().unwrap().clone();
        // Read commands never wait for the kernel; the shell retries them.
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let result = session.runtime.block_on(dispatch(
                &session.host,
                &session.events,
                command,
                arguments.clone(),
            ));
            match result.map_err(|error| json!(error)) {
                Ok(value) => return Ok(value),
                Err(error) if error["retryable"] == true && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    fn call(&self, command: &str, arguments: Value) -> Value {
        self.try_call(command, arguments)
            .unwrap_or_else(|error| panic!("{command}: {error}"))
    }

    fn action(&self, job: &Value) -> Value {
        json!({
            "binding": self.session().binding,
            "requestId": "r",
            "intent": {
                "capability": {"provider": APP, "capability": "agent.run"},
                "input": {"messages": [{"role": "user", "content": job.to_string()}]},
                "data_scope": {"kind": "none"}, "goal": "Run a script",
            },
        })
    }

    /// One engine job through the app's own surface.
    fn job(&self, job: Value) -> Value {
        let outcome = self.call("submit_action_with_progress", self.action(&job));
        let result = &outcome["result"];
        assert_eq!(result["kind"], "completed", "{result}");
        serde_json::from_str(result["result"]["text"].as_str().unwrap()).unwrap()
    }

    fn start(&self, source: &str) -> Value {
        let report = self.job(json!({"job": "start", "key": "k", "source": source}));
        assert_eq!(report["kind"], "progress", "{report}");
        report
    }

    fn step_job(&mut self, report: &Value, repeat: bool) -> Value {
        self.attempts += 1;
        json!({
            "job": "step", "journal": report["journal"], "operation": report["next"]["operation"],
            "attempt": self.attempts.to_string(), "repeat": repeat,
        })
    }

    fn step(&mut self, report: &Value, answer: bool) -> Value {
        self.session()
            .owner
            .answers
            .lock()
            .unwrap()
            .push_back(answer);
        let job = self.step_job(report, false);
        self.job(job)
    }

    fn prompts(&self) -> Vec<CapabilityApprovalPrompt> {
        self.session().owner.prompts.lock().unwrap().clone()
    }

    fn log_path(&self) -> PathBuf {
        self.root.join("calls")
    }

    /// Names of the tools the MCP server was really asked to run.
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.log_path())
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.session = None;
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "needs the built examples/action-script package"]
fn approval_shows_values_and_a_restart_repeats_no_step() {
    let mut f = Fixture::new();
    let started = f.start(SEND);
    assert!(f.prompts().is_empty() && f.calls().is_empty());

    let looked_up = f.step(&started, true);
    let denied = f.step(&looked_up, false);
    assert_eq!(f.calls(), ["lookup"]);
    assert_eq!(denied["next"]["previous"]["kind"], "not-run");
    let prompt = f.prompts().pop().unwrap();
    assert_eq!(prompt.app_id.as_str(), APP);
    assert_eq!(prompt.capability.capability.as_str(), "send");
    assert_eq!(
        serde_json::from_str::<Value>(&prompt.input_summary).unwrap(),
        json!({"to": "anna@example.com", "body": "Hi"})
    );

    // The app saves its journal, then the whole host goes away.
    let state = json!({"journal": denied["journal"]});
    let binding = f.session().binding.clone();
    f.call(
        "put_surface_state",
        json!({"binding": binding, "key": "run", "expectedRevision": 0, "value": state}),
    );
    f.session = None;
    f.boot();
    f.connect();
    f.open();
    assert!(f.prompts().is_empty(), "nothing continues by itself");

    let binding = f.session().binding.clone();
    let saved = f.call(
        "get_surface_state",
        json!({"binding": binding, "key": "run"}),
    );
    let shown = f.job(json!({"job": "show", "journal": saved["value"]["journal"]}));
    assert_eq!(shown["next"]["operation"], "k-2");
    let sent = f.step(&shown, true);
    assert_eq!(sent["next"]["kind"], "done");
    assert_eq!(f.calls(), ["lookup", "send"]);
    assert_eq!(f.prompts().len(), 1);

    // A lost answer can be found again in the app's own transcripts.
    let artifacts = f.call("list_app_artifacts", json!({"appId": APP}));
    let recovered = artifacts.as_array().unwrap().iter().any(|artifact| {
        let text = artifact["content"][0]["content"].as_str().unwrap();
        let report: Value = serde_json::from_str(text).unwrap();
        report["answers"] == sent["answers"] && report["journal"] == sent["journal"]
    });
    assert!(recovered);
}

#[test]
#[ignore = "needs the built examples/action-script package"]
fn stopping_a_waiting_step_is_prompt_and_a_late_approval_runs_nothing() {
    let mut f = Fixture::new();
    let started = f.start("return mcp_people.send(\"a@example.com\", \"Hi\");");
    let job = f.step_job(&started, false);
    let arguments = f.action(&job).as_object().unwrap().clone();
    let (host, events) = (f.session().host.clone(), f.session().events.clone());
    let since = f.session().events.since(0).unwrap().next_sequence;
    let action = f.session().runtime.spawn(async move {
        dispatch(&host, &events, "submit_action_with_progress", arguments).await
    });
    wait_until("the prompt", || !f.prompts().is_empty());
    let progress = f.session().events.since(since).unwrap().events;
    let run = progress
        .iter()
        .find(|event| event.payload["kind"] == "invocation-start")
        .unwrap()
        .payload["run_id"]
        .clone();
    let binding = f.session().binding.clone();
    let cancelled = Instant::now();
    f.call(
        "cancel_surface_action",
        json!({"binding": binding, "runId": run}),
    );
    let outcome = f.session().runtime.block_on(action).unwrap();
    assert!(cancelled.elapsed() < Duration::from_secs(15));
    let outcome = outcome.map_err(|error| error.message).unwrap();
    assert_eq!(outcome["result"]["kind"], "refused", "{outcome}");

    // The prompt is still open. Approving it now must not send anything.
    f.session().owner.answers.lock().unwrap().push_back(true);
    let open_runs = || {
        let records = f.call("ledger_records", json!({}));
        let count = |kind: &str| {
            let records = records.as_array().unwrap();
            records
                .iter()
                .filter(|record| record["event"]["kind"] == kind)
                .count()
        };
        assert!(count("run-started") >= 2, "the action and its step");
        count("run-started") - count("run-ended")
    };
    wait_until("every run to end", || open_runs() == 0);
    assert!(f.calls().is_empty());
}

#[test]
#[ignore = "needs the built examples/action-script package"]
fn a_failing_or_vanished_server_stops_the_script_without_a_retry() {
    let mut f = Fixture::new();

    let started = f.start("let p = mcp_people.lookup(\"missing\"); return p;");
    let failed = f.step(&started, true);
    assert_eq!(failed["next"]["previous"]["kind"], "failed");
    let detail = failed["next"]["previous"]["detail"].as_str().unwrap();
    assert!(detail.contains("no such person"), "{detail}");

    // The server dies after it acted and before it answered.
    let started = f.start("return mcp_people.send(\"a@example.com\", \"crash\");");
    let lost = f.step(&started, true);
    assert_eq!(lost["next"]["previous"]["kind"], "failed");
    assert_eq!(f.calls(), ["lookup", "send"]);
    let job = f.step_job(&lost, false);
    let again = f.job(job);
    assert_eq!(again["kind"], "rejected");
    assert_eq!(f.calls(), ["lookup", "send"]);
    assert_eq!(f.prompts().len(), 2);

    // Without the server its tools cannot be named.
    f.call("disconnect_mcp_server", json!({"serverId": "people"}));
    let report = f.job(json!({"job": "start", "key": "k", "source": SEND}));
    assert_eq!(report["kind"], "rejected");
    assert!(report["error"].as_str().unwrap().contains("unknown tool"));
}

#[test]
#[ignore = "needs the built examples/action-script package"]
fn a_script_in_a_routine_waits_in_the_approval_inbox_for_each_step() {
    let f = Fixture::new();
    f.allow("routines", APP, "agent.run", "silent");
    f.allow_tools("routines");
    let job = json!({"job": "run", "key": "daily", "source": SEND}).to_string();
    f.call(
        "create_routine",
        json!({"request": {
            "name": "Greeting", "identity_id": null,
            "capability": {"provider": APP, "capability": "agent.run"},
            "input": {"messages": [{"role": "user", "content": job}]},
            "data_scope": {"kind": "none"}, "trigger": {"kind": "interval", "seconds": 3600},
            "budget": {
                "max_runs": 2, "window_seconds": 300, "max_concurrent": 1,
                "max_children": 2, "max_failures": 2,
            },
            "approval_ttl_seconds": 3600,
        }}),
    );
    let routines = f.call("list_routines", json!({}));
    f.call("test_routine", json!({"id": routines[0]["id"]}));

    let waiting = || {
        f.call("list_routine_approvals", json!({}))
            .as_array()
            .unwrap()
            .iter()
            .map(|pending| (pending["run_id"].clone(), pending["input"].clone()))
            .next()
    };
    for (input, before) in [
        (json!({"name": "Anna"}), &[][..]),
        (
            json!({"to": "anna@example.com", "body": "Hi"}),
            &["lookup"][..],
        ),
    ] {
        wait_until("a waiting step", || waiting().is_some());
        let (run, shown) = waiting().unwrap();
        assert_eq!(shown, input);
        assert_eq!(f.calls(), before);
        f.call(
            "resolve_routine_approval",
            json!({"runId": run, "approved": true}),
        );
        wait_until("the step to run", || f.calls().len() > before.len());
    }
    assert_eq!(f.calls(), ["lookup", "send"]);
    assert!(f.prompts().is_empty(), "no live prompt was needed");
}
