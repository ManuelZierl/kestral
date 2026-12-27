//! Images the owner sends with a Chat message, from the send to the provider.

use super::*;
use crate::chat_images::ChatImageRef;
use crate::config::{ConnectorConfigView, ConnectorKind};
use crate::held_files::FilePart;
use base64::{engine::general_purpose::STANDARD, Engine};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nscreenshot";

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(future)
}

struct World {
    path: PathBuf,
    host: Arc<Host>,
    thread: String,
    requests: Arc<Mutex<Vec<JsonObject>>>,
}

/// Chat with a fake model provider that records what it receives.
fn world(label: &str) -> World {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    block_on(upsert_connector_config(
        HostState::direct(&host),
        ConnectorConfigView {
            id: "llm-provider/local".into(),
            kind: ConnectorKind::Ollama,
            base_url: "http://127.0.0.1:11434".into(),
            default_model: "model".into(),
            default_variant: None,
            default_text_verbosity: None,
            secret_refs: BTreeMap::new(),
        },
        false,
    ))
    .unwrap();
    let default = serde_json::json!({"host": {"default_llm_profile": "local"}});
    block_on(update_host_config(
        HostState::direct(&host),
        default.as_object().unwrap().clone(),
    ))
    .unwrap();
    let requests = Arc::default();
    {
        let mut kernel = host.kernel.lock().unwrap();
        llm_provider::install_fake_llm_provider_recording(
            &mut kernel,
            vec![],
            Some(Arc::clone(&requests)),
        )
        .unwrap();
        let prepared = kernel
            .prepare_install_with_grant_origin(
                chat_app::chat_manifest_for_kernel(&kernel),
                chat_app::chat_handlers(host.chat_store.clone()),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    let thread = host.chat_store.lock().unwrap().create_thread().unwrap().id;
    World {
        path,
        host,
        thread,
        requests,
    }
}

impl World {
    fn send(&self, message: &str, with_image: bool) -> Result<SendChatMessageResult, String> {
        let request_id = Uuid::new_v4().to_string();
        let images = with_image.then(|| {
            let status = block_on(put_chat_image_part(
                HostState::direct(&self.host),
                request_id.clone(),
                0,
                FilePart {
                    offset_bytes: 0,
                    total_bytes: PNG.len(),
                    content_base64: STANDARD.encode(PNG),
                },
            ))
            .unwrap();
            ChatImageRef {
                sha256: status.sha256.unwrap(),
                name: "screenshot.png".into(),
            }
        });
        block_on(send_chat_message_with_progress(
            HostState::direct(&self.host),
            self.thread.clone(),
            message.into(),
            images.into_iter().collect(),
            request_id,
            Arc::new(|_| {}),
        ))
    }

    /// The images of each user message in the latest request.
    fn images_sent(&self) -> Vec<Vec<Value>> {
        let requests = self.requests.lock().unwrap();
        requests.last().unwrap()["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "user")
            .map(|message| message["images"].as_array().cloned().unwrap_or_default())
            .collect()
    }

    /// Chat's permissions to send images.
    fn image_grants(&self) -> Vec<app_host_kernel::ids::GrantId> {
        let kernel = self.host.kernel.lock().unwrap();
        kernel
            .grants_for(&chat_app::chat_app_id())
            .into_iter()
            .filter(|grant| {
                matches!(&grant.scope, GrantScope::ExactCapability { capability, .. }
                    if capability.as_str() == llm_provider::GENERATE_WITH_IMAGES)
            })
            .map(|grant| grant.grant_id.clone())
            .collect()
    }
}

#[test]
fn an_image_and_a_later_question_about_it_reach_the_model() {
    let world = world("chat-images-sent");
    let picture = serde_json::json!({"media_type": "image/png", "data": STANDARD.encode(PNG)});
    world.send("Hello", false).unwrap();
    assert!(world.image_grants().is_empty());

    let thread = world.send("What is this?", true).unwrap().thread;
    assert_eq!(world.image_grants().len(), 1);
    assert_eq!(thread.messages()[2].images[0].name, "screenshot.png");
    assert_eq!(world.images_sent(), [vec![], vec![picture.clone()]]);

    world.send("And its color?", false).unwrap();
    assert_eq!(world.images_sent(), [vec![], vec![picture], vec![]]);
    assert_eq!(world.image_grants().len(), 1);

    // Without the permission the chat goes on, and the image stays here.
    for grant in world.image_grants() {
        world
            .host
            .kernel
            .lock()
            .unwrap()
            .revoke_grant(&grant)
            .unwrap();
    }
    world.send("Thanks", false).unwrap();
    assert!(world.images_sent().iter().all(Vec::is_empty));
    let requests = world.requests.lock().unwrap();
    let text = serde_json::to_string(requests.last().unwrap()).unwrap();
    assert!(text.contains("an image of this message is not included any more"));
    drop(requests);
    let _ = std::fs::remove_dir_all(world.path);
}
