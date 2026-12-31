use super::*;
use app_host_kernel::AuthorizeInvocation;
use std::sync::atomic::{AtomicUsize, Ordering};

use app_host_kernel::manifest::{seal, AppManifest, GrantRequest};
use app_host_kernel::primitives::capability::{CapabilityDeclaration, CapabilityEffect};
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};
use serde_json::json;

mod identity_isolation;

fn obj(value: Value) -> JsonObject {
    value
        .as_object()
        .cloned()
        .expect("schema literal is object")
}

struct ApprovingChrome {
    capability_prompts: AtomicUsize,
}

impl TrustedChrome for ApprovingChrome {
    fn confirm_grant(&self, _prompt: GrantIssuancePrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn approve_capability(&self, _prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        self.capability_prompts.fetch_add(1, Ordering::Relaxed);
        ApprovalDecision::Approved
    }

    fn confirm_event_subscriptions(&self, _prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn show_notice(&self, _notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        Ok(())
    }
}

struct ToolCallingEngine;

impl AgentEngine for ToolCallingEngine {
    fn run(
        &self,
        job: AgentJob,
        bridge: &dyn AgentHostBridge,
        _progress: &ProgressReporter,
        cancellation: &CancellationHandle,
    ) -> Result<AgentResult, String> {
        assert_eq!(job.tools.len(), 1);
        let name = &job.tools[0].function.name;
        assert_eq!(
            serde_json::to_value(&job.tool_contracts[name]).unwrap(),
            json!({
                "provider": "tools", "capability": "echo", "effect": "read-only",
                "condition": "requires-approval", "output_schema": {"type": "object"},
            })
        );
        let invocation = bridge.invoke_tool(
            name,
            JsonObject::from_iter([("value".into(), json!("hello"))]),
            Duration::from_secs(5),
            &|| cancellation.is_cancelled(),
        )?;
        let ToolInvocationOutcome::Completed(content) = invocation.outcome else {
            return Err("tool did not complete".into());
        };
        assert!(invocation.dispatched);
        assert_eq!(invocation.value.unwrap()["value"], "hello");
        assert!(content.starts_with("UNTRUSTED TOOL OUTPUT"));
        Ok(AgentResult {
            text: "finished".into(),
            reasoning: None,
            finish_reason: agent_worker_protocol::AgentFinishReason::Stop,
            turns: 2,
            transcript: vec![ChatMessage {
                images: vec![],
                role: "assistant".into(),
                content: "finished".into(),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            }],
        })
    }
}

fn empty_manifest(app_id: &str, capabilities: Vec<CapabilityDeclaration>) -> AppManifest {
    AppManifest {
        app_id: AppId::new(app_id),
        version: "1.0.0".into(),
        display_name: app_id.into(),
        description: app_id.into(),
        capabilities,
        surfaces: vec![],
        agents: vec![],
        skills: vec![],
        assistant_profiles: vec![],
        automations: vec![],
        connectors: vec![],
        config_declarations: vec![],
        artifact_types: vec![],
        extension_points: vec![],
        extension_contributions: vec![],
        grant_requests: vec![],
        event_subscriptions: vec![],
    }
}

fn install(
    kernel: &mut Kernel,
    manifest: AppManifest,
    handlers: BTreeMap<CapabilityName, CapabilityHandler>,
) {
    let prepared = kernel.prepare_install(seal(manifest), handlers).unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
}

#[test]
fn antigravity_app_matches_the_native_agent_contract() {
    let dest = std::env::temp_dir().join(format!("acp-package-{}", uuid::Uuid::new_v4()));
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/antigravity/build.mjs");
    // The builder pins a local executable path. Inspection never launches it.
    let status = std::process::Command::new("node")
        .arg(script)
        .arg(std::env::current_exe().unwrap())
        .arg(&dest)
        .status()
        .unwrap();
    assert!(status.success());
    let inspection = crate::package::inspect(&dest).unwrap();
    let document = crate::package::read_document(&dest).unwrap();
    std::fs::remove_dir_all(dest).unwrap();
    assert!(inspection.installable, "{:?}", inspection.blocking_error);
    assert!(chat_agent_engine_contract_matches(
        &document.manifest.capabilities[0]
    ));
    // Chat needs one permission to start a task and one for native actions.
    assert_eq!(document.consumer_grant_requests.len(), 2);
    assert!(document
        .consumer_grant_requests
        .iter()
        .all(|consumer| consumer.request.condition == GrantCondition::RequiresApproval));
    assert_eq!(document.manifest.capabilities.len(), 5);
}

#[test]
fn manifest_is_headless_and_requests_no_grants() {
    let manifest = test_agent_manifest();
    assert_eq!(manifest.app_id, test_agent_app_id());
    assert!(manifest.surfaces.is_empty());
    assert!(manifest.grant_requests.is_empty());
    assert_eq!(manifest.capabilities.len(), 1);
    assert_eq!(manifest.capabilities[0].name.as_str(), AGENT_RUN);
}

#[test]
fn agent_handler_enforces_payload_and_duration_limits() {
    let short_duration = obj(json!({
        "messages": [{}],
        "max_duration_secs": MIN_AGENT_DURATION_SECS - 1,
    }));
    assert!(validate_agent_run_limits(&short_duration)
        .unwrap_err()
        .0
        .contains("max_duration_secs"));

    let oversized = obj(json!({
        "messages": [{"content": "x".repeat(MAX_AGENT_PAYLOAD_BYTES as usize)}],
        "max_payload_bytes": MAX_AGENT_PAYLOAD_BYTES * 2,
    }));
    assert!(validate_agent_run_limits(&oversized)
        .unwrap_err()
        .0
        .contains("byte limit"));
}

#[test]
fn tool_output_is_bounded_and_marked_untrusted() {
    let result = bounded_tool_result("external", &Value::String("x".repeat(40_000)));
    assert!(result.starts_with("UNTRUSTED TOOL OUTPUT"));
    assert!(result.chars().count() < MAX_TOOL_RESULT_CHARS + 256);
}

#[test]
fn invoker_capacity_enforces_per_app_limit() {
    let capacity = Arc::new(InvokerCapacity::default());
    let app_id = AppId::new("caller");
    let permits: Vec<_> = (0..MAX_OUTSTANDING_INVOCATIONS_PER_APP)
        .map(|_| capacity.reserve(&app_id).unwrap())
        .collect();

    let error = capacity.reserve(&app_id).err().unwrap();
    assert!(error.contains("invocation limit reached"), "{error}");

    drop(permits);
    assert!(capacity.reserve(&app_id).is_ok());
}

#[test]
fn trampoline_runs_tools_as_caller_attributed_grandchildren() {
    let chrome = Arc::new(ApprovingChrome {
        capability_prompts: AtomicUsize::new(0),
    });
    let kernel = Arc::new(Mutex::new(Kernel::new(chrome.clone())));
    let invoker =
        install_test_agent_with_engine(kernel.clone(), Arc::new(ToolCallingEngine)).unwrap();
    {
        let mut kernel = kernel.lock().unwrap();
        install(
            &mut kernel,
            empty_manifest("caller", vec![]),
            BTreeMap::new(),
        );
        let echo: CapabilityHandler = Box::new(|input, _| {
            assert_eq!(input.get("thread_id"), Some(&json!("thread-agent")));
            Ok(CapabilityOutcome {
                result: Value::Object(input.clone()),
                artifacts: vec![],
            })
        });
        let hidden: CapabilityHandler = Box::new(|_, _| {
            Ok(CapabilityOutcome {
                result: json!({}),
                artifacts: vec![],
            })
        });
        install(
            &mut kernel,
            empty_manifest(
                "tools",
                vec![
                    CapabilityDeclaration {
                        output_data_class: None,
                        projection: false,
                        name: CapabilityName::new("echo"),
                        description: "Echo input".into(),
                        input_schema: obj(json!({
                            "type": "object",
                            "properties": {
                                "value": {"type": "string"},
                                "thread_id": {
                                    "type": "string",
                                    "x-kestral-host-input": "current-chat-thread-id"
                                }
                            },
                            "required": ["value", "thread_id"],
                            "additionalProperties": false
                        })),
                        effect: CapabilityEffect::ReadOnly,
                        output_schema: Some(obj(json!({"type": "object"}))),
                    },
                    CapabilityDeclaration {
                        output_data_class: None,
                        projection: false,
                        name: CapabilityName::new("hidden"),
                        description: "Must not be exposed".into(),
                        input_schema: obj(json!({"type": "object"})),
                        effect: CapabilityEffect::ReadOnly,
                        output_schema: Some(obj(json!({"type": "object"}))),
                    },
                ],
            ),
            BTreeMap::from([
                (CapabilityName::new("echo"), echo),
                (CapabilityName::new("hidden"), hidden),
            ]),
        );
        for (provider, capability, condition) in [
            (TEST_AGENT_APP_ID, AGENT_RUN, GrantCondition::Silent),
            ("tools", "echo", GrantCondition::RequiresApproval),
            ("tools", "hidden", GrantCondition::Silent),
        ] {
            kernel
                .issue_grant(
                    &AppId::new("caller"),
                    &GrantRequest {
                        scope: GrantScope::ExactCapability {
                            provider: AppId::new(provider),
                            capability: CapabilityName::new(capability),
                        },
                        data_scope: DataScope::None,
                        condition,
                        reason: "test".into(),
                        duration: GrantDuration::NonExpiring,
                    },
                )
                .unwrap();
        }
    }
    let (parent, agent_run, prepared) = {
        let mut kernel = kernel.lock().unwrap();
        let parent = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new("caller"),
                    reason: "chat".into(),
                },
                "chat",
            )
            .unwrap();
        let agent_run = kernel
            .start_run(
                Initiator::Run {
                    app_id: AppId::new("caller"),
                    parent_run_id: parent.clone(),
                },
                "agent",
            )
            .unwrap();
        let PrepareInvocation::Prepared(prepared) = kernel
            .prepare_invocation(
                &agent_run,
                &CapabilityRef {
                    provider: test_agent_app_id(),
                    capability: CapabilityName::new(AGENT_RUN),
                },
                app_host_kernel::invocation::InvocationRequest {
                    input: JsonObject::from_iter([
                        (
                            "messages".into(),
                            json!([{"role": "user", "content": "use echo"}]),
                        ),
                        (
                            "tools".into(),
                            json!({"allow_capabilities": ["tools/echo"]}),
                        ),
                    ]),
                    data_scope: DataScope::None,
                },
            )
            .unwrap()
        else {
            panic!("agent invocation refused");
        };
        (parent, agent_run, prepared)
    };
    let _chat_context = invoker
        .bind_chat_thread(&agent_run, "thread-agent", None)
        .unwrap();
    let approval = prepared.await_approval();
    let authorized = {
        let mut kernel = kernel.lock().unwrap();
        let AuthorizeInvocation::Authorized(authorized) =
            kernel.authorize_invocation(approval).unwrap()
        else {
            panic!("agent invocation refused during authorization");
        };
        authorized
    };
    let executed = authorized.execute();
    let result = kernel
        .lock()
        .unwrap()
        .finalize_invocation(executed)
        .unwrap();
    assert!(matches!(result, InvocationResult::Completed { .. }));
    let mut kernel = kernel.lock().unwrap();
    kernel
        .end_run(&agent_run, RunTerminalState::Completed)
        .unwrap();
    kernel
        .end_run(&parent, RunTerminalState::Completed)
        .unwrap();
    assert_eq!(chrome.capability_prompts.load(Ordering::Relaxed), 1);
    let grandchildren = kernel
        .records()
        .iter()
        .filter(|record| {
            matches!(
                &record.event,
                app_host_kernel::services::ledger::LedgerEvent::RunStarted {
                    initiator: Initiator::Run { app_id, parent_run_id },
                    ..
                } if app_id == &AppId::new("caller") && parent_run_id == &agent_run
            )
        })
        .count();
    assert_eq!(grandchildren, 1);
}

/// Answers every prompt only once the test allows it.
struct LateChrome {
    answer: Mutex<mpsc::Receiver<()>>,
}

impl TrustedChrome for LateChrome {
    fn confirm_grant(&self, _prompt: GrantIssuancePrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn approve_capability(&self, _prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        self.answer.lock().unwrap().recv().unwrap();
        ApprovalDecision::Approved
    }

    fn confirm_event_subscriptions(&self, _prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn show_notice(&self, _notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        Ok(())
    }
}

/// Gives its one tool call almost no time and keeps what it learns.
struct HastyEngine(Arc<Mutex<Option<ToolInvocation>>>);

impl AgentEngine for HastyEngine {
    fn run(
        &self,
        job: AgentJob,
        bridge: &dyn AgentHostBridge,
        _progress: &ProgressReporter,
        cancellation: &CancellationHandle,
    ) -> Result<AgentResult, String> {
        let invocation = bridge.invoke_tool(
            &job.tools[0].function.name,
            JsonObject::new(),
            Duration::from_millis(100),
            &|| cancellation.is_cancelled(),
        )?;
        *self.0.lock().unwrap() = Some(invocation);
        Err("done".into())
    }
}

#[test]
fn an_approval_that_comes_too_late_starts_nothing_and_does_not_end_the_agent() {
    let (answer, receiver) = mpsc::channel();
    let kernel = Arc::new(Mutex::new(Kernel::new(Arc::new(LateChrome {
        answer: Mutex::new(receiver),
    }))));
    let seen = Arc::new(Mutex::new(None));
    let _invoker =
        install_test_agent_with_engine(kernel.clone(), Arc::new(HastyEngine(seen.clone())))
            .unwrap();
    let calls = run_agent_with_approved_tool(&kernel);

    assert_eq!(
        seen.lock().unwrap().take().unwrap(),
        ToolInvocation {
            outcome: ToolInvocationOutcome::Refused("tool refused: Cancelled".into()),
            value: None,
            dispatched: false,
        }
    );
    answer.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let run_ended = || {
        kernel.lock().unwrap().records().iter().any(|record| {
            matches!(
                record.event,
                app_host_kernel::services::ledger::LedgerEvent::RunEnded { .. }
            )
        })
    };
    while !run_ended() {
        assert!(std::time::Instant::now() < deadline, "child run stays open");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_call_is_either_dispatched_or_given_up() {
    let gate = DispatchGate::default();
    assert!(gate.dispatch());
    assert!(!gate.abandon());
    assert!(gate.is_dispatched());

    let gate = DispatchGate::default();
    assert!(gate.abandon());
    assert!(!gate.dispatch());
    assert!(gate.is_abandoned() && !gate.is_dispatched());
    assert!(!gate.park(), "nobody would wait for the parked child");

    // A child that was handed back ends through its own wait, not this gate.
    let gate = DispatchGate::default();
    assert!(gate.park());
    assert!(!gate.abandon() && !gate.is_dispatched());
    assert!(gate.dispatch());
}

#[test]
fn agent_tools_never_include_or_dispatch_speech_transcription() {
    let chrome = Arc::new(ApprovingChrome {
        capability_prompts: AtomicUsize::new(0),
    });
    let kernel = Arc::new(Mutex::new(Kernel::new(chrome.clone())));
    let parent = {
        let mut kernel = kernel.lock().unwrap();
        install(
            &mut kernel,
            empty_manifest("caller", vec![]),
            BTreeMap::new(),
        );
        let transcribe: CapabilityHandler =
            Box::new(|_, _| panic!("model-generated audio must never reach the speech provider"));
        install(
            &mut kernel,
            empty_manifest(
                "speech",
                vec![CapabilityDeclaration {
                    output_data_class: None,
                    projection: false,
                    name: CapabilityName::new(crate::dictation::CAPABILITY),
                    description: "Transcribe audio".into(),
                    input_schema: obj(json!({"type": "object"})),
                    effect: CapabilityEffect::ExternalWrite,
                    output_schema: None,
                }],
            ),
            BTreeMap::from([(
                CapabilityName::new(crate::dictation::CAPABILITY),
                transcribe,
            )]),
        );
        kernel
            .issue_grant(
                &AppId::new("caller"),
                &GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: AppId::new("speech"),
                        capability: CapabilityName::new(crate::dictation::CAPABILITY),
                    },
                    data_scope: DataScope::None,
                    condition: GrantCondition::Silent,
                    reason: "test".into(),
                    duration: GrantDuration::NonExpiring,
                },
            )
            .unwrap();
        kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new("caller"),
                    reason: "chat".into(),
                },
                "chat",
            )
            .unwrap()
    };
    let weak = Arc::downgrade(&kernel);
    let (reply, available) = mpsc::channel();
    handle_request(
        &weak,
        &Arc::default(),
        None,
        None,
        InvokerRequest::Available {
            app_id: AppId::new("caller"),
            reply,
        },
    );
    assert!(available
        .recv()
        .unwrap()
        .unwrap()
        .iter()
        .all(|tool| tool.view.capability.as_str() != crate::dictation::CAPABILITY));

    assert!(reject_composer_only(&CapabilityRef {
        provider: AppId::new("speech"),
        capability: CapabilityName::new(crate::dictation::CAPABILITY),
    })
    .is_err());
    assert!(kernel
        .lock()
        .unwrap()
        .run_view(&parent)
        .unwrap()
        .is_active());
    assert_eq!(chrome.capability_prompts.load(Ordering::Relaxed), 0);
}

/// Calls its one tool and keeps the bridge error the engine would see.
struct ToolErrorEngine(Arc<Mutex<Option<String>>>);

impl AgentEngine for ToolErrorEngine {
    fn run(
        &self,
        job: AgentJob,
        bridge: &dyn AgentHostBridge,
        _progress: &ProgressReporter,
        cancellation: &CancellationHandle,
    ) -> Result<AgentResult, String> {
        let error = bridge
            .invoke_tool(
                &job.tools[0].function.name,
                JsonObject::new(),
                Duration::from_secs(5),
                &|| cancellation.is_cancelled(),
            )
            .err()
            .unwrap_or_default();
        *self.0.lock().unwrap() = Some(error.clone());
        Err(error)
    }
}

/// Runs the installed test agent for a caller whose only tool asks each time.
/// Returns how often the tool's provider was entered.
fn run_agent_with_approved_tool(kernel: &Arc<Mutex<Kernel>>) -> Arc<AtomicUsize> {
    let caller = AppId::new("caller");
    let (prepared, calls) = {
        let mut kernel = kernel.lock().unwrap();
        let (tool, calls) = crate::tests::install_counted_provider(&mut kernel, "act", json!({}));
        crate::tests::install_holder(
            &mut kernel,
            &caller,
            vec![],
            &tool,
            Some(GrantCondition::RequiresApproval),
        );
        kernel
            .issue_grant(
                &caller,
                &GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: test_agent_app_id(),
                        capability: CapabilityName::new(AGENT_RUN),
                    },
                    data_scope: DataScope::None,
                    condition: GrantCondition::Silent,
                    reason: "test".into(),
                    duration: GrantDuration::NonExpiring,
                },
            )
            .unwrap();
        let agent_run = kernel
            .start_run(
                Initiator::App {
                    app_id: caller.clone(),
                    reason: "chat".into(),
                },
                "agent",
            )
            .unwrap();
        let PrepareInvocation::Prepared(prepared) = kernel
            .prepare_invocation(
                &agent_run,
                &CapabilityRef {
                    provider: test_agent_app_id(),
                    capability: CapabilityName::new(AGENT_RUN),
                },
                app_host_kernel::invocation::InvocationRequest {
                    input: obj(json!({
                        "messages": [{"role": "user", "content": "act"}],
                        "tools": {"allow_capabilities": [tool.qualified_name()]}
                    })),
                    data_scope: DataScope::None,
                },
            )
            .unwrap()
        else {
            panic!("agent invocation refused");
        };
        (prepared, calls)
    };
    let approval = prepared.await_approval();
    let AuthorizeInvocation::Authorized(authorized) = kernel
        .lock()
        .unwrap()
        .authorize_invocation(approval)
        .unwrap()
    else {
        panic!("agent invocation refused during authorization");
    };
    let _ = authorized.execute();
    calls
}

#[test]
fn tool_recording_failure_reaches_the_engine_with_its_dispatch_state() {
    use crate::tests::{failing_kernel, FailAt, FailingStore, INJECTED_FAILURE};

    for (fail_at, dispatched) in [(FailAt::Authorization, false), (FailAt::Finalization, true)] {
        let store = FailingStore::new(fail_at);
        let kernel = Arc::new(Mutex::new(failing_kernel(&store)));
        let seen = Arc::new(Mutex::new(None));
        let _invoker =
            install_test_agent_with_engine(kernel.clone(), Arc::new(ToolErrorEngine(seen.clone())))
                .unwrap();
        let calls = run_agent_with_approved_tool(&kernel);

        let error = seen.lock().unwrap().clone().unwrap();
        assert!(error.contains(INJECTED_FAILURE), "{error}");
        assert_eq!(error.contains("may have executed"), dispatched, "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(dispatched));
        assert!(kernel.try_lock().is_ok());
    }
}
