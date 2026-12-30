use app_host_kernel::ids::{ArtifactTypeName, CapabilityName};
use app_host_kernel::invocation::{
    CapabilityHandler, CapabilityOutcome, InvocationRequest, InvocationResult,
};
use app_host_kernel::manifest::{seal, GrantRequest};
use app_host_kernel::primitives::artifact::ArtifactDraft;
use app_host_kernel::primitives::grant::{
    DataScope, GrantCondition, GrantDuration, GrantOrigin, GrantScope,
};
use app_host_kernel::primitives::run::Initiator;

use super::*;
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;

const APP: &str = "test-files";

struct Setup {
    path: std::path::PathBuf,
    host: Arc<Host>,
    received: Arc<Mutex<JsonObject>>,
    /// What the app answers next.
    answer: Arc<Mutex<Value>>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn object(value: Value) -> JsonObject {
    value.as_object().unwrap().clone()
}

fn schema() -> JsonObject {
    object(json!({
        "type": "object", ATTACHED: true, CREATED: true,
        "properties": {
            "files": {"type": "array", "items": {"type": "string"}},
            "chat_thread_id": {"type": "string", "x-kestral-host-input": "current-chat-thread-id"}
        }
    }))
}

fn file(name: &str, content: &str) -> Value {
    json!({"name": name, "mime_type": "text/plain", "content_base64": STANDARD.encode(content)})
}

impl Setup {
    fn new(label: &str) -> Self {
        let path = startup_test_dir(label);
        let host = build_test_host(path.clone()).unwrap();
        let received = Arc::new(Mutex::new(JsonObject::new()));
        let answer = Arc::new(Mutex::new(json!({"files": []})));
        let handler: CapabilityHandler = {
            let (files, received, answer) =
                (host.surface_files.clone(), received.clone(), answer.clone());
            Box::new(move |input, context| {
                *received.lock().unwrap() = files.app_files.bind(input, context)?;
                let created = files
                    .app_files
                    .keep(answer.lock().unwrap().clone(), context)?;
                Ok(CapabilityOutcome {
                    result: created.result,
                    artifacts: vec![ArtifactDraft {
                        artifact_type: ArtifactTypeName::new("files"),
                        title: created.title.unwrap_or_default(),
                        content: created.content,
                    }],
                })
            })
        };
        let mut app = crate::llm_provider::llm_provider_manifest();
        app.app_id = AppId::new(APP);
        app.connectors.clear();
        app.config_declarations.clear();
        app.capabilities.truncate(1);
        app.capabilities[0].name = CapabilityName::new("work");
        app.capabilities[0].input_schema = schema();
        app.capabilities[0].output_schema = None;
        app.artifact_types = serde_json::from_value(
            json!([{"name": "files", "description": "Files", "json_schema": {"type": "object"}}]),
        )
        .unwrap();
        let mut kernel = host.kernel.lock().unwrap();
        for (manifest, handlers) in [
            (
                seal(app),
                BTreeMap::from([(CapabilityName::new("work"), handler)]),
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
        kernel
            .issue_grant(
                &crate::chat_app::chat_app_id(),
                &GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: AppId::new(APP),
                        capability: CapabilityName::new("work"),
                    },
                    data_scope: DataScope::None,
                    condition: GrantCondition::Silent,
                    reason: "files".into(),
                    duration: GrantDuration::NonExpiring,
                },
            )
            .unwrap();
        drop(kernel);
        Self {
            path,
            host,
            received,
            answer,
        }
    }

    /// A chat whose sent messages hold these files.
    fn thread(&self, files: &[(&str, &[u8])]) -> String {
        let mut store = self.host.chat.store().unwrap();
        let thread = store.create_thread().unwrap().id;
        for (index, (name, content)) in files.iter().enumerate() {
            let sha256 = self
                .host
                .chat
                .files
                .keep(content, |sha256| Ok(sha256.to_owned()));
            let attachment = ChatAttachment::File {
                sha256: sha256.unwrap(),
                name: (*name).into(),
                byte_length: content.len() as u64,
            };
            let id = index.to_string();
            store
                .append_user_message_with(&thread, "use it".into(), vec![attachment], id.clone())
                .unwrap();
            store.complete_request(&thread, &id, vec![]).unwrap();
        }
        thread
    }

    fn call(&self, caller: AppId, input: Value) -> Result<InvocationResult, String> {
        let run_id = {
            let mut kernel = self.host.kernel.lock().unwrap();
            kernel
                .start_run(
                    Initiator::App {
                        app_id: caller,
                        reason: "test".into(),
                    },
                    "test",
                )
                .unwrap()
        };
        let capability = CapabilityRef {
            provider: AppId::new(APP),
            capability: CapabilityName::new("work"),
        };
        let request = InvocationRequest {
            data_scope: DataScope::None,
            input: object(input),
        };
        let prepared = self
            .host
            .kernel
            .lock()
            .unwrap()
            .prepare_invocation(&run_id, &capability, request)
            .map_err(|error| error.to_string());
        crate::invocation_executor::execute(
            &self.host.kernel,
            &run_id,
            prepared,
            app_host_kernel::primitives::run::RunTerminalState::Failed,
            |authorized| authorized.execute(),
        )
        .map(|outcome| outcome.result)
        .map_err(crate::invocation_executor::Failure::message)
    }

    fn work(&self, input: Value) -> Result<Artifact, String> {
        match self.call(crate::chat_app::chat_app_id(), input)? {
            InvocationResult::Completed { artifacts, .. } => Ok(artifacts[0].clone()),
            other => Err(format!("{other:?}")),
        }
    }

    fn stored(&self) -> usize {
        std::fs::read_dir(self.path.join("stored-files/artifacts"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }
}

#[test]
fn a_backend_gets_the_named_files_of_the_calling_chat_only() {
    let setup = Setup::new("app-files-input");
    let thread = setup.thread(&[("a.csv", b"old"), ("b.csv", b"other"), ("a.csv", b"new")]);
    setup
        .work(json!({"files": ["a.csv"], "chat_thread_id": thread}))
        .unwrap();
    assert_eq!(
        Value::Object(setup.received.lock().unwrap().clone()),
        json!({
            "files": ["a.csv"],
            "_kestral": {"files": [
                {"name": "a.csv", "size_bytes": 3, "content_base64": STANDARD.encode("new")}
            ]}
        }),
        "the newest file of that name, and no thread ID"
    );

    setup.work(json!({"files": []})).unwrap();
    assert!(!setup.received.lock().unwrap().contains_key("_kestral"));

    let empty = setup.thread(&[]);
    for (input, expected) in [
        (
            json!({"files": ["c.csv"], "chat_thread_id": thread}),
            "Attached to this chat: a.csv, b.csv",
        ),
        (
            json!({"files": ["a.csv"], "chat_thread_id": empty}),
            "No file is attached to this chat",
        ),
        (json!({"files": ["a.csv"]}), "only be used from the chat"),
    ] {
        let error = setup.work(input).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn another_app_cannot_name_a_chat() {
    let setup = Setup::new("app-files-other");
    let thread = setup.thread(&[("a.csv", b"private")]);
    let input = json!({"files": ["a.csv"], "chat_thread_id": thread});
    // The app may call itself, but the files belong to Chat.
    setup
        .host
        .kernel
        .lock()
        .unwrap()
        .issue_grant(
            &AppId::new(APP),
            &GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: AppId::new(APP),
                    capability: CapabilityName::new("work"),
                },
                data_scope: DataScope::None,
                condition: GrantCondition::Silent,
                reason: "self".into(),
                duration: GrantDuration::NonExpiring,
            },
        )
        .unwrap();
    let result = format!("{:?}", setup.call(AppId::new(APP), input));
    assert!(result.contains("Only this chat can hand over"), "{result}");
}

#[test]
fn files_that_are_too_large_together_are_refused() {
    let setup = Setup::new("app-files-large");
    let half = vec![1; MAX_ATTACHED_BYTES / 2 + 1];
    let other = vec![2; MAX_ATTACHED_BYTES / 2 + 1];
    let thread = setup.thread(&[("a.bin", &half), ("b.bin", &other)]);
    let error = setup
        .work(json!({"files": ["a.bin", "b.bin"], "chat_thread_id": thread}))
        .unwrap_err();
    assert!(error.contains("up to 6 MB"), "{error}");
}

#[test]
fn created_files_are_stored_once_and_leave_with_their_artifact() {
    let setup = Setup::new("app-files-output");
    *setup.answer.lock().unwrap() = json!({
        "output": "done",
        "files": [file("a.txt", "alpha"), file("b.txt", "beta")],
        "record": {"code": "secret program"}
    });
    let result = setup
        .call(crate::chat_app::chat_app_id(), json!({}))
        .unwrap();
    let InvocationResult::Completed {
        result: output,
        artifacts,
        ..
    } = result
    else {
        panic!("{result:?}");
    };
    assert_eq!(
        output,
        json!({"output": "done", "files": [
            {"name": "a.txt", "mime_type": "text/plain", "size_bytes": 5},
            {"name": "b.txt", "mime_type": "text/plain", "size_bytes": 4}
        ]})
    );
    let first = &artifacts[0];
    assert_eq!(first.title, "a.txt, b.txt");
    assert_eq!(first.content["record"]["code"], "secret program");
    let sha256 = |index: usize| first.content["files"][index]["sha256"].as_str().unwrap();
    let files = &setup.host.surface_files.app_files;
    let read = files.read(first, sha256(0)).unwrap();
    assert_eq!(
        (read.name.as_str(), read.content_base64),
        ("a.txt", STANDARD.encode("alpha"))
    );
    assert!(files.read(first, &"0".repeat(64)).is_err());

    // The second artifact shares one file with the first.
    *setup.answer.lock().unwrap() = json!({"files": [file("again.txt", "alpha")]});
    let second = setup.work(json!({})).unwrap();
    assert_eq!(setup.stored(), 2);
    let state = || crate::HostState::direct(&setup.host);
    let purge = |artifact: &Artifact| {
        tauri::async_runtime::block_on(crate::purge_artifact(state(), artifact.artifact_id.clone()))
            .unwrap()
    };
    let purged = purge(first);
    assert_eq!(setup.stored(), 1);
    assert!(files.read(&purged, sha256(0)).is_err());
    assert!(files.read(&second, sha256(0)).is_ok());
    purge(&second);
    assert_eq!(setup.stored(), 0);
}

#[test]
fn a_file_of_a_running_call_survives_a_cleanup() {
    let setup = Setup::new("app-files-arriving");
    let files = &setup.host.surface_files.app_files;
    let mut kernel = setup.host.kernel.lock().unwrap();
    let app_id = crate::chat_app::chat_app_id();
    let run_id = kernel
        .start_run(
            Initiator::App {
                app_id,
                reason: "test".into(),
            },
            "test",
        )
        .unwrap();
    files
        .host()
        .unwrap()
        .created
        .keep(b"new", |sha256| {
            files.arriving().push((run_id.clone(), sha256.into()));
            Ok(())
        })
        .unwrap();
    files.collect(&kernel).unwrap();
    assert_eq!(setup.stored(), 1);
    kernel
        .end_run(
            &run_id,
            app_host_kernel::primitives::run::RunTerminalState::Failed,
        )
        .unwrap();
    files.collect(&kernel).unwrap();
    assert_eq!(setup.stored(), 0);
}

#[test]
fn unusable_results_fail_the_call_and_store_nothing() {
    let setup = Setup::new("app-files-bad");
    let bad = |name: &str| json!({"files": [file("ok.txt", "ok"), file(name, "x")]});
    let mut answers: Vec<Value> = [
        "",
        "../a.txt",
        "a/b.txt",
        "a\\b.txt",
        ".hidden",
        "a\u{202e}txt.exe",
        "OK.txt",
        " a",
        "a\n.txt",
    ]
    .map(bad)
    .into();
    answers.extend([
        json!({"text": "no files"}),
        json!({"files": [{"name": "a", "mime_type": "html", "content_base64": ""}]}),
        json!({"files": [{"name": "a", "mime_type": "text/plain", "content_base64": "%"}]}),
        json!({"files": vec![file("a", "a"); MAX_CREATED_FILES + 1]}),
    ]);
    for answer in answers {
        *setup.answer.lock().unwrap() = answer.clone();
        assert!(setup.work(json!({})).is_err(), "{answer}");
        assert_eq!(setup.stored(), 0, "{answer}");
    }
}

#[test]
fn a_package_must_declare_what_the_contracts_need() {
    let manifest = crate::llm_provider::llm_provider_manifest();
    let mut declaration = manifest.capabilities[0].clone();
    declaration.input_schema = schema();
    assert_eq!(declaration_error(&declaration, true), None);
    assert!(declaration_error(&declaration, false)
        .unwrap()
        .contains("artifact type"));
    for missing in ["files", "chat_thread_id"] {
        let mut incomplete = declaration.clone();
        incomplete.input_schema["properties"]
            .as_object_mut()
            .unwrap()
            .remove(missing);
        assert!(declaration_error(&incomplete, true).is_some(), "{missing}");
    }
}
