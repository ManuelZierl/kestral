//! Driver for `apps/documents/qualify.py`: real startup apps, the installed
//! Documents package, File Broker reads and Chat turns against a real model
//! endpoint. It records what happened; the script judges the answers.

use super::*;
use crate::config::{ConnectorConfigView, ConnectorKind};
use app_host_kernel::ids::SurfaceName;
use app_host_kernel::invocation::InvocationResult;
use app_host_kernel::primitives::surface::ActionIntent;
use serde_json::json;

const DOCUMENTS: &str = "com.ma-zierl.documents";
const PROFILE: &str = "llm-provider/qualification";

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}; see apps/documents/README.md"))
}

/// One confirmed action of the installed Documents surface.
async fn act(
    host: &Arc<Host>,
    binding: &SurfaceBinding,
    provider: &AppId,
    capability: &str,
    data_scope: DataScope,
    input: Value,
) -> Value {
    let outcome = submit_action(
        HostState::direct(host),
        binding.clone(),
        ActionIntent {
            capability: CapabilityRef {
                provider: provider.clone(),
                capability: CapabilityName::new(capability),
            },
            input: input.as_object().unwrap().clone(),
            data_scope,
            goal: "qualification".into(),
        },
    )
    .await
    .unwrap();
    match outcome.result {
        InvocationResult::Completed { result, .. } => result,
        other => panic!("{capability}: {other:?}"),
    }
}

/// Read one shared file in ranges and index it, as the surface does.
async fn index(host: &Arc<Host>, binding: &SurfaceBinding, folder: &str, name: &str) -> Value {
    let documents = AppId::new(DOCUMENTS);
    let broker = file_resources::file_broker_app_id();
    let (mut offset, mut version, upload) = (0, Value::Null, Uuid::new_v4().to_string());
    let preview = loop {
        let part = act(
            host,
            binding,
            &broker,
            "file.read-range",
            DataScope::resources(vec![ResourceId::new(folder)]).unwrap(),
            json!({"resource_id": folder, "relative_path": name, "offset_bytes": offset,
                   "limit_bytes": 524288, "file_version": version}),
        )
        .await;
        version = part["file_version"].clone();
        let done = part["end_of_file"] == true;
        let mut segment = json!({"resource_id": folder, "path": name, "upload": upload, "offset": offset,
            "total_bytes": part["total_bytes"], "content_base64": part["content_base64"]});
        if done {
            segment["format"] = name.rsplit('.').next().unwrap().into();
            segment["pages"] = 50.into();
            segment["chunk_chars"] = 1200.into();
        }
        let tool = if done { "preview" } else { "stage" };
        let result = act(host, binding, &documents, tool, DataScope::None, segment).await;
        if done {
            break result;
        }
        offset += part["bytes_read"].as_u64().unwrap();
    };
    let input = json!({"token": preview["token"], "excerpts": 6});
    act(host, binding, &documents, "index", DataScope::None, input).await;
    json!({"path": name, "chunks": preview["count"], "gaps": preview["gaps"]})
}

#[test]
#[ignore = "run by apps/documents/qualify.py with a model endpoint"]
fn grounded_chat_answers_from_indexed_documents() {
    let questions: Vec<String> = serde_json::from_str(&setting("KESTRAL_QA_QUESTIONS")).unwrap();
    let fixtures = PathBuf::from(setting("KESTRAL_QA_FIXTURES"));
    let package = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/documents/dist");
    let path = startup_test_dir("grounded-chat");
    let host = build_test_host(path.clone()).unwrap();
    let documents = AppId::new(DOCUMENTS);
    let report = tauri::async_runtime::block_on(async {
        initialize_startup_apps(HostState::direct(&host))
            .await
            .unwrap();
        upsert_connector_config(
            HostState::direct(&host),
            ConnectorConfigView {
                id: PROFILE.into(),
                kind: ConnectorKind::OpenAiCompatible,
                base_url: setting("KESTRAL_QA_ENDPOINT"),
                default_model: setting("KESTRAL_QA_MODEL"),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::new(),
            },
            false,
        )
        .await
        .unwrap();
        let patch = json!({"host": {"default_llm_profile": "qualification"}});
        update_host_config(HostState::direct(&host), patch.as_object().unwrap().clone())
            .await
            .unwrap();

        let inspection = inspect_package(HostState::direct(&host), package.into()).unwrap();
        assert!(inspection.installable, "{:?}", inspection.blocking_error);
        let apps = install_app(
            HostState::direct(&host),
            inspection.staged_id,
            inspection.package_digest,
        )
        .await
        .unwrap();
        let installed = apps.iter().find(|app| app.id == DOCUMENTS).unwrap();
        assert_eq!(
            installed.status,
            crate::app_manager::AppStatus::Active,
            "{:?}",
            installed.status_detail
        );

        let folder =
            register_file_resource(HostState::direct(&host), fixtures.to_str().unwrap().into())
                .await
                .unwrap()
                .resource
                .resource_id;
        grant_file_resource_access(
            HostState::direct(&host),
            documents.clone(),
            folder.clone(),
            vec![FileResourceGrantOperation::ReadRange],
        )
        .await
        .unwrap();
        let binding = open_surface(
            HostState::direct(&host),
            documents.clone(),
            SurfaceName::new("library"),
        )
        .await
        .unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&fixtures)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let mut indexed = Vec::new();
        for name in names {
            indexed.push(index(&host, &binding, folder.as_str(), &name).await);
        }

        // The one permission the user guide asks for before Chat may search.
        issue_editor_grant(
            HostState::direct(&host),
            GrantEditorRequest {
                holder: chat_app::chat_app_id(),
                scope: GrantScope::ExactCapability {
                    provider: documents.clone(),
                    capability: CapabilityName::new("memory.query"),
                },
                data_scope: DataScope::resources(vec![ResourceId::new("memory-ns:chat")]).unwrap(),
                condition: GrantCondition::RequiresApproval,
                duration: GrantDuration::NonExpiring,
                reason: "Search indexed documents".into(),
                allow_all_provider_scope: false,
                acknowledge_less_interactive_mcp: false,
            },
        )
        .await
        .unwrap();

        let mut answers = Vec::new();
        for question in questions {
            let seen = evidence(&host, &documents).len();
            let logged = host.kernel.lock().unwrap().records().len();
            let started = std::time::Instant::now();
            let thread = create_chat_thread(HostState::direct(&host), None)
                .await
                .unwrap();
            let sent = send_chat_message_with_progress(
                HostState::direct(&host),
                thread.id,
                question.clone(),
                Uuid::new_v4().to_string(),
                Arc::new(|_| {}),
            )
            .await;
            let (answer, status) = match sent {
                Ok(sent) => {
                    let reply = sent.thread.messages().pop().unwrap();
                    (reply.text, json!(reply.status))
                }
                Err(error) => (error, json!("error")),
            };
            // CI shows this line while a slow model works on the next question.
            println!("{:?} after {:?}: {answer}", question, started.elapsed());
            answers.push(json!({
                "question": question, "answer": answer, "status": status,
                "seconds": started.elapsed().as_secs(),
                "failures": failures(&host, logged),
                "retrieved": evidence(&host, &documents)[seen..],
            }));
        }
        json!({"documents": indexed, "answers": answers})
    });
    std::fs::write(
        setting("KESTRAL_QA_OUTPUT"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

/// Everything Documents returned so far, from the artifacts of its Runs.
fn evidence(host: &Arc<Host>, documents: &AppId) -> Vec<Value> {
    let kernel = host.kernel.lock().unwrap();
    let mut found: Vec<_> = kernel
        .artifacts()
        .filter(|artifact| artifact.provenance.produced_by == *documents)
        .collect();
    found.sort_by_key(|artifact| artifact.provenance.recorded_at);
    found
        .into_iter()
        .map(|artifact| artifact.content.clone())
        .collect()
}

/// Failed invocations after the first `logged` ledger records.
fn failures(host: &Arc<Host>, logged: usize) -> Vec<Value> {
    let kernel = host.kernel.lock().unwrap();
    kernel.records()[logged..]
        .iter()
        .filter(|record| matches!(record.event, LedgerEvent::CapabilityFailed { .. }))
        .map(|record| json!(record.event))
        .collect()
}
