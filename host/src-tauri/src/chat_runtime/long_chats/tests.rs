use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;

use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, HandlerFailure};
use app_host_kernel::manifest::seal;
use app_host_kernel::primitives::grant::GrantOrigin;

use super::super::send_chat_message_with_progress;
use super::*;
use crate::chat_store::{ChatMessageRole, ChatMessageStatus};
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;

struct Setup {
    path: PathBuf,
    host: Arc<Host>,
    thread_id: String,
    /// The messages of every request the model got, as text.
    requests: Arc<Mutex<Vec<String>>>,
    summaries: Arc<AtomicUsize>,
    broken: Arc<AtomicBool>,
    /// Long notes, which must be shortened.
    verbose: Arc<AtomicBool>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn message(index: usize) -> ChatMessage {
    ChatMessage {
        attachments: vec![],
        imported: None,
        message_id: format!("m{index}"),
        role: if index.is_multiple_of(2) {
            ChatMessageRole::User
        } else {
            ChatMessageRole::Assistant
        },
        text: format!("Fact {index} is told here. {}", "word ".repeat(70)),
        reasoning: None,
        run_id: None,
        artifact_ids: vec![],
        status: Some(ChatMessageStatus::Completed),
        client_request_id: None,
        created_at: "2026-01-01T00:00:00Z".into(),
        completed_at: None,
    }
}

/// A chat with 60 messages of about 100 tokens and room for about 1,000.
fn setup(label: &str, settings: Value) -> Setup {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(async {
        crate::upsert_connector_config(
            crate::HostState::direct(&host),
            crate::config::ConnectorConfigView {
                id: "llm-provider/local".into(),
                kind: crate::config::ConnectorKind::Ollama,
                base_url: "http://127.0.0.1:1".into(),
                default_model: "model".into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::new(),
            },
            false,
        )
        .await
        .unwrap();
        let default = json!({"host": {"default_llm_profile": "local"}});
        crate::update_host_config(
            crate::HostState::direct(&host),
            default.as_object().unwrap().clone(),
        )
        .await
        .unwrap();
    });
    let mut config = json!({"max_iterations": 10, "history_tokens": 1_000});
    config
        .as_object_mut()
        .unwrap()
        .extend(settings.as_object().unwrap().clone());
    let requests = Arc::new(Mutex::new(vec![]));
    let summaries = Arc::new(AtomicUsize::new(0));
    let broken = Arc::new(AtomicBool::new(false));
    let verbose = Arc::new(AtomicBool::new(false));
    let generate: CapabilityHandler = {
        let (requests, summaries, broken) = (requests.clone(), summaries.clone(), broken.clone());
        let verbose = verbose.clone();
        Box::new(move |input, _| {
            let text = input["messages"].to_string();
            let reply = if text.contains("You take notes") {
                if broken.load(Ordering::Acquire) {
                    return Err(HandlerFailure("provider_server: down".into()));
                }
                let number = summaries.fetch_add(1, Ordering::AcqRel) + 1;
                let more = if verbose.load(Ordering::Acquire) {
                    " with many words".repeat(30)
                } else {
                    String::new()
                };
                format!("Notes {number}{more}")
            } else if text.contains("You shorten notes") {
                "Shortened".into()
            } else {
                "ok".into()
            };
            requests.lock().unwrap().push(text);
            Ok(CapabilityOutcome {
                result: json!({
                    "message": {"role": "assistant", "content": reply},
                    "finish_reason": "stop"
                }),
                artifacts: vec![],
            })
        })
    };
    let models = || -> CapabilityHandler {
        Box::new(|_, _| {
            Ok(CapabilityOutcome {
                result: json!({"models": [], "refreshed": false}),
                artifacts: vec![],
            })
        })
    };
    {
        let mut kernel = host.kernel.lock().unwrap();
        let prepared = kernel
            .prepare_install_with_grant_origin(
                seal(crate::llm_provider::llm_provider_manifest()),
                BTreeMap::from([
                    (CapabilityName::new("llm.generate"), generate),
                    (CapabilityName::new("llm.models.list"), models()),
                    (CapabilityName::new("llm.models.refresh"), models()),
                ]),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
        chat_app::install_chat_app(&mut kernel).unwrap();
        let manifest = kernel
            .installed_app(&chat_app::chat_app_id())
            .unwrap()
            .manifest
            .clone();
        host.config
            .lock()
            .unwrap()
            .update_app_config("chat", &manifest, config.as_object().unwrap().clone())
            .unwrap();
    }
    let thread_id = {
        let mut store = host.chat.store().unwrap();
        let mut thread = store.new_thread(None);
        thread.set_messages((0..60).map(message).collect());
        let id = thread.id.clone();
        store.add_threads(vec![thread]).unwrap();
        id
    };
    Setup {
        path,
        host,
        thread_id,
        requests,
        summaries,
        broken,
        verbose,
    }
}

impl Setup {
    /// Sends a message; returns what the answering request held.
    fn send(&self, id: &str) -> String {
        self.requests.lock().unwrap().clear();
        let result = tauri::async_runtime::block_on(send_chat_message_with_progress(
            self.host.chat.clone(),
            self.thread_id.clone(),
            format!("Question {id}"),
            id.into(),
            Arc::new(|_| {}),
        ))
        .unwrap();
        let reply = result.thread.messages().last().unwrap().clone();
        assert_eq!(reply.text, "ok");
        self.requests.lock().unwrap().last().unwrap().clone()
    }

    fn change(&self, change: ChatHistoryChange) -> Result<ChatThread, String> {
        tauri::async_runtime::block_on(super::change(
            &self.host.chat,
            self.thread_id.clone(),
            change,
        ))
    }

    fn view(&self) -> ChatContextView {
        tauri::async_runtime::block_on(super::view(&self.host.chat, self.thread_id.clone()))
            .unwrap()
    }

    fn thread(&self) -> ChatThread {
        self.host
            .chat
            .store()
            .unwrap()
            .get_thread(&self.thread_id)
            .unwrap()
    }
}

#[test]
fn older_messages_stay_behind_visibly_and_pinned_ones_go_along() {
    let setup = setup("long-chat-newest", json!({}));
    let shown = setup.view().history.unwrap();
    assert!(shown.left_out > 40, "{shown:?}");
    setup
        .change(ChatHistoryChange::Pin {
            message_id: "m4".into(),
        })
        .unwrap();
    assert!(setup
        .change(ChatHistoryChange::Pin {
            message_id: "gone".into()
        })
        .is_err());
    let request = setup.send("one");
    assert!(request.contains("Fact 4 is"));
    assert!(!request.contains("Fact 5 is"));
    assert!(request.contains("Fact 59 is"));
    assert!(request.contains("not included word for word"));
    assert_eq!(setup.summaries.load(Ordering::Acquire), 0);

    let thread = setup.thread();
    assert_eq!(thread.messages().len(), 62);
    let receipt = thread.prompt_receipts.values().last().unwrap();
    let history = receipt.history.as_ref().unwrap();
    assert_eq!(history.pinned, ["m4"]);
    assert_eq!(history.sent + history.left_out + 1, 60);
    assert_eq!(history.summary_digest, None);

    setup
        .change(ChatHistoryChange::Unpin {
            message_id: "m4".into(),
        })
        .unwrap();
    assert!(!setup.send("two").contains("Fact 4 is"));
}

#[test]
fn a_summary_covers_the_beginning_and_is_not_written_for_every_message() {
    let setup = setup("long-chat-summary", json!({"long_chats": "summary"}));
    let request = setup.send("one");
    let written = setup.summaries.load(Ordering::Acquire);
    assert!(written > 1, "the beginning takes several parts");
    // Notes are added to, so that the first ones survive.
    assert!(request.contains("Notes 1\\nNotes 2"));
    assert!(request.contains(&format!("Notes {written}")));
    let requests = setup.requests.lock().unwrap().clone();
    assert!(!requests[0].contains("Already noted") && requests[0].contains("Fact 0 is"));
    assert!(requests[1].contains("Notes 1") && !requests[1].contains("Fact 0 is"));

    let thread = setup.thread();
    let summary = thread.history.summary.clone().unwrap();
    assert!(!summary.run_id.is_empty());
    let receipt = thread.prompt_receipts.values().last().unwrap();
    assert!(receipt.history.as_ref().unwrap().summary_digest.is_some());

    // With eight calls at most, the rest follows with the next message.
    setup.send("two");
    setup.send("three");
    let settled = setup.summaries.load(Ordering::Acquire);
    assert_eq!(setup.view().history.unwrap().left_out, 0);
    setup.send("four");
    assert_eq!(setup.summaries.load(Ordering::Acquire), settled);

    // Written anew after the owner deleted it; the messages are still there.
    setup.change(ChatHistoryChange::DeleteSummary).unwrap();
    assert!(setup.view().history.unwrap().left_out > 0);
    setup.send("five");
    assert!(setup.summaries.load(Ordering::Acquire) > settled);

    // Not used while the owner does not want one.
    setup
        .change(ChatHistoryChange::SetMode {
            mode: Some(LongChats::Newest),
        })
        .unwrap();
    assert!(!setup.send("six").contains("Notes "));
}

#[test]
fn notes_that_grow_too_long_are_shortened() {
    let setup = setup("long-chat-notes", json!({"long_chats": "summary"}));
    setup.verbose.store(true, Ordering::Release);
    setup.send("one");
    let summary = setup.thread().history.summary.unwrap().text;
    assert!(summary.starts_with("Shortened"), "{summary}");
    assert!(crate::chat_app::context_budget::estimate_tokens(&summary) <= 250);
}

#[test]
fn a_failed_summary_does_not_stop_the_reply() {
    let setup = setup("long-chat-broken", json!({"long_chats": "summary"}));
    setup.broken.store(true, Ordering::Release);
    assert!(setup.send("one").contains("Fact 59 is"));
    let problem = setup.thread().history.problem.unwrap();
    assert!(problem.contains("internal error"), "{problem}");
    setup.broken.store(false, Ordering::Release);
    setup.send("two");
    assert_eq!(setup.thread().history.problem, None);
}

#[test]
fn the_room_follows_the_model_the_settings_and_the_reply() {
    let settings = |history_tokens, reply_tokens| Settings {
        long_chats: LongChats::Newest,
        history_tokens,
        reply_tokens,
    };
    let model = |context_window| ModelFacts {
        context_window,
        ..ModelFacts::default()
    };
    let share = |settings: &Settings, mode, window, output, other| {
        let shares = share_out(settings, mode, model(window), output, other);
        (shares.history, shares.reply)
    };
    let plain = settings(None, None);
    let newest = LongChats::Newest;
    assert_eq!(share(&plain, newest, 0, None, 5_000), (16_000, 8_000));
    assert_eq!(share(&plain, newest, 200_000, None, 5_000), (32_000, 8_000));
    assert_eq!(
        share(&plain, LongChats::Everything, 200_000, None, 5_000),
        (187_000, 8_000)
    );
    assert_eq!(share(&plain, newest, 8_192, None, 2_000), (4_144, 2_048));
    // Nothing seems to be left; the provider decides.
    assert_eq!(share(&plain, newest, 4_096, None, 9_000).0, 300);
    let chosen = settings(Some(50_000), Some(20_000));
    assert_eq!(share(&chosen, newest, 0, None, 0), (50_000, 20_000));
    assert_eq!(share(&chosen, newest, 60_000, None, 0), (40_000, 20_000));
    assert_eq!(
        share(&chosen, newest, 60_000, Some(4_000), 0),
        (50_000, 4_000)
    );
    assert_eq!(share(&chosen, newest, 30_000, None, 0), (15_000, 15_000));
}
