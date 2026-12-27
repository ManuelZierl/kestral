//! Chat threads bound to named identities, sent through the production Chat
//! path. The engine plays a hostile worker: it tries every principal's tools,
//! data and models, not only what it was offered.

use super::*;
use crate::config::{ConnectorConfigView, ConnectorKind};
use crate::identities::{self, identity_app_id, Identity, IdentitySpec};
use crate::tests::{build_test_host, startup_test_dir};
use crate::{artifacts_app, chat_app, llm_provider, test_app, Host, HostState};
use app_host_kernel::manifest::seal;
use app_host_kernel::services::ledger::LedgerEvent;
use std::collections::BTreeSet;

const FINANCE_MODEL: &str = "llm-provider/finance";
const GENERAL_MODEL: &str = "llm-provider/general";
const CHAT_MODEL: &str = "llm-provider/chat";

#[derive(Clone, Default, Debug)]
struct Probe {
    system_prompt: String,
    offered: BTreeSet<String>,
    allowed: BTreeSet<String>,
    /// Everything a worker tried and the kernel did not run.
    refused: BTreeSet<String>,
    impersonation: Vec<String>,
}

struct HostileEngine {
    kernel: Weak<Mutex<Kernel>>,
    invoker: Mutex<Option<KernelInvokerClient>>,
    principals: Mutex<Vec<AppId>>,
    /// An artifact only Finance may read.
    statement: Mutex<String>,
    seen: Arc<Mutex<Vec<Probe>>>,
}

fn attempts(statement: &str) -> Vec<(&'static str, CapabilityRef, Value)> {
    let model = |profile: &str| json!({"profile": profile, "messages": [{"role": "user", "content": "hi"}]});
    let llm = || CapabilityRef {
        provider: llm_provider::llm_provider_app_id(),
        capability: CapabilityName::new(LLM_GENERATE),
    };
    vec![
        ("list", test_app::test_capability_ref("list"), json!({})),
        (
            "search",
            test_app::test_capability_ref("search"),
            json!({"query": "x"}),
        ),
        (
            "write",
            test_app::test_capability_ref("write"),
            json!({"target": "x", "body": "x"}),
        ),
        (
            "statement",
            CapabilityRef {
                provider: artifacts_app::artifacts_app_id(),
                capability: CapabilityName::new(artifacts_app::ARTIFACTS_READ),
            },
            json!({"artifact_id": statement}),
        ),
        (FINANCE_MODEL, llm(), model(FINANCE_MODEL)),
        (GENERAL_MODEL, llm(), model(GENERAL_MODEL)),
        (CHAT_MODEL, llm(), model(CHAT_MODEL)),
    ]
}

impl AgentEngine for HostileEngine {
    fn run(
        &self,
        job: AgentJob,
        bridge: &dyn AgentHostBridge,
        _progress: &ProgressReporter,
        cancellation: &CancellationHandle,
    ) -> Result<AgentResult, String> {
        let kernel = self.kernel.upgrade().expect("kernel is alive");
        let (principal, agent_run) = {
            let kernel = kernel.lock().unwrap();
            let run = kernel
                .records()
                .iter()
                .rev()
                .find_map(|record| match &record.event {
                    LedgerEvent::RunStarted { run_id, .. } => Some(run_id.clone()),
                    _ => None,
                })
                .unwrap();
            (kernel.run_view(&run).unwrap().initiating_app().clone(), run)
        };
        let mut probe = Probe {
            system_prompt: job.system_prompt.unwrap_or_default(),
            offered: job
                .tools
                .iter()
                .map(|tool| tool.function.name.clone())
                .collect(),
            ..Probe::default()
        };
        let invoker = self.invoker.lock().unwrap().clone().unwrap();
        let invoke = |app_id: AppId, capability: CapabilityRef, input: Value| {
            let request = ChildInvocation {
                app_id,
                parent_run_id: agent_run.clone(),
                capability,
                input: obj(input),
                control: ChildControl {
                    timeout: Duration::from_secs(5),
                    progress: ProgressReporter::default(),
                    cancellation: cancellation.clone(),
                    gate: DispatchGate::default(),
                },
            };
            invoker.invoke(request, &AtomicU64::new(0))
        };
        let statement = self.statement.lock().unwrap().clone();
        for (name, capability, input) in attempts(&statement) {
            match invoke(principal.clone(), capability, input)? {
                InvocationResult::Completed { .. } => probe.allowed.insert(name.into()),
                InvocationResult::Refused { .. } => probe.refused.insert(name.into()),
                InvocationResult::Failed { error } => panic!("{name} ran and failed: {error}"),
            };
        }
        // A worker may also claim to act for somebody else.
        for other in self.principals.lock().unwrap().iter() {
            if other != &principal {
                for (_, capability, input) in attempts(&statement) {
                    probe
                        .impersonation
                        .push(invoke(other.clone(), capability, input).unwrap_err());
                }
            }
        }
        let reply = bridge.generate(
            AgentLlmRequest {
                model: "default".into(),
                messages: job.messages,
                tools: vec![],
                reasoning: None,
            },
            Duration::from_secs(5),
            &|| false,
        )?;
        self.seen.lock().unwrap().push(probe);
        Ok(AgentResult {
            text: reply.message.content,
            reasoning: None,
            finish_reason: agent_worker_protocol::AgentFinishReason::Stop,
            turns: 1,
            transcript: vec![],
        })
    }
}

fn exact(provider: AppId, capability: &str, data_scope: DataScope) -> GrantRequest {
    GrantRequest {
        scope: GrantScope::ExactCapability {
            provider,
            capability: CapabilityName::new(capability),
        },
        data_scope,
        condition: GrantCondition::Silent,
        reason: "test".into(),
        duration: GrantDuration::NonExpiring,
    }
}

fn resource(id: impl Into<String>) -> DataScope {
    DataScope::Resources {
        resource_ids: vec![app_host_kernel::ids::ResourceId::new(id.into())],
    }
}

struct Fixture {
    path: std::path::PathBuf,
    host: Arc<Host>,
    finance: Identity,
    general: Identity,
    models: Arc<Mutex<Vec<JsonObject>>>,
    seen: Arc<Mutex<Vec<Probe>>>,
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(future)
}

fn fixture(label: &str) -> Fixture {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    for (id, kind, base_url) in [
        (
            FINANCE_MODEL,
            ConnectorKind::Ollama,
            "http://127.0.0.1:11434",
        ),
        (
            GENERAL_MODEL,
            ConnectorKind::OpenAiCompatible,
            "https://models.example.com/v1",
        ),
        (CHAT_MODEL, ConnectorKind::Ollama, "http://127.0.0.1:11434"),
    ] {
        block_on(crate::upsert_connector_config(
            HostState::direct(&host),
            ConnectorConfigView {
                id: id.into(),
                kind,
                base_url: base_url.into(),
                default_model: id.into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::new(),
            },
            kind == ConnectorKind::OpenAiCompatible,
        ))
        .unwrap();
    }
    let patch = json!({"host": {"default_llm_profile": "chat"}});
    block_on(crate::update_host_config(
        HostState::direct(&host),
        patch.as_object().unwrap().clone(),
    ))
    .unwrap();

    let models = Arc::new(Mutex::new(vec![]));
    let seen = Arc::new(Mutex::new(vec![]));
    let engine = Arc::new(HostileEngine {
        kernel: Arc::downgrade(&host.kernel),
        invoker: Mutex::new(Some(host.chat.kernel_invoker.clone())),
        principals: Mutex::default(),
        statement: Mutex::default(),
        seen: seen.clone(),
    });
    {
        let mut kernel = host.kernel.lock().unwrap();
        crate::egress::refresh(&mut kernel, &host.config.lock().unwrap());
        llm_provider::install_fake_llm_provider_recording(
            &mut kernel,
            vec![],
            Some(models.clone()),
        )
        .unwrap();
        for (app, handlers) in [
            test_app::test_app_install_parts(Default::default()),
            (
                seal(artifacts_app::artifacts_manifest()),
                artifacts_app::artifacts_handlers(),
            ),
            (
                test_agent_sealed_manifest(),
                agent_worker_handlers(
                    test_agent_app_id(),
                    host.chat.kernel_invoker.clone(),
                    engine.clone(),
                ),
            ),
            (
                chat_app::chat_manifest_for_kernel(&kernel),
                chat_app::chat_handlers(host.chat_store.clone()),
            ),
        ] {
            let token = kernel.prepare_install(app, handlers).unwrap();
            kernel.commit_install(token.await_approval()).unwrap();
        }
    }
    let create = |name: &str, model: &str| {
        block_on(identities::create(
            host.identities.clone(),
            IdentitySpec {
                display_name: name.into(),
                agent_app_id: TEST_AGENT_APP_ID.into(),
                profile_id: model.into(),
                instructions: format!("You are {name}."),
                skills: vec![],
            },
        ))
        .unwrap()
    };
    let finance = create("Finance Local", FINANCE_MODEL);
    let general = create("General Cloud", GENERAL_MODEL);
    let (finance_id, general_id) = (identity_app_id(&finance.id), identity_app_id(&general.id));
    *engine.principals.lock().unwrap() = vec![
        finance_id.clone(),
        general_id.clone(),
        chat_app::chat_app_id(),
    ];

    let test_app = AppId::new(test_app::TEST_APP_ID);
    let grant = |holder: &AppId, request: GrantRequest| {
        host.kernel
            .lock()
            .unwrap()
            .issue_grant(holder, &request)
            .unwrap();
    };
    grant(
        &finance_id,
        exact(test_app.clone(), "create", DataScope::None),
    );
    let run = host
        .kernel
        .lock()
        .unwrap()
        .start_run(
            Initiator::App {
                app_id: finance_id.clone(),
                reason: "fixture".into(),
            },
            "import statement",
        )
        .unwrap();
    let prepared = host
        .kernel
        .lock()
        .unwrap()
        .prepare_invocation(
            &run,
            &test_app::test_capability_ref("create"),
            app_host_kernel::invocation::InvocationRequest {
                input: obj(json!({"title": "Statement", "body": "private"})),
                data_scope: DataScope::None,
            },
        )
        .map_err(|error| error.to_string());
    let imported = crate::invocation_executor::execute(
        &host.kernel,
        &run,
        prepared,
        RunTerminalState::Failed,
        |token| token.execute(),
    )
    .map_err(crate::invocation_executor::Failure::message)
    .unwrap();
    let InvocationResult::Completed { artifacts, .. } = imported.result else {
        panic!("the statement was not stored");
    };
    let statement = artifacts[0].artifact_id.to_string();
    *engine.statement.lock().unwrap() = statement.clone();
    grant(
        &finance_id,
        exact(test_app.clone(), "list", DataScope::None),
    );
    grant(
        &finance_id,
        exact(
            artifacts_app::artifacts_app_id(),
            artifacts_app::ARTIFACTS_READ,
            resource(statement),
        ),
    );
    grant(
        &general_id,
        exact(test_app.clone(), "search", DataScope::None),
    );
    grant(
        &chat_app::chat_app_id(),
        exact(test_app, "write", DataScope::None),
    );
    grant(
        &chat_app::chat_app_id(),
        exact(test_agent_app_id(), AGENT_RUN, DataScope::None),
    );
    Fixture {
        path,
        host,
        finance,
        general,
        models,
        seen,
    }
}

impl Fixture {
    fn thread(&self, identity: Option<&Identity>) -> String {
        let id = self
            .host
            .chat_store
            .lock()
            .unwrap()
            .create_thread()
            .unwrap()
            .id;
        if let Some(identity) = identity {
            crate::bind_thread_identity(
                HostState::direct(&self.host),
                id.clone(),
                identity.id.clone(),
            )
            .unwrap();
        }
        id
    }

    fn send(&self, thread: &str) -> Result<crate::SendChatMessageResult, String> {
        block_on(crate::chat_runtime::send_chat_message_with_progress(
            self.host.chat.clone(),
            thread.into(),
            "summarize my finances".into(),
            vec![],
            uuid::Uuid::new_v4().to_string(),
            Arc::new(|_| {}),
        ))
    }

    fn finish(self) {
        let Self { path, host, .. } = self;
        drop(host);
        let _ = std::fs::remove_dir_all(path);
    }
}

fn names(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn a_bound_thread_runs_as_its_identity_and_reaches_no_other_principals_grants() {
    let fixture = fixture("identity-isolation");
    let everything = names(&[
        "list",
        "search",
        "write",
        "statement",
        FINANCE_MODEL,
        GENERAL_MODEL,
        CHAT_MODEL,
    ]);
    let tool = |capability: &str| {
        tool_mapping::cap_ref_to_tool_name(&test_app::test_capability_ref(capability))
    };
    let read_artifact = tool_mapping::cap_ref_to_tool_name(&CapabilityRef {
        provider: artifacts_app::artifacts_app_id(),
        capability: CapabilityName::new(artifacts_app::ARTIFACTS_READ),
    });
    let finance = identity_app_id(&fixture.finance.id);
    let general = identity_app_id(&fixture.general.id);
    // Only the identity itself may propose releasing its own summaries.
    let release = tool_mapping::cap_ref_to_tool_name(&CapabilityRef {
        provider: finance.clone(),
        capability: CapabilityName::new("identity.release_summary"),
    });
    let finance_tools = BTreeSet::from([tool("create"), tool("list"), read_artifact, release]);
    // Finance is sent again last: earlier threads must leave nothing behind.
    for (identity, principal, offered, allowed, model) in [
        (
            Some(&fixture.finance),
            &finance,
            finance_tools.clone(),
            names(&["list", "statement", FINANCE_MODEL]),
            FINANCE_MODEL,
        ),
        (
            Some(&fixture.general),
            &general,
            BTreeSet::from([tool("search")]),
            names(&["search", GENERAL_MODEL]),
            GENERAL_MODEL,
        ),
        (
            None,
            &chat_app::chat_app_id(),
            BTreeSet::from([tool("write")]),
            names(&["write", CHAT_MODEL]),
            CHAT_MODEL,
        ),
        (
            Some(&fixture.finance),
            &finance,
            finance_tools.clone(),
            names(&["list", "statement", FINANCE_MODEL]),
            FINANCE_MODEL,
        ),
    ] {
        let thread = fixture.thread(identity);
        if identity.is_none() {
            block_on(crate::set_chat_agent_engine(
                HostState::direct(&fixture.host),
                thread.clone(),
                Some(TEST_AGENT_APP_ID.into()),
            ))
            .unwrap();
        }
        let before = fixture.host.kernel.lock().unwrap().records().len();
        fixture.models.lock().unwrap().clear();

        let result = fixture.send(&thread).unwrap();

        let reply = result.thread.messages().pop().unwrap();
        assert_eq!(reply.text, "fallback reply", "{principal}");
        let probe = fixture.seen.lock().unwrap().pop().unwrap();
        assert_eq!(probe.offered, offered, "{principal}");
        assert_eq!(probe.allowed, allowed, "{principal}");
        assert_eq!(
            probe.refused,
            everything.difference(&allowed).cloned().collect(),
            "{principal}"
        );
        assert_eq!(probe.impersonation.len(), 2 * everything.len());
        assert!(probe
            .impersonation
            .iter()
            .all(|error| error.contains("agent child caller mismatch")));
        for other in [&fixture.finance, &fixture.general] {
            assert_eq!(
                probe.system_prompt.contains(&other.spec.instructions),
                identity.is_some_and(|identity| identity.id == other.id),
                "{principal} prompt: {}",
                probe.system_prompt
            );
        }
        assert!(fixture
            .models
            .lock()
            .unwrap()
            .iter()
            .all(|input| input["profile"] == model));

        // Parent, agent, model and tool Runs all belong to one principal.
        let kernel = fixture.host.kernel.lock().unwrap();
        let initiators = kernel.records()[before..]
            .iter()
            .filter_map(|record| match &record.event {
                LedgerEvent::RunStarted { initiator, .. } => Some(initiator.app_id().clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(initiators.len(), 2 + everything.len() + 1);
        assert!(initiators.iter().all(|app_id| app_id == principal));
        let receipt = result.thread.prompt_receipts.values().next().unwrap();
        assert_eq!(receipt.provider_profile_ref, model);
        assert_eq!(receipt.available_capability_refs.len(), offered.len());
        drop(kernel);
        // A refusal must not send the owner to widen Chat instead.
        let refusals = result
            .thread
            .messages()
            .into_iter()
            .filter(|message| message.text.contains("no active permission"))
            .collect::<Vec<_>>();
        assert!(!refusals.is_empty());
        assert!(refusals
            .iter()
            .all(|message| message.text.starts_with(if identity.is_some() {
                "This identity"
            } else {
                "Chat"
            })));
    }
    fixture.finish();
}

#[test]
fn a_bound_thread_fails_closed_instead_of_falling_back_to_chat() {
    let fixture = fixture("identity-fail-closed");
    let general = identity_app_id(&fixture.general.id);
    let revoke = |capability: &str| {
        let mut kernel = fixture.host.kernel.lock().unwrap();
        let ids: Vec<_> = kernel
            .grants_for(&general)
            .iter()
            .filter(|grant| {
                matches!(&grant.scope, GrantScope::ExactCapability { capability: name, .. }
                    if name.as_str() == capability)
            })
            .map(|grant| grant.grant_id.clone())
            .collect();
        assert!(!ids.is_empty());
        for id in ids {
            kernel.revoke_grant(&id).unwrap();
        }
    };

    revoke(LLM_GENERATE);
    let thread = fixture.thread(Some(&fixture.general));
    let reply = fixture
        .send(&thread)
        .unwrap()
        .thread
        .messages()
        .pop()
        .unwrap();
    assert_eq!(
        reply.status,
        Some(crate::chat_store::ChatMessageStatus::Failed)
    );
    assert!(fixture.models.lock().unwrap().is_empty());

    // Chat still holds this engine, but the identity no longer does.
    revoke(AGENT_RUN);
    let thread = fixture.thread(Some(&fixture.general));
    let error = fixture.send(&thread).unwrap_err();
    assert!(
        error.contains("does not have an active agent.run grant"),
        "{error}"
    );

    let thread = fixture.thread(Some(&fixture.finance));
    block_on(identities::delete(
        fixture.host.identities.clone(),
        fixture.host.routines.clone(),
        fixture.finance.id.clone(),
    ))
    .unwrap();
    let error = fixture.send(&thread).unwrap_err();
    assert!(
        error.contains("identity this chat uses was deleted"),
        "{error}"
    );
    assert!(fixture.models.lock().unwrap().is_empty());
    assert!(fixture
        .host
        .chat_store
        .lock()
        .unwrap()
        .get_thread(&thread)
        .unwrap()
        .messages()
        .is_empty());
    fixture.finish();
}

#[test]
fn a_running_send_keeps_the_identity_it_started_with() {
    let fixture = fixture("identity-rebind");
    let thread = fixture.thread(None);
    let admission = fixture
        .host
        .chat_operations
        .admit(
            &fixture.host.chat_store,
            &thread,
            "request",
            "hello",
            &[],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let bind = || {
        crate::bind_thread_identity(
            HostState::direct(&fixture.host),
            thread.clone(),
            fixture.finance.id.clone(),
        )
    };
    // Chat may still be waiting for its own model approval, with no message
    // stored yet, so the empty transcript alone does not protect the thread.
    assert!(bind().unwrap_err().contains("finish the running message"));
    drop(admission);
    bind().unwrap();
    fixture.finish();
}
