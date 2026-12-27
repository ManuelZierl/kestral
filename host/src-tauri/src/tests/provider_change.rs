//! Provider and credential edits against an active Chat send. A send pins one
//! whole provider profile; an edit either completes before the send is
//! admitted or is refused until the send finishes.

use super::*;
use crate::config::{ConnectorConfigView, ConnectorKind, LlmProfileRuntime};
use app_host_kernel::invocation::HandlerFailure;
use std::sync::mpsc;

const PROFILE: &str = "llm-provider/local";
const OTHER_PROFILE: &str = "llm-provider/other";
const REFUSAL: &str = "cancel or finish running Chat messages";

type Observed = Arc<Mutex<Vec<(String, LlmProfileRuntime, LlmProfileRuntime)>>>;

fn connector(id: &str, model: &str) -> ConnectorConfigView {
    ConnectorConfigView {
        id: id.into(),
        kind: ConnectorKind::Ollama,
        base_url: "http://127.0.0.1:11434".into(),
        default_model: model.into(),
        default_variant: None,
        default_text_verbosity: None,
        secret_refs: BTreeMap::new(),
    }
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(future)
}

fn upsert(host: &Arc<Host>, view: ConnectorConfigView) -> Result<ConnectorConfigView, String> {
    block_on(upsert_connector_config(
        HostState::direct(host),
        view,
        false,
    ))
}

fn select_default(host: &Arc<Host>, profile: &str) -> Result<HostConfig, String> {
    let patch = serde_json::json!({"host": {"default_llm_profile": profile}});
    block_on(update_host_config(
        HostState::direct(host),
        patch.as_object().unwrap().clone(),
    ))
}

fn active_profile(host: &Arc<Host>) -> LlmProfileRuntime {
    host.config
        .lock()
        .unwrap()
        .current_llm_profile()
        .unwrap()
        .unwrap()
}

/// A host with Chat and an LLM provider whose `llm.generate` handler records
/// the profile it was asked for, as host config resolves it when the model
/// call starts and again when it ends. `gate` runs between the two reads.
fn host_with_recording_provider(
    label: &str,
    gate: impl Fn() + Send + Sync + 'static,
) -> (PathBuf, Arc<Host>, Observed) {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    upsert(&host, connector(PROFILE, "old-model")).unwrap();
    upsert(&host, connector(OTHER_PROFILE, "other-model")).unwrap();
    select_default(&host, "local").unwrap();

    let observed = Observed::default();
    let recorded = observed.clone();
    let config = host.config.clone();
    let generate: CapabilityHandler = Box::new(move |input, _| {
        let id = input
            .get("profile")
            .and_then(Value::as_str)
            .ok_or_else(|| HandlerFailure("Chat did not pin a provider profile".into()))?
            .to_string();
        let resolve = || {
            config
                .lock()
                .unwrap()
                .llm_profile(&id)
                .map_err(HandlerFailure)
        };
        let started = resolve()?;
        gate();
        let finished = resolve()?;
        recorded.lock().unwrap().push((id, started, finished));
        Ok(CapabilityOutcome {
            result: serde_json::json!({
                "message": {"role": "assistant", "content": "ok"},
                "finish_reason": "stop"
            }),
            artifacts: vec![],
        })
    });
    let models = || -> CapabilityHandler {
        Box::new(|_, _| {
            Ok(CapabilityOutcome {
                result: serde_json::json!({"models": [], "refreshed": false}),
                artifacts: vec![],
            })
        })
    };
    {
        let mut kernel = host.kernel.lock().unwrap();
        let prepared = kernel
            .prepare_install_with_grant_origin(
                seal(llm_provider::llm_provider_manifest()),
                BTreeMap::from([
                    (CapabilityName::new("llm.generate"), generate),
                    (
                        CapabilityName::new(llm_provider::GENERATE_WITH_IMAGES),
                        models(),
                    ),
                    (CapabilityName::new("llm.models.list"), models()),
                    (CapabilityName::new("llm.models.refresh"), models()),
                ]),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
        let prepared = kernel
            .prepare_install_with_grant_origin(
                chat_app::chat_manifest_for_kernel(&kernel),
                chat_app::chat_handlers(host.chat_store.clone()),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    (path, host, observed)
}

fn new_thread(host: &Arc<Host>) -> String {
    host.chat_store.lock().unwrap().create_thread().unwrap().id
}

fn send(host: &Arc<Host>, thread_id: String) -> Result<SendChatMessageResult, String> {
    block_on(send_chat_message_with_progress(
        HostState::direct(host),
        thread_id,
        "hello".into(),
        vec![],
        Uuid::new_v4().to_string(),
        Arc::new(|_| {}),
    ))
}

#[test]
fn provider_and_credential_edits_are_refused_while_a_chat_send_is_active() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (entered_tx, release_rx) = (Mutex::new(entered_tx), Mutex::new(release_rx));
    let (path, host, observed) =
        host_with_recording_provider("provider-edit-during-send", move || {
            entered_tx.lock().unwrap().send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
        });
    let before = active_profile(&host);
    let thread_id = new_thread(&host);
    let sender = {
        let host = host.clone();
        let thread_id = thread_id.clone();
        std::thread::spawn(move || send(&host, thread_id))
    };
    entered_rx.recv().unwrap();

    // The model call is in flight, outside the kernel lock. Every provider or
    // provider-credential edit is refused rather than queued behind it.
    let refused = [
        (
            "update_host_config",
            select_default(&host, "other").map(|_| ()),
        ),
        (
            "upsert_connector_config",
            upsert(&host, connector(PROFILE, "new-model")).map(|_| ()),
        ),
        (
            "delete_connector_config",
            block_on(delete_connector_config(
                HostState::direct(&host),
                OTHER_PROFILE.into(),
            )),
        ),
        (
            "put_secret",
            block_on(put_secret(
                HostState::direct(&host),
                AppId::new("llm-provider"),
                "rotated-key".into(),
                "secret".into(),
            )),
        ),
        (
            "clear_secret",
            block_on(clear_secret(
                HostState::direct(&host),
                AppId::new("llm-provider"),
                "rotated-key".into(),
            )),
        ),
    ];
    for (command, result) in refused {
        let error = result.expect_err(command);
        assert!(error.contains(REFUSAL), "{command}: {error}");
    }
    assert_eq!(active_profile(&host), before);
    assert!(!host
        .config
        .lock()
        .unwrap()
        .has_secret(&AppId::new("llm-provider"), "rotated-key")
        .unwrap());

    release_tx.send(()).unwrap();
    let thread = sender.join().unwrap().unwrap().thread;
    assert!(thread.messages().iter().any(|message| message.text == "ok"));
    assert_eq!(
        observed.lock().unwrap().as_slice(),
        [(PROFILE.to_string(), before.clone(), before)]
    );

    // Once the send has finished, the same edits are admitted again.
    upsert(&host, connector(PROFILE, "new-model")).unwrap();
    select_default(&host, "other").unwrap();
    assert_eq!(active_profile(&host).connector_id, OTHER_PROFILE);

    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn a_send_racing_a_provider_edit_sees_one_whole_profile() {
    let (path, host, observed) = host_with_recording_provider("provider-edit-race", || {
        std::thread::sleep(std::time::Duration::from_millis(5));
    });
    let old = active_profile(&host);
    for round in 0..12 {
        upsert(&host, connector(PROFILE, "old-model")).unwrap();
        let thread_id = new_thread(&host);
        let start = Arc::new(std::sync::Barrier::new(2));
        let sender = {
            let (host, start) = (host.clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                send(&host, thread_id)
            })
        };
        // Alternate which side reaches the race first so both orders occur.
        start.wait();
        if round % 2 == 0 {
            std::thread::yield_now();
        }
        let edit = upsert(&host, connector(PROFILE, "new-model"));
        sender.join().unwrap().unwrap();

        let (id, started, finished) = observed.lock().unwrap().pop().unwrap();
        assert_eq!(id, PROFILE);
        // One model call never observes two configurations.
        assert_eq!(started, finished);
        let new = LlmProfileRuntime {
            default_model: "new-model".into(),
            ..old.clone()
        };
        assert!(started == old || started == new, "{started:?}");
        match edit {
            // A refused edit leaves the profile untouched.
            Err(error) => {
                assert!(error.contains(REFUSAL), "{error}");
                assert_eq!(started, old);
                assert_eq!(active_profile(&host), old);
            }
            // An admitted edit landed before or after the whole send.
            Ok(_) => assert_eq!(active_profile(&host), new),
        }
    }

    drop(host);
    let _ = std::fs::remove_dir_all(path);
}
