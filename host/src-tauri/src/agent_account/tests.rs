use std::sync::Mutex;

use app_host_kernel::ids::{AppId, SurfaceName};
use app_host_kernel::invocation::{
    CancellationHandle, InvocationRequest, InvocationResult, ProgressReporter,
};
use app_host_kernel::kernel::{Kernel, PrepareInvocation};
use app_host_kernel::manifest::{seal, AppManifest, GrantRequest};
use app_host_kernel::primitives::capability::{CapabilityDeclaration, CapabilityRef};
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::primitives::surface::{ActionIntent, SurfaceDeclaration, SurfaceKind};
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};

use super::*;
use crate::agent_worker::{
    agent_worker_handlers, test_agent_app_id, test_agent_manifest, KernelInvokerClient,
};
use crate::agent_worker_protocol::{
    ActionDecision, AgentFinishReason, AgentHostBridge, AgentJob, AgentResult,
};

/// Answers capability prompts as scripted and records what they showed.
struct Chrome {
    decision: ApprovalDecision,
    prompts: Mutex<Vec<String>>,
}

impl TrustedChrome for Chrome {
    fn confirm_grant(&self, _prompt: GrantIssuancePrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn approve_capability(&self, prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        self.prompts.lock().unwrap().push(prompt.input_summary);
        self.decision
    }

    fn confirm_event_subscriptions(&self, _prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn show_notice(&self, _notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        Ok(())
    }
}

/// Wants to run one native command and reports what the host decided.
struct NativeEngine {
    command: String,
}

impl AgentEngine for NativeEngine {
    fn run(
        &self,
        job: AgentJob,
        bridge: &dyn AgentHostBridge,
        _progress: &ProgressReporter,
        _cancellation: &CancellationHandle,
    ) -> Result<AgentResult, String> {
        assert!(job.tools.is_empty(), "reserved capability became a tool");
        let decision = bridge.approve_action(
            object(json!({"title": "Build", "kind": "execute", "command": self.command})),
            Duration::from_secs(5),
        )?;
        Ok(AgentResult {
            text: match decision {
                ActionDecision::Approved => "ran".into(),
                ActionDecision::Rejected(message) => format!("rejected: {message}"),
            },
            reasoning: None,
            finish_reason: AgentFinishReason::Stop,
            turns: 1,
            transcript: vec![],
        })
    }

    fn invoke_account(
        &self,
        capability: &str,
        _timeout: Duration,
        _cancellation: &CancellationHandle,
    ) -> Result<JsonObject, String> {
        Ok(object(match capability {
            ACCOUNT_STATUS => json!({"state": "signed-in", "billing_source": "subscription-quota"}),
            _ => json!({"state": "signed-out", "billing_source": "made-up"}),
        }))
    }
}

fn declaration(name: &str) -> CapabilityDeclaration {
    let (effect, input_schema, output_schema) = contract(name).unwrap();
    CapabilityDeclaration {
        name: CapabilityName::new(name),
        description: name.into(),
        input_schema,
        effect,
        output_schema: Some(output_schema),
        output_data_class: None,
        projection: false,
    }
}

fn grant(name: &str, condition: GrantCondition) -> GrantRequest {
    GrantRequest {
        scope: GrantScope::ExactCapability {
            provider: test_agent_app_id(),
            capability: CapabilityName::new(name),
        },
        data_scope: DataScope::None,
        condition,
        reason: "test".into(),
        duration: GrantDuration::NonExpiring,
    }
}

fn reference(name: &str) -> CapabilityRef {
    CapabilityRef {
        provider: test_agent_app_id(),
        capability: CapabilityName::new(name),
    }
}

fn engine_manifest() -> AppManifest {
    let account = [ACCOUNT_STATUS, CONNECT, DISCONNECT];
    let mut manifest = test_agent_manifest();
    manifest.capabilities.push(declaration(APPROVE_ACTION));
    manifest.capabilities.extend(account.map(declaration));
    manifest.surfaces = vec![SurfaceDeclaration {
        name: SurfaceName::new("account"),
        kind: SurfaceKind::Panel,
        title: "Account".into(),
        description: "Account".into(),
        intents: account.map(reference).to_vec(),
    }];
    manifest.grant_requests = vec![
        grant(ACCOUNT_STATUS, GrantCondition::Silent),
        grant(CONNECT, GrantCondition::RequiresApproval),
        grant(DISCONNECT, GrantCondition::RequiresApproval),
    ];
    manifest
}

struct Host {
    kernel: Arc<Mutex<Kernel>>,
    chrome: Arc<Chrome>,
    _invoker: KernelInvokerClient,
}

fn host(decision: ApprovalDecision, command: &str) -> Host {
    let chrome = Arc::new(Chrome {
        decision,
        prompts: Mutex::default(),
    });
    let kernel = Arc::new(Mutex::new(Kernel::new(chrome.clone())));
    let invoker = KernelInvokerClient::spawn(kernel.clone(), None);
    let engine: Arc<dyn AgentEngine> = Arc::new(NativeEngine {
        command: command.into(),
    });
    let manifest = engine_manifest();
    let mut bound = handlers(manifest.capabilities.iter().map(|item| &item.name), &engine);
    bound.extend(agent_worker_handlers(
        test_agent_app_id(),
        invoker.clone(),
        engine,
    ));
    let mut caller = test_agent_manifest();
    caller.app_id = AppId::new("caller");
    caller.capabilities.clear();
    for (manifest, handlers) in [(manifest, bound), (caller, BTreeMap::new())] {
        let mut kernel = kernel.lock().unwrap();
        let prepared = kernel.prepare_install(seal(manifest), handlers).unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    Host {
        kernel,
        chrome,
        _invoker: invoker,
    }
}

impl Host {
    fn grant_caller(&self, name: &str, condition: GrantCondition) {
        self.kernel
            .lock()
            .unwrap()
            .issue_grant(&AppId::new("caller"), &grant(name, condition))
            .unwrap();
    }

    /// Run the engine for "caller" through the ordinary action path.
    fn run_agent(&self) -> String {
        self.grant_caller("agent.run", GrantCondition::Silent);
        let (run, prepared) = {
            let mut kernel = self.kernel.lock().unwrap();
            let run = kernel
                .start_run(
                    Initiator::App {
                        app_id: AppId::new("caller"),
                        reason: "chat".into(),
                    },
                    "agent",
                )
                .unwrap();
            let prepared = kernel
                .prepare_invocation(
                    &run,
                    &reference("agent.run"),
                    InvocationRequest {
                        input: object(json!({"messages": [{"role": "user", "content": "build"}]})),
                        data_scope: DataScope::None,
                    },
                )
                .unwrap();
            (run, prepared)
        };
        match self.execute(&run, prepared) {
            InvocationResult::Completed { result, .. } => {
                result["text"].as_str().unwrap().to_string()
            }
            other => panic!("agent run did not complete: {other:?}"),
        }
    }

    fn execute(
        &self,
        run: &app_host_kernel::ids::RunId,
        prepared: PrepareInvocation,
    ) -> InvocationResult {
        crate::invocation_executor::execute(
            &self.kernel,
            run,
            Ok(prepared),
            RunTerminalState::Failed,
            |authorized| authorized.execute(),
        )
        .map_err(|failure| failure.detail)
        .unwrap()
        .result
    }

    fn surface_action(&self, name: &str) -> InvocationResult {
        let (run, prepared) = {
            let mut kernel = self.kernel.lock().unwrap();
            let binding = kernel
                .open_surface(&test_agent_app_id(), &SurfaceName::new("account"))
                .unwrap();
            kernel
                .prepare_surface_action_with_timeout(
                    &binding,
                    ActionIntent {
                        capability: reference(name),
                        input: JsonObject::new(),
                        data_scope: DataScope::None,
                        goal: name.into(),
                    },
                    surface_action_timeout(&CapabilityName::new(name)),
                )
                .unwrap()
        };
        self.execute(&run, prepared)
    }
}

#[test]
fn a_native_action_needs_the_callers_grant_and_the_owners_approval() {
    let approving = host(ApprovalDecision::Approved, "make all");
    let refused = approving.run_agent();
    assert!(refused.starts_with("rejected:"), "{refused}");
    assert!(refused.contains("NoGrant"), "{refused}");
    assert!(approving.chrome.prompts.lock().unwrap().is_empty());

    approving.grant_caller(APPROVE_ACTION, GrantCondition::RequiresApproval);
    assert_eq!(approving.run_agent(), "ran");
    let prompts = approving.chrome.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("make all"), "{}", prompts[0]);

    let denying = host(ApprovalDecision::Denied, "make all");
    denying.grant_caller(APPROVE_ACTION, GrantCondition::RequiresApproval);
    let denied = denying.run_agent();
    assert!(denied.contains("ApprovalDenied"), "{denied}");
}

#[test]
fn an_action_that_cannot_be_shown_whole_is_never_offered() {
    let host = host(
        ApprovalDecision::Approved,
        &"x".repeat(MAX_CAPABILITY_APPROVAL_INPUT_BYTES),
    );
    host.grant_caller(APPROVE_ACTION, GrantCondition::RequiresApproval);
    let result = host.run_agent();
    assert!(result.contains("too large to show"), "{result}");
    assert!(host.chrome.prompts.lock().unwrap().is_empty());
}

#[test]
fn settings_read_status_quietly_and_ask_before_changing_the_login() {
    let host = host(ApprovalDecision::Denied, "");
    let InvocationResult::Completed { result, .. } = host.surface_action(ACCOUNT_STATUS) else {
        panic!("status did not complete");
    };
    assert_eq!(result["billing_source"], "subscription-quota");
    assert!(host.chrome.prompts.lock().unwrap().is_empty());
    for name in [CONNECT, DISCONNECT] {
        assert!(matches!(
            host.surface_action(name),
            InvocationResult::Refused { .. }
        ));
    }
    assert_eq!(host.chrome.prompts.lock().unwrap().len(), 2);
}

#[test]
fn a_status_outside_the_host_contract_is_not_shown() {
    let host = host(ApprovalDecision::Approved, "");
    assert!(matches!(
        host.surface_action(CONNECT),
        InvocationResult::Failed { .. }
    ));
}

#[test]
fn only_a_browser_sign_in_gets_the_long_deadline() {
    let timeout = |name| surface_action_timeout(&CapabilityName::new(name));
    assert_eq!(timeout(CONNECT), CONNECT_TIMEOUT);
    for name in [ACCOUNT_STATUS, DISCONNECT, "agent.run", "notes.create"] {
        assert_eq!(
            timeout(name),
            app_host_kernel::kernel::DEFAULT_INVOCATION_TIMEOUT
        );
    }
}

#[test]
fn packages_must_use_the_host_defined_contracts() {
    let app_id = test_agent_app_id();
    let check = |version: u32, change: &dyn Fn(&mut Value)| {
        let manifest = engine_manifest();
        let mut body = json!({
            "capabilities": manifest.capabilities,
            "surfaces": manifest.surfaces,
        });
        change(&mut body);
        manifest_error(
            app_id.as_str(),
            &serde_json::from_value(body).unwrap(),
            version,
        )
        .unwrap_or_default()
    };
    let keep = |count: usize| {
        move |body: &mut Value| {
            body["capabilities"].as_array_mut().unwrap().truncate(count);
        }
    };
    assert_eq!(check(2, &|_| {}), "");
    assert_eq!(check(2, &keep(1)), "");
    assert_eq!(check(1, &keep(1)), "");
    assert!(check(1, &keep(2)).contains("exactly the 'agent.run'"));
    assert!(check(3, &keep(1)).contains("unsupported"));
    assert!(check(2, &|body| body["capabilities"][1]["effect"] =
        json!("read-only"))
    .contains("host-defined effect"));
    assert!(check(2, &|body| {
        body["capabilities"][2]["output_schema"] = json!({"type": "object"});
    })
    .contains("host-defined effect"));
    assert!(check(2, &|body| body["capabilities"][1]["name"] =
        json!("agent.other"))
    .contains("may not declare"));
    assert!(check(2, &|body| {
        body["capabilities"].as_array_mut().unwrap().remove(2);
    })
    .contains("require 'agent.account-status'"));
    assert!(check(2, &|body| body["surfaces"] = json!([])).contains("one panel surface"));
    assert!(
        check(2, &|body| body["surfaces"][0]["kind"] = json!("dashboard"))
            .contains("one panel surface")
    );
}
