use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, HandlerFailure};
use app_host_kernel::manifest::{seal, GrantRequest};
use app_host_kernel::primitives::capability::CapabilityDeclaration;
use app_host_kernel::primitives::grant::{
    DataScope, GrantCondition, GrantDuration, GrantOrigin, GrantScope,
};
use app_host_kernel::primitives::run::RunTerminalState;

use super::super::send_chat_message_with_progress;
use super::*;
use crate::chat_app;
use crate::chat_store::ChatThread;
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;

const MEMORY: &str = "test-memory";

type Seen = Arc<Mutex<Vec<JsonObject>>>;
type Answers = Box<dyn Fn(&JsonObject, &dyn Fn() -> bool) -> Result<Value, String> + Send + Sync>;

struct Setup {
    path: PathBuf,
    host: Arc<Host>,
    asked: Seen,
    /// What the model received, one entry per request.
    prompts: Seen,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn object(value: Value) -> JsonObject {
    value.as_object().unwrap().clone()
}

/// A host with Chat, a recording model and a memory app that answers `answer`.
fn setup(label: &str, answer: Answers) -> Setup {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(async {
        crate::upsert_connector_config(
            crate::HostState::direct(&host),
            crate::config::ConnectorConfigView {
                id: "llm-provider/local".into(),
                kind: crate::config::ConnectorKind::Ollama,
                base_url: "http://127.0.0.1:11434".into(),
                default_model: "model".into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::new(),
            },
            false,
        )
        .await
        .unwrap();
        let default = object(json!({"host": {"default_llm_profile": "local"}}));
        crate::update_host_config(crate::HostState::direct(&host), default)
            .await
            .unwrap();
    });
    let (asked, prompts) = (Seen::default(), Seen::default());
    let reply = |result: Value, seen: Option<Seen>| -> CapabilityHandler {
        Box::new(move |input, _| {
            if let Some(seen) = &seen {
                seen.lock().unwrap().push(input.clone());
            }
            Ok(CapabilityOutcome {
                result: result.clone(),
                artifacts: vec![],
            })
        })
    };
    let models = || reply(json!({"models": [], "refreshed": false}), None);
    let generated = json!({
        "message": {"role": "assistant", "content": "ok"},
        "finish_reason": "stop"
    });
    let recorded = asked.clone();
    let recall: CapabilityHandler = Box::new(move |input, context| {
        recorded.lock().unwrap().push(input.clone());
        answer(input, &|| context.cancellation.is_cancelled())
            .map(|result| CapabilityOutcome {
                result,
                artifacts: vec![],
            })
            .map_err(HandlerFailure)
    });
    let mut kernel = host.kernel.lock().unwrap();
    let mut memory = crate::llm_provider::llm_provider_manifest();
    memory.app_id = AppId::new(MEMORY);
    memory.display_name = "Test memory".into();
    memory.connectors.clear();
    memory.config_declarations.clear();
    memory.capabilities = vec![CapabilityDeclaration {
        name: CapabilityName::new(RECALL),
        input_schema: object(json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["namespace", "thread_id", "query", "recent"],
            "properties": {
                "namespace": {"type": "string"}, "thread_id": {"type": "string"},
                "query": {"type": "string"}, "recent": {"type": "string"}
            },
            "x-kestral-memory-v1": true,
            "x-kestral-recall-setting": "auto_recall"
        })),
        ..memory.capabilities[0].clone()
    }];
    memory.capabilities[0].output_schema = None;
    for (manifest, handlers) in [
        (
            seal(crate::llm_provider::llm_provider_manifest()),
            BTreeMap::from([
                (
                    CapabilityName::new("llm.generate"),
                    reply(generated, Some(prompts.clone())),
                ),
                (CapabilityName::new("llm.models.list"), models()),
                (CapabilityName::new("llm.models.refresh"), models()),
            ]),
        ),
        (
            seal(memory),
            BTreeMap::from([(CapabilityName::new(RECALL), recall)]),
        ),
        (
            chat_app::chat_manifest_for_kernel(&kernel),
            chat_app::chat_handlers(host.chat_store.clone()),
        ),
    ] {
        let prepared = kernel
            .prepare_install_with_grant_origin(manifest, handlers, GrantOrigin::SystemBundled)
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    drop(kernel);
    Setup {
        path,
        host,
        asked,
        prompts,
    }
}

impl Setup {
    fn turn_on(&self, on: bool) {
        // The settings of an app that declares none are not checked here.
        let kernel = self.host.kernel.lock().unwrap();
        let mut manifest = kernel
            .installed_app(&AppId::new(MEMORY))
            .unwrap()
            .manifest
            .clone();
        manifest.config_declarations = vec![app_host_kernel::manifest::ConfigDeclaration {
            name: app_host_kernel::ids::ConfigName::new("automation"),
            title: "Memory".into(),
            description: String::new(),
            json_schema: object(json!({
                "type": "object", "additionalProperties": false,
                "properties": {"auto_recall": {"type": "boolean"}}
            })),
            default: None,
        }];
        self.host
            .config
            .lock()
            .unwrap()
            .update_app_config(MEMORY, &manifest, object(json!({"auto_recall": on})))
            .unwrap();
    }

    fn grant(&self, namespace: &str, condition: GrantCondition) {
        self.host
            .kernel
            .lock()
            .unwrap()
            .issue_grant(
                &chat_app::chat_app_id(),
                &GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: AppId::new(MEMORY),
                        capability: CapabilityName::new(RECALL),
                    },
                    data_scope: DataScope::resources(vec![app_host_kernel::ids::ResourceId::new(
                        format!("memory-ns:{namespace}"),
                    )])
                    .unwrap(),
                    condition,
                    reason: "recall".into(),
                    duration: GrantDuration::NonExpiring,
                },
            )
            .unwrap();
    }

    fn thread(&self) -> String {
        self.host
            .chat_store
            .lock()
            .unwrap()
            .create_thread()
            .unwrap()
            .id
    }

    fn send(&self, thread: &str, message: &str) -> ChatThread {
        tauri::async_runtime::block_on(send_chat_message_with_progress(
            self.host.chat.clone(),
            thread.into(),
            message.into(),
            uuid::Uuid::new_v4().to_string(),
            Arc::new(|_| {}),
        ))
        .unwrap()
        .thread
    }

    fn last_prompt(&self) -> String {
        json!(self.prompts.lock().unwrap().last().unwrap()["messages"]).to_string()
    }
}

fn recalls(thread: &ChatThread) -> Vec<ChatRecallReceipt> {
    let messages = thread.messages();
    let request = messages
        .iter()
        .rev()
        .find_map(|message| message.client_request_id.as_ref())
        .unwrap();
    thread.prompt_receipts[request].recalls.clone()
}

fn about(input: &JsonObject) -> Value {
    let query = input["query"].as_str().unwrap();
    let text = if query.contains("cat") {
        "The cat is called Minka."
    } else {
        "The boiler was serviced in May."
    };
    json!({"status": "ok", "memories": [{"text": text, "source": "a note"}]})
}

#[test]
fn the_first_message_and_a_new_topic_each_get_their_own_memories() {
    let setup = setup("recall-topics", Box::new(|input, _| Ok(about(input))));
    setup.turn_on(true);
    setup.grant("personal", GrantCondition::Silent);
    let thread = setup.thread();

    let sent = setup.send(&thread, "What is my cat called?");
    assert!(setup.last_prompt().contains("Minka"));
    let shown = recalls(&sent);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].app_name, "Test memory");
    assert_eq!(shown[0].namespace.as_deref(), Some("personal"));
    assert_eq!(
        shown[0].outcome,
        ChatRecallOutcome::Used {
            memories: vec![ChatRecalledMemory {
                text: "The cat is called Minka.".into(),
                source: "a note".into()
            }]
        }
    );

    setup.send(&thread, "When was the boiler serviced?");
    let prompt = setup.last_prompt();
    assert!(prompt.contains("in May"));
    assert!(!prompt.contains("Minka"), "earlier recall must not stay");
    let asked = setup.asked.lock().unwrap();
    assert_eq!(asked[1]["recent"], "What is my cat called?\nok");
    // The kernel attributes the recall to the Run the message shows.
    let kernel = setup.host.kernel.lock().unwrap();
    let run = kernel
        .run_view(&app_host_kernel::ids::RunId::new(
            shown[0].run_id.clone().unwrap(),
        ))
        .unwrap();
    assert_eq!(run.initiating_app(), &chat_app::chat_app_id());
    assert_eq!(run.terminal_state, Some(RunTerminalState::Completed));
}

#[test]
fn nothing_is_asked_while_the_setting_is_off_or_the_permission_is_missing() {
    let setup = setup("recall-off", Box::new(|input, _| Ok(about(input))));
    setup.grant("personal", GrantCondition::Silent);
    let thread = setup.thread();
    assert!(recalls(&setup.send(&thread, "My cat?")).is_empty());
    setup.turn_on(false);
    assert!(recalls(&setup.send(&thread, "My cat?")).is_empty());

    let kernel = setup.host.kernel.clone();
    let grants = kernel
        .lock()
        .unwrap()
        .grant_statuses_for(&chat_app::chat_app_id());
    let grant = grants
        .iter()
        .find(|status| status.grant.scope.provider().as_str() == MEMORY)
        .unwrap();
    kernel
        .lock()
        .unwrap()
        .revoke_grant(&grant.grant.grant_id)
        .unwrap();
    setup.turn_on(true);
    // A prompt for every message would be no automatic recall.
    setup.grant("personal", GrantCondition::RequiresApproval);
    let sent = setup.send(&thread, "My cat?");
    assert_eq!(recalls(&sent)[0].outcome, ChatRecallOutcome::NotAllowed);
    assert!(setup.asked.lock().unwrap().is_empty());
    assert!(!setup.last_prompt().contains("Minka"));
}

#[test]
fn a_permission_of_chat_offers_nothing_to_another_principal() {
    let setup = setup("recall-principal", Box::new(|input, _| Ok(about(input))));
    setup.grant("personal", GrantCondition::Silent);
    let kernel = setup.host.kernel.lock().unwrap();
    let namespaces = |holder: &AppId| offers(&kernel, holder)[0].0.namespaces.len();
    assert_eq!(namespaces(&chat_app::chat_app_id()), 1);
    assert_eq!(namespaces(&AppId::new("identity.other")), 0);
}

#[test]
fn a_slow_a_failing_and_a_malformed_app_never_stop_the_reply() {
    let setup = setup(
        "recall-failures",
        Box::new(|input, cancelled| match input["query"].as_str().unwrap() {
            "slow" => {
                while !cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err("cancelled".into())
            }
            "down" => Err("MCP tool failed: The Hindsight server is not reachable.".into()),
            _ => Ok(json!({"memories": "none"})),
        }),
    );
    setup.turn_on(true);
    setup.grant("personal", GrantCondition::Silent);
    let thread = setup.thread();
    let outcome = |message: &str| {
        let sent = setup.send(&thread, message);
        assert_eq!(sent.messages().last().unwrap().text, "ok");
        recalls(&sent).remove(0).outcome
    };
    assert_eq!(outcome("slow"), ChatRecallOutcome::TimedOut);
    assert_eq!(
        outcome("down"),
        ChatRecallOutcome::Failed {
            reason: "The Hindsight server is not reachable.".into()
        }
    );
    assert!(matches!(
        outcome("broken"),
        ChatRecallOutcome::Failed { .. }
    ));
}

#[test]
fn cancelling_while_an_app_is_asked_cancels_the_message() {
    let setup = setup(
        "recall-cancel",
        Box::new(|_, cancelled| {
            while !cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err("cancelled".into())
        }),
    );
    setup.turn_on(true);
    setup.grant("personal", GrantCondition::Silent);
    let thread = setup.thread();
    let sent = std::thread::scope(|scope| {
        let send = scope.spawn(|| setup.send(&thread, "hello"));
        while setup.asked.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let runs = setup.host.chat_operations.cancel(&thread).unwrap();
        for run in runs {
            setup
                .host
                .kernel
                .lock()
                .unwrap()
                .cancel_pending_invocations_for_run(&run);
        }
        send.join().unwrap()
    });
    assert_eq!(
        sent.messages().last().unwrap().status,
        Some(ChatMessageStatus::Cancelled)
    );
    assert!(setup.prompts.lock().unwrap().is_empty());
}

#[test]
fn a_skipped_namespace_is_shown_only_when_no_other_answered() {
    let setup = setup(
        "recall-namespaces",
        Box::new(|input, _| {
            if input["namespace"] == "work" && !input["query"].as_str().unwrap().contains("off") {
                return Ok(about(input));
            }
            Ok(json!({"status": "skipped", "reason": "Memory is off for this chat."}))
        }),
    );
    setup.turn_on(true);
    setup.grant("personal", GrantCondition::Silent);
    setup.grant("work", GrantCondition::Silent);
    let thread = setup.thread();
    let shown = recalls(&setup.send(&thread, "cat"));
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].namespace.as_deref(), Some("work"));
    let shown = recalls(&setup.send(&thread, "off"));
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0].outcome,
        ChatRecallOutcome::Skipped {
            reason: "Memory is off for this chat.".into()
        }
    );
}

#[test]
fn recalled_text_is_bounded_and_keeps_the_best_matches() {
    let memories = (0..40)
        .map(|index| ChatRecalledMemory {
            text: format!("{index} {}", "x".repeat(5_000)),
            source: "s".repeat(1_000),
        })
        .collect();
    let kept = bounded(memories, LIMITS);
    assert!(kept[0].text.starts_with("0 "));
    let size: usize = kept
        .iter()
        .map(|memory| memory.text.len() + memory.source.len())
        .sum();
    assert!(size <= LIMITS.chars && kept.len() > 1);
}
