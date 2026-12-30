use std::sync::atomic::AtomicUsize;

use app_host_kernel::ids::{CapabilityName, ResourceId};
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome};
use app_host_kernel::manifest::{seal, GrantRequest};
use app_host_kernel::primitives::capability::CapabilityDeclaration;
use app_host_kernel::primitives::grant::{
    DataScope, GrantCondition, GrantDuration, GrantOrigin, GrantScope,
};
use serde_json::Value;

use super::*;
use crate::chat_store::ChatRecallOutcome;
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;

const APP: &str = "test-documents";
const NAMES: [&str; 3] = [DOCUMENT_ADD, DOCUMENT_EXCERPTS, DOCUMENT_REMOVE];

type Calls = Arc<Mutex<Vec<(String, JsonObject)>>>;

struct Setup {
    path: std::path::PathBuf,
    host: Arc<Host>,
    /// What the document app received, with the file part Kestral adds.
    calls: Calls,
    prompts: Arc<Mutex<Vec<Value>>>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn object(value: Value) -> JsonObject {
    value.as_object().unwrap().clone()
}

fn ready() -> Value {
    json!({
        "status": "ready", "size": 2, "unit": "pages",
        "preview": [{"location": "page 1", "text": "Annual report"}],
        "unread": [{"location": "page 2", "reason": "a picture"}]
    })
}

/// A host with a recording model and an app whose `document.add` answers with
/// `answers` in turn, then with `ready`.
fn setup(label: &str, condition: GrantCondition, answers: Vec<Result<Value, String>>) -> Setup {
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
    let calls = Calls::default();
    let prompts = Arc::new(Mutex::new(vec![]));
    let answer = |result: Value| -> CapabilityHandler {
        Box::new(move |_, _| {
            Ok(CapabilityOutcome {
                result: result.clone(),
                artifacts: vec![],
            })
        })
    };
    let step = Arc::new(AtomicUsize::new(0));
    let answers = Arc::new(answers);
    let document_handler = |name: &'static str| -> CapabilityHandler {
        let (files, calls) = (host.surface_files.clone(), calls.clone());
        let (step, answers) = (step.clone(), answers.clone());
        Box::new(move |input, context| {
            let mut bound = memory_contract::bind(name, input, context)?;
            let result = match name {
                DOCUMENT_ADD => {
                    files
                        .documents
                        .bind(&AppId::new(APP), input, context, &mut bound)?;
                    answers
                        .get(step.fetch_add(1, Ordering::SeqCst))
                        .cloned()
                        .unwrap_or_else(|| Ok(ready()))
                }
                DOCUMENT_EXCERPTS => Ok(json!({
                    "complete": false,
                    "excerpts": [{"text": "Revenue was 42", "source": "report.pdf, page 1"}]
                })),
                _ => Ok(json!({"removed": 1})),
            };
            calls.lock().unwrap().push((name.into(), bound));
            result
                .map(|result| CapabilityOutcome {
                    result,
                    artifacts: vec![],
                })
                .map_err(HandlerFailure)
        })
    };
    let mut app = crate::llm_provider::llm_provider_manifest();
    app.app_id = AppId::new(APP);
    app.display_name = "Test documents".into();
    app.connectors.clear();
    app.config_declarations.clear();
    let template = app.capabilities[0].clone();
    app.capabilities = NAMES
        .iter()
        .map(|name| CapabilityDeclaration {
            name: CapabilityName::new(*name),
            input_schema: object(json!({"type": "object", "x-kestral-memory-v1": true})),
            output_schema: None,
            ..template.clone()
        })
        .collect();
    let recorded = prompts.clone();
    let generate: CapabilityHandler = Box::new(move |input, _| {
        recorded.lock().unwrap().push(input["messages"].clone());
        Ok(CapabilityOutcome {
            result: json!({"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}),
            artifacts: vec![],
        })
    });
    let models = json!({"models": [], "refreshed": false});
    let mut kernel = host.kernel.lock().unwrap();
    for (manifest, handlers) in [
        (
            seal(crate::llm_provider::llm_provider_manifest()),
            BTreeMap::from([
                (CapabilityName::new("llm.generate"), generate),
                (
                    CapabilityName::new("llm.models.list"),
                    answer(models.clone()),
                ),
                (CapabilityName::new("llm.models.refresh"), answer(models)),
            ]),
        ),
        (
            seal(app),
            NAMES
                .iter()
                .map(|name| (CapabilityName::new(*name), document_handler(name)))
                .collect(),
        ),
        (
            crate::chat_app::chat_manifest_for_kernel(&kernel),
            crate::chat_app::chat_handlers(host.chat_store.clone()),
        ),
    ] {
        let prepared = kernel
            .prepare_install_with_grant_origin(manifest, handlers, GrantOrigin::SystemBundled)
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    for name in NAMES {
        kernel
            .issue_grant(
                &crate::chat_app::chat_app_id(),
                &GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: AppId::new(APP),
                        capability: CapabilityName::new(name),
                    },
                    data_scope: DataScope::resources(vec![ResourceId::new("memory-ns:chat")])
                        .unwrap(),
                    condition,
                    reason: "documents".into(),
                    duration: GrantDuration::NonExpiring,
                },
            )
            .unwrap();
    }
    drop(kernel);
    Setup {
        path,
        host,
        calls,
        prompts,
    }
}

fn part(name: &str, offset_bytes: usize, total_bytes: usize, content: &[u8]) -> ChatDocumentPart {
    ChatDocumentPart {
        name: name.into(),
        offset_bytes,
        total_bytes,
        content_base64: STANDARD.encode(content),
    }
}

impl Setup {
    fn thread(&self) -> String {
        self.host.chat.store().unwrap().create_thread().unwrap().id
    }

    fn attach(&self, thread: &str, upload: &str, content: &[u8]) -> Result<ChatThread, String> {
        for (index, chunk) in content.chunks(MAX_PART_BYTES).enumerate() {
            let part = part("report.pdf", index * MAX_PART_BYTES, content.len(), chunk);
            put_part(&self.host.chat, thread, upload, &part)?;
        }
        tauri::async_runtime::block_on(add(&self.host.chat, thread.into(), upload.into()))
    }

    fn send(&self, thread: &str, message: &str) -> ChatThread {
        tauri::async_runtime::block_on(crate::chat_runtime::send_chat_message_with_progress(
            self.host.chat.clone(),
            thread.into(),
            message.into(),
            uuid::Uuid::new_v4().to_string(),
            Arc::new(|_| {}),
        ))
        .unwrap()
        .thread
    }

    fn called(&self, name: &str) -> Vec<JsonObject> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(called, _)| called == name)
            .map(|(_, input)| input.clone())
            .collect()
    }

    fn last_prompt(&self) -> String {
        self.prompts.lock().unwrap().last().unwrap().to_string()
    }
}

#[test]
fn a_document_reaches_the_app_in_parts_and_every_reply_uses_its_passages() {
    let setup = setup(
        "documents-flow",
        GrantCondition::Silent,
        vec![
            Ok(json!({"status": "reading", "done": 1, "total": 7, "unit": "MB received"})),
            Ok(json!({"status": "reading", "done": 1, "total": 2, "unit": "pages"})),
        ],
    );
    let thread = setup.thread();
    let content: Vec<u8> = (0..MAX_CALL_BYTES + 5).map(|byte| byte as u8).collect();
    let drafted = setup.attach(&thread, "doc-1", &content).unwrap();
    let [ChatAttachment::Document {
        name, size, unread, ..
    }] = &drafted.draft_attachments[..]
    else {
        panic!("{:?}", drafted.draft_attachments);
    };
    assert_eq!((name.as_str(), *size, unread.len()), ("report.pdf", 2, 1));

    let received: Vec<Vec<u8>> = setup
        .called(DOCUMENT_ADD)
        .iter()
        .map(|call| {
            let file = &call["_kestral"]["file"];
            assert_eq!(file["size_bytes"], content.len());
            STANDARD
                .decode(file["content_base64"].as_str().unwrap())
                .unwrap()
        })
        .collect();
    assert_eq!(received.len(), 3);
    assert_eq!(received.concat(), content);
    // The Run keeps the checksum, not the content.
    let kernel = setup.host.kernel.lock().unwrap();
    assert!(!format!("{:?}", kernel.records()).contains("content_base64"));
    drop(kernel);
    assert!(setup.host.surface_files.documents.lock().is_empty());

    let sent = setup.send(&thread, "What was the revenue?");
    let prompt = setup.last_prompt();
    assert!(prompt.contains("Revenue was 42") && prompt.contains("report.pdf, page 1"));
    assert!(prompt.contains("[attached documents: report.pdf. "));
    assert!(prompt.contains("contain more text than this"));
    let receipt = &sent.prompt_receipts.values().next().unwrap().recalls[0];
    assert!(receipt.documents && matches!(receipt.outcome, ChatRecallOutcome::Used { .. }));

    // A later question still finds the document, with the exchange before it.
    setup.send(&thread, "And the year before?");
    let asked = setup.called(DOCUMENT_EXCERPTS);
    assert_eq!(asked[1]["document_ids"], json!(["doc-1"]));
    assert!(asked[1]["recent"]
        .as_str()
        .unwrap()
        .contains("What was the revenue?"));

    // The app is told to delete the text with the chat, which kept the file.
    let sha256 = drafted.draft_attachments[0].sha256();
    assert_eq!(setup.host.chat.files.read(sha256).unwrap(), content);
    tauri::async_runtime::block_on(crate::chat_threads::delete_thread(&setup.host.chat, thread))
        .unwrap();
    assert!(setup.host.chat.files.read(sha256).is_err());
    assert_eq!(setup.called(DOCUMENT_REMOVE)[0]["document_id"], "doc-1");
}

#[test]
fn a_document_that_cannot_be_read_is_not_attached_and_is_deleted_again() {
    let setup = setup(
        "documents-fail",
        GrantCondition::Silent,
        vec![Err("This PDF needs a password".into())],
    );
    let thread = setup.thread();
    let error = setup.attach(&thread, "doc-1", b"%PDF").unwrap_err();
    assert!(error.contains("needs a password"), "{error}");
    assert_eq!(setup.called(DOCUMENT_REMOVE).len(), 1);
    let stored = setup.host.chat.store().unwrap().get_thread(&thread);
    assert!(stored.unwrap().draft_attachments.is_empty());

    // The same file twice is one attachment, and the second copy goes away.
    setup.attach(&thread, "doc-2", b"%PDF").unwrap();
    let again = setup.attach(&thread, "doc-3", b"%PDF").unwrap();
    assert_eq!(again.draft_attachments.len(), 1);
    assert_eq!(setup.called(DOCUMENT_REMOVE)[1]["document_id"], "doc-3");
    // Removing it from the draft deletes the text.
    let sha256 = again.draft_attachments[0].sha256().to_string();
    tauri::async_runtime::block_on(crate::chat_attachments::remove(
        &setup.host.chat,
        thread,
        sha256,
    ))
    .unwrap();
    assert_eq!(setup.called(DOCUMENT_REMOVE)[2]["document_id"], "doc-2");
}

#[test]
fn reading_stops_when_the_owner_cancels_or_the_app_hangs() {
    let waiting = json!({"status": "reading", "done": 1, "total": 9, "unit": "pages"});
    let setup = setup(
        "documents-cancel",
        GrantCondition::Silent,
        vec![Ok(waiting); 8],
    );
    let thread = setup.thread();
    let error = setup.attach(&thread, "doc-1", b"%PDF").unwrap_err();
    assert!(error.contains("made no progress"), "{error}");

    let uploads = &setup.host.surface_files.documents;
    put_part(
        &setup.host.chat,
        &thread,
        "doc-2",
        &part("a.md", 0, 1, b"a"),
    )
    .unwrap();
    uploads.cancel("doc-2");
    assert!(
        tauri::async_runtime::block_on(add(&setup.host.chat, thread, "doc-2".into())).is_err(),
        "a cancelled upload is gone"
    );
}

#[test]
fn an_app_that_would_ask_each_time_is_not_used() {
    let setup = setup(
        "documents-approval",
        GrantCondition::RequiresApproval,
        vec![],
    );
    let thread = setup.thread();
    let asked = |name| tauri::async_runtime::block_on(app_for(&setup.host.chat, &thread, name));
    let app = asked("report.pdf").unwrap().unwrap();
    assert_eq!((app.allowed, app.name.as_str()), (false, "Test documents"));
    assert_eq!(asked("data.json").unwrap(), None, "nobody can use it");
    assert!(asked("photo.exe").is_err());
    let error = setup.attach(&thread, "doc-1", b"%PDF").unwrap_err();
    assert!(error.contains("has no permission"), "{error}");
    assert!(setup.called(DOCUMENT_ADD).is_empty());
}

#[test]
fn uploads_are_bounded_and_kept_apart() {
    let uploads = DocumentUploads::default();
    let now = Instant::now();
    let append = |thread: &str, upload: &str, part: &ChatDocumentPart| {
        uploads.append(thread, upload, part, now)
    };
    for (name, expected) in [
        ("photo.exe", "PDF, DOCX"),
        ("noextension", "PDF, DOCX"),
        ("a.pdf.docm", "PDF, DOCX"),
    ] {
        let error = append("t", "u", &part(name, 0, 1, b"a")).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    let too_large = part("a.pdf", 0, MAX_DOCUMENT_BYTES + 1, b"a");
    assert!(append("t", "u", &too_large).unwrap_err().contains("32 MB"));
    append("t", "u", &part("a.MARKDOWN", 0, 4, b"ab")).unwrap();
    // Another chat cannot continue it, and a gap ends it.
    assert!(append("other", "u", &part("a.md", 2, 4, b"cd")).is_err());
    append("t", "u", &part("a.md", 0, 4, b"ab")).unwrap();
    assert!(append("t", "u", &part("a.md", 3, 4, b"d")).is_err());

    for index in 0..MAX_UPLOADS {
        append("t", &format!("u{index}"), &part("a.md", 0, 2, b"a")).unwrap();
    }
    assert!(append("t", "more", &part("a.md", 0, 1, b"a")).is_err());
    // An abandoned upload makes room later.
    uploads
        .append("t", "more", &part("a.md", 0, 1, b"a"), now + KEPT_FOR)
        .unwrap();
}

#[test]
fn a_file_nobody_reads_is_attached_for_an_app_that_can_use_it() {
    let setup = setup("documents-data", GrantCondition::Silent, vec![]);
    let thread = setup.thread();
    let mut app = crate::llm_provider::llm_provider_manifest();
    app.app_id = AppId::new("test-tool");
    app.display_name = "Test tool".into();
    app.connectors.clear();
    app.config_declarations.clear();
    app.capabilities.truncate(1);
    app.capabilities[0].name = CapabilityName::new("work");
    app.capabilities[0].input_schema = object(json!({
        "type": "object", "x-kestral-attached-files-v1": true,
    }));
    let handler: CapabilityHandler = Box::new(|_, _| Err(HandlerFailure("unused".into())));
    let mut kernel = setup.host.kernel.lock().unwrap();
    let prepared = kernel
        .prepare_install(
            seal(app),
            BTreeMap::from([(CapabilityName::new("work"), handler)]),
        )
        .unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    kernel
        .issue_grant(
            &crate::chat_app::chat_app_id(),
            &GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: AppId::new("test-tool"),
                    capability: CapabilityName::new("work"),
                },
                data_scope: DataScope::None,
                condition: GrantCondition::Notify,
                reason: "files".into(),
                duration: GrantDuration::NonExpiring,
            },
        )
        .unwrap();
    drop(kernel);

    let app = |name| {
        tauri::async_runtime::block_on(app_for(&setup.host.chat, &thread, name))
            .unwrap()
            .unwrap()
            .name
    };
    assert_eq!(app("data.json"), "Test tool");
    assert_eq!(app("table.csv"), "Test documents", "reading comes first");

    let chat = &setup.host.chat;
    let attach = |upload: &str, content: &[u8]| {
        for (index, chunk) in content.chunks(MAX_PART_BYTES).enumerate() {
            let part = part("data.json", index * MAX_PART_BYTES, content.len(), chunk);
            put_part(chat, &thread, upload, &part).unwrap();
        }
        tauri::async_runtime::block_on(add(chat, thread.clone(), upload.into()))
    };
    let error = attach("big", &vec![0; crate::app_files::MAX_ATTACHED_BYTES + 1]).unwrap_err();
    assert!(error.contains("too large for Test tool"), "{error}");
    let drafted = attach("small", b"{}").unwrap();
    let ChatAttachment::File { sha256, name, .. } = &drafted.draft_attachments[0] else {
        panic!("{:?}", drafted.draft_attachments);
    };
    assert_eq!(name, "data.json");
    assert_eq!(chat.files.read(sha256).unwrap(), b"{}");
    assert!(setup.called(DOCUMENT_ADD).is_empty());

    setup.send(&thread, "Count the entries");
    assert!(setup.last_prompt().contains("[attached files: data.json. "));
    assert!(setup.called(DOCUMENT_EXCERPTS).is_empty());
}
