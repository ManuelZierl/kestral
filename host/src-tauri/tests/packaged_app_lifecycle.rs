//! End-to-end proof of the packaged MCP app path using a host-owned fixture.
//!
//! - Inspection (no node) asserts the declared capabilities, permissions,
//!   config, custom surface, artifact type, and unsigned signature.
//! - The full lifecycle (node-gated) installs the package, invokes a backend
//!   capability, produces an artifact, survives a simulated restart, and
//!   disables + uninstalls cleanly.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Map, Value};

use app_host_kernel::ids::{AppId, CapabilityName, SurfaceInstanceId, SurfaceName};
use app_host_kernel::invocation::InvocationResult;
use app_host_kernel::kernel::Kernel;
use app_host_kernel::manifest::seal;
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::surface::ActionIntent;
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};
use app_host_kernel::JsonObject;

use host_lib::app_manager::{AppManager, AppStatus};
use host_lib::config::HostConfigService;
use host_lib::package::BackendAuthorityMode;
use host_lib::publisher_trust::SignatureState;
use host_lib::surface_ui::SurfaceUiRegistry;

// -- helpers ------------------------------------------------------------------

struct ApproveAll;
impl TrustedChrome for ApproveAll {
    fn confirm_grant(&self, _p: GrantIssuancePrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }
    fn approve_capability(&self, _p: CapabilityApprovalPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }
    fn confirm_event_subscriptions(&self, _p: EventSubscriptionPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }
    fn show_notice(&self, _n: ChromeNotice) -> Result<(), ChromeNoticeError> {
        Ok(())
    }
}

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Scratch {
    root: PathBuf,
}
impl Scratch {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("packaged-app-e2e-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn obj(value: Value) -> JsonObject {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn lifecycle_data_file(apps_root: &Path) -> PathBuf {
    let app_root = apps_root.join(".data").join(LIFECYCLE_FIXTURE_ID);
    let state: Value =
        serde_json::from_slice(&std::fs::read(app_root.join("app-data-state-v1.json")).unwrap())
            .unwrap();
    let revision = state["active_revision_id"].as_str().unwrap();
    app_root
        .join("app-data-revisions")
        .join(revision)
        .join("items.json")
}

/// Drive one surface action through the kernel's full public action path.
fn submit(
    kernel: &mut Kernel,
    surface_app: &str,
    surface: &str,
    provider: &str,
    capability: &str,
    input: JsonObject,
) -> InvocationResult {
    let binding = kernel
        .open_surface(&AppId::new(surface_app), &SurfaceName::new(surface))
        .expect("open surface");
    let intent = ActionIntent {
        capability: CapabilityRef {
            provider: AppId::new(provider),
            capability: CapabilityName::new(capability),
        },
        input,
        data_scope: app_host_kernel::primitives::grant::DataScope::None,
        goal: capability.to_string(),
    };
    kernel
        .submit_action(&binding, intent)
        .expect("submit")
        .result
}

// -- tests --------------------------------------------------------------------

/// On Windows and macOS the whole backend, parser included, runs in Kestral's
/// sandbox here; on Linux the package starts Bubblewrap for each parse.
#[test]
#[ignore = "requires apps/documents/build.py and fixtures.py"]
fn documents_preview_and_index_through_packaged_surface() {
    let scratch = Scratch::new();
    let mut kernel = Kernel::new(Arc::new(ApproveAll));
    // The package asks for permissions that Chat holds, so Chat must be there.
    let chat = json!({ "app_id": "chat", "version": "0.0.0", "display_name": "Chat", "description": "Holds the permissions." });
    kernel
        .install(seal(serde_json::from_value(chat).unwrap()), BTreeMap::new())
        .unwrap();
    let mut ui = SurfaceUiRegistry::new();
    let mut manager = AppManager::new(
        scratch.root.join("store.json"),
        scratch.root.join("trust.json"),
        scratch.root.join("apps"),
        scratch.root.join("journal.json"),
        true,
    )
    .unwrap();
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/documents/dist");
    let inspection = manager.inspect(&package).unwrap();
    assert!(inspection.installable, "{:?}", inspection.blocking_error);
    let expected = if cfg!(target_os = "linux") {
        BackendAuthorityMode::Unsandboxed
    } else {
        BackendAuthorityMode::Sandboxed
    };
    assert_eq!(inspection.backend_authority_mode, Some(expected));
    manager
        .install(
            &mut kernel,
            &mut ui,
            &inspection.staged_id,
            &inspection.package_digest,
            "2026-07-10T00:00:00Z",
        )
        .unwrap();
    let id = "com.ma-zierl.documents";
    let mut call = |tool, input| match submit(&mut kernel, id, "library", id, tool, obj(input)) {
        InvocationResult::Completed { result, artifacts } => {
            assert_eq!(artifacts[0].content, result);
            result
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(call("list", json!({}))["documents"], json!([]));

    // The page hands the whole file to Kestral; the action names it.
    let page = app_host_kernel::services::surfaces::SurfaceBinding {
        app_id: AppId::new(id),
        surface: SurfaceName::new("library"),
        instance_id: SurfaceInstanceId::new("page"),
    };
    let mut input = json!({
        "resource_id": "fixture", "path": "notes.txt", "format": "txt", "pages": 1, "chunk_chars": 1200,
        "file": manager.hold_surface_file(&page, b"hello world".to_vec()).unwrap(),
    });
    let preview = call("preview", input.clone());
    assert_eq!(preview["preview"][0][3], "hello world");
    assert_eq!(
        preview["sha256"],
        "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
    );
    assert_eq!(
        call("index", json!({"token": preview["token"], "excerpts": 6}))["indexed"],
        1
    );

    let fixtures = std::env::var("KESTRAL_DOCUMENTS_FIXTURES")
        .expect("KESTRAL_DOCUMENTS_FIXTURES names the folder fixtures.py wrote");
    let ocr_only = "OCR text only: figures, charts, photos and handwriting are not interpreted";
    let skipped = "1 image region(s) not read: the page has a text layer, so OCR was skipped";
    for (name, chunks, location, excerpt, gaps) in [
        (
            "annual-report.pdf",
            3,
            "page 2",
            "North quay 641 702",
            json!([["page 3", skipped]]),
        ),
        (
            "invoice-scan.pdf",
            1,
            "page 1",
            "1318.50 EUR",
            json!([["page 1", ocr_only]]),
        ),
        (
            "pump-room-sign.png",
            1,
            "image 1",
            "16 bar",
            json!([["image 1", ocr_only]]),
        ),
        (
            "support-handbook.docx",
            7,
            "paragraph 2",
            "08:00 to 17:00",
            json!([]),
        ),
        (
            "operations.xlsx",
            8,
            "Staff · row 2",
            "Overtime hours=35",
            json!([]),
        ),
    ] {
        let data = std::fs::read(Path::new(&fixtures).join(name)).unwrap();
        input["path"] = json!(name);
        input["file"] = json!(manager.hold_surface_file(&page, data).unwrap());
        input["format"] = json!(name.rsplit('.').next().unwrap());
        input["pages"] = json!(5);
        let preview = call("preview", input.clone());
        assert_eq!(preview["count"], chunks, "{name}: {preview}");
        assert_eq!(preview["gaps"], gaps, "{name}");
        assert!(
            preview["preview"].as_array().unwrap().iter().any(|chunk| {
                chunk[0] == location && chunk[3].as_str().unwrap().contains(excerpt)
            }),
            "{name}: {preview}"
        );
        let indexed = call("index", json!({"token": preview["token"], "excerpts": 6}));
        assert_eq!(indexed["indexed"], chunks, "{name}");
        let reference = json!({"resource_id": "fixture", "path": name});
        assert_eq!(call("remove", reference)["removed"], chunks, "{name}");
    }
}

#[test]
fn packaged_mcp_app_inspects_without_running_code() {
    let scratch = Scratch::new();
    let package = scratch.root.join("package");
    write_mcp_lifecycle_package(&package, None);
    let mut manager = AppManager::in_memory(scratch.root.join("apps"));
    let inspection = manager.inspect(&package).unwrap();

    assert_eq!(inspection.id, LIFECYCLE_FIXTURE_ID);
    let caps: Vec<&str> = inspection
        .capabilities
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(caps.len(), 2);
    for expected in ["add_item", "list_items"] {
        assert!(caps.contains(&expected), "missing capability {expected}");
    }
    assert_eq!(inspection.grant_requests.len(), 2);
    assert_eq!(inspection.config.len(), 1);
    assert!(inspection.surfaces.iter().any(|s| s.has_custom_ui));
    assert!(inspection
        .artifact_types
        .iter()
        .any(|t| t == "item-snapshot"));
    assert!(matches!(inspection.signature, SignatureState::Unsigned));
    assert_eq!(inspection.backend_kind, "mcp-stdio");
    assert!(
        inspection.integrity_ok,
        "integrity: {:?}",
        inspection.integrity_error
    );
    assert!(inspection.installable);
}

#[test]
fn packaged_mcp_app_full_lifecycle() {
    let node = std::process::Command::new("node")
        .arg("--version")
        .output()
        .expect("packaged MCP app lifecycle requires `node` on PATH");
    assert!(node.status.success(), "`node --version` failed");

    let scratch = Scratch::new();
    let package = scratch.root.join("package");
    write_mcp_lifecycle_package(&package, None);
    let store = scratch.root.join("installed-apps.json");
    let apps_root = scratch.root.join("apps");
    let chrome: Arc<dyn TrustedChrome> = Arc::new(ApproveAll);
    let fixture_id = AppId::new(LIFECYCLE_FIXTURE_ID);

    // --- session 1: install, use, and produce an artifact ------------------
    {
        let mut kernel = Kernel::new(chrome.clone());
        let mut surface_ui = SurfaceUiRegistry::new();
        let mut manager = AppManager::new(
            store.clone(),
            scratch.root.join("trust-store.json"),
            apps_root.clone(),
            scratch.root.join("update-journal.json"),
            false,
        )
        .unwrap();

        let inspection = manager.inspect(&package).unwrap();
        manager
            .install(
                &mut kernel,
                &mut surface_ui,
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-07-10T00:00:00Z",
            )
            .unwrap();

        let view = manager
            .status_views(&kernel, &surface_ui)
            .into_iter()
            .find(|v| v.id == LIFECYCLE_FIXTURE_ID)
            .expect("fixture app listed");
        assert_eq!(
            view.status,
            AppStatus::Active,
            "detail: {:?}",
            view.status_detail
        );
        assert!(view.surfaces.iter().any(|s| s.has_custom_ui));

        // Invoke a backend capability → completes and produces an artifact.
        let added = submit(
            &mut kernel,
            LIFECYCLE_FIXTURE_ID,
            "inventory",
            LIFECYCLE_FIXTURE_ID,
            "add_item",
            obj(json!({"title": "Buy milk"})),
        );
        assert!(
            matches!(added, InvocationResult::Completed { .. }),
            "add_item: {added:?}"
        );
        assert!(
            kernel
                .artifacts()
                .any(|a| a.artifact_type.as_str() == "item-snapshot"
                    && a.provenance.produced_by == fixture_id),
            "add_item should produce an item-snapshot artifact"
        );

        // The backend persisted its own data.
        assert!(
            lifecycle_data_file(&apps_root).is_file(),
            "backend must persist items.json in its data directory"
        );
    } // drop → node backend killed (simulated shutdown)

    // --- session 2: restart, verify data survived, then disable/uninstall --
    {
        let mut kernel = Kernel::new(chrome.clone());
        let mut surface_ui = SurfaceUiRegistry::new();
        let mut manager = AppManager::new(
            store.clone(),
            scratch.root.join("trust-store.json"),
            apps_root.clone(),
            scratch.root.join("update-journal.json"),
            false,
        )
        .unwrap();

        // Records persisted → the app re-activates on boot.
        let failures = manager.reactivate_enabled(&mut kernel, &mut surface_ui);
        assert!(failures.is_empty(), "reactivate failed: {failures:?}");
        assert!(kernel.installed_app(&fixture_id).is_ok());

        // The task added before the restart is still there.
        let listed = submit(
            &mut kernel,
            LIFECYCLE_FIXTURE_ID,
            "inventory",
            LIFECYCLE_FIXTURE_ID,
            "list_items",
            Map::new(),
        );
        match listed {
            InvocationResult::Completed { result, .. } => {
                assert!(
                    result.to_string().contains("Buy milk"),
                    "task did not survive restart: {result}"
                );
            }
            other => panic!("list_items not completed: {other:?}"),
        }

        // Disable: the app leaves the kernel; its data file is retained.
        manager
            .set_enabled(&mut kernel, &mut surface_ui, LIFECYCLE_FIXTURE_ID, false)
            .unwrap();
        assert!(kernel.installed_app(&fixture_id).is_err());
        assert!(
            lifecycle_data_file(&apps_root).is_file(),
            "disabled app keeps its data for re-enable"
        );

        // Re-enable, then uninstall (no purge) → gone, payload removed.
        manager
            .set_enabled(&mut kernel, &mut surface_ui, LIFECYCLE_FIXTURE_ID, true)
            .unwrap();
        let mut config = HostConfigService::default();
        manager
            .uninstall(
                &mut kernel,
                &mut surface_ui,
                &mut config,
                LIFECYCLE_FIXTURE_ID,
                false,
                false,
            )
            .unwrap();
        assert!(kernel.installed_app(&fixture_id).is_err());
        assert!(
            !apps_root.join(LIFECYCLE_FIXTURE_ID).exists(),
            "uninstall removes the payload directory"
        );
        assert_eq!(manager.records().count(), 0);
    }
}
#[test]
fn scoped_memory_rejects_cross_identity_reads_and_spoofed_scopes() {
    use app_host_kernel::{
        ids::ResourceId,
        invocation::InvocationRequest,
        kernel::{AuthorizeInvocation, PrepareInvocation},
        manifest::{seal, GrantRequest},
        primitives::{
            grant::{DataScope, GrantCondition, GrantDuration, GrantScope},
            run::Initiator,
        },
    };
    let scratch = Scratch::new();
    let mut kernel = Kernel::new(Arc::new(ApproveAll));
    let mut ui = SurfaceUiRegistry::new();
    let mut manager = AppManager::new(
        scratch.root.join("store.json"),
        scratch.root.join("trust.json"),
        scratch.root.join("apps"),
        scratch.root.join("journal.json"),
        true,
    )
    .unwrap();
    let fixture = scratch.root.join("fixture");
    write_mcp_lifecycle_package(&fixture, None);
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/scoped-memory/dist");
    for path in [fixture, package] {
        let inspection = manager.inspect(&path).unwrap();
        assert!(inspection.installable, "{:?}", inspection.blocking_error);
        manager
            .install(
                &mut kernel,
                &mut ui,
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-07-10T00:00:00Z",
            )
            .unwrap();
    }
    let source = match submit(
        &mut kernel,
        LIFECYCLE_FIXTURE_ID,
        "inventory",
        LIFECYCLE_FIXTURE_ID,
        "add_item",
        obj(json!({"title":"budget"})),
    ) {
        InvocationResult::Completed { artifacts, .. } => artifacts[0].clone(),
        other => panic!("{other:?}"),
    };
    let provider = AppId::new("com.ma-zierl.scoped-memory");
    let scope = |caller: &str, put: bool| {
        let mut ids = vec![ResourceId::new(format!("memory-ns:{caller}"))];
        if put {
            ids.push(ResourceId::new(source.artifact_id.as_str()));
        }
        DataScope::resources(ids).unwrap()
    };
    for caller in ["identity.a", "identity.b"] {
        let mut manifest = host_lib::chat_app::chat_manifest_for_kernel(&kernel).manifest;
        manifest.app_id = AppId::new(caller);
        manifest.capabilities.clear();
        manifest.surfaces.clear();
        manifest.grant_requests.clear();
        kernel.install(seal(manifest), Default::default()).unwrap();
        for tool in ["memory.put", "memory.query"] {
            kernel
                .issue_grant(
                    &AppId::new(caller),
                    &GrantRequest {
                        scope: GrantScope::ExactCapability {
                            provider: provider.clone(),
                            capability: CapabilityName::new(tool),
                        },
                        data_scope: scope(caller, tool == "memory.put"),
                        condition: GrantCondition::RequiresApproval,
                        duration: GrantDuration::NonExpiring,
                        reason: "Test scoped memory".into(),
                    },
                )
                .unwrap();
        }
    }
    let mut call = |caller: &str, namespace: &str, requested: &str, put: bool| {
        let run = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new(caller),
                    reason: "memory".into(),
                },
                "memory",
            )
            .unwrap();
        let input = if put {
            json!({"namespace":namespace,"artifact_id":source.artifact_id})
        } else {
            json!({"namespace":namespace,"query":"budget"})
        };
        let capability = CapabilityRef {
            provider: provider.clone(),
            capability: CapabilityName::new(if put { "memory.put" } else { "memory.query" }),
        };
        let prepared = kernel
            .prepare_invocation(
                &run,
                &capability,
                InvocationRequest {
                    input: obj(input),
                    data_scope: scope(requested, put),
                },
            )
            .unwrap();
        let PrepareInvocation::Prepared(token) = prepared else {
            return None;
        };
        let AuthorizeInvocation::Authorized(token) =
            kernel.authorize_invocation(token.await_approval()).unwrap()
        else {
            panic!("unexpected denial")
        };
        Some(kernel.finalize_invocation(token.execute()).unwrap())
    };
    let put = call("identity.a", "identity.a", "identity.a", true);
    assert!(
        matches!(put, Some(InvocationResult::Completed { .. })),
        "{put:?}"
    );
    assert!(call("identity.b", "identity.a", "identity.a", false).is_none());
    assert!(matches!(
        call("identity.b", "identity.a", "identity.b", false),
        Some(InvocationResult::Failed { .. })
    ));
    let Some(InvocationResult::Completed { result, .. }) =
        call("identity.a", "identity.a", "identity.a", false)
    else {
        panic!("missing recall")
    };
    assert_eq!(
        result["facts"][0]["source_run"],
        source.provenance.run_id.as_str()
    );
    assert_eq!(
        result["facts"][0]["artifact_id"],
        source.artifact_id.as_str()
    );
}

/// Answers every Hindsight API request with one memory filed under
/// `namespace`, enough for the backend to configure banks and recall.
fn fake_hindsight(namespace: &str) -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let body = json!({"results": [{
        "id": "m1",
        "text": "Rent is paid on the first",
        "metadata": {"kestral_namespace": namespace}
    }]})
    .to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut request = vec![0; length];
            let _ = reader.read_exact(&mut request);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

/// Hindsight Memory adopts the scoped memory contract: a namespace bound to
/// one named identity is reachable only through an exact `memory-ns:` grant
/// held by that identity. The kernel refuses other principals before any app
/// code runs; the host binding refuses a scope that does not match the input;
/// and the backend refuses a namespace's grant issued to the wrong principal.
#[test]
fn hindsight_memory_denies_cross_identity_recall() {
    use app_host_kernel::{
        ids::ResourceId,
        invocation::{CapabilityHandler, HandlerFailure, InvocationRequest},
        kernel::{AuthorizeInvocation, PrepareInvocation},
        manifest::{seal, GrantRequest},
        primitives::{
            grant::{DataScope, GrantCondition, GrantDuration, GrantScope},
            run::Initiator,
        },
    };
    const APP: &str = "com.ma-zierl.hindsight-memory";
    const OWNER: &str = "identity.6f1d2c3b-4a5e-4f60-8a7b-9c0d1e2f3a4b";
    const OTHER: &str = "identity.0a1b2c3d-4e5f-4a6b-8c7d-8e9f0a1b2c3d";
    let scratch = Scratch::new();
    let mut kernel = Kernel::new(Arc::new(ApproveAll));
    let mut ui = SurfaceUiRegistry::new();
    let mut manager = AppManager::new(
        scratch.root.join("store.json"),
        scratch.root.join("trust.json"),
        scratch.root.join("apps"),
        scratch.root.join("journal.json"),
        true,
    )
    .unwrap();
    // Stand-ins for Chat, whose capabilities the package's own permissions
    // name, and for two named identities.
    for principal in ["chat", OWNER, OTHER] {
        let mut manifest = host_lib::chat_app::chat_manifest_for_kernel(&kernel).manifest;
        manifest.app_id = AppId::new(principal);
        if principal != "chat" {
            manifest.capabilities.clear();
        }
        manifest.surfaces.clear();
        manifest.grant_requests.clear();
        let handlers = manifest
            .capabilities
            .iter()
            .map(|capability| {
                let unused: CapabilityHandler =
                    Box::new(|_, _| Err(HandlerFailure("unused in this test".into())));
                (capability.name.clone(), unused)
            })
            .collect();
        kernel.install(seal(manifest), handlers).unwrap();
    }
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hindsight-memory/dist");
    let inspection = manager.inspect(&package).unwrap();
    assert!(inspection.installable, "{:?}", inspection.blocking_error);
    manager
        .install(
            &mut kernel,
            &mut ui,
            &inspection.staged_id,
            &inspection.package_digest,
            "2026-07-10T00:00:00Z",
        )
        .unwrap();

    // The conversation card mounts only at a point Chat really declares, and
    // it depends on that point naming the conversation's principal.
    let app = kernel.installed_app(&AppId::new(APP)).unwrap();
    let [contribution] = &app.manifest.extension_contributions[..] else {
        panic!("one contribution expected");
    };
    let chat = kernel.installed_app(&AppId::new("chat")).unwrap();
    let point = chat
        .manifest
        .extension_points
        .iter()
        .find(|point| {
            point.name == contribution.extension_point
                && point.contract_version == contribution.contract_version
        })
        .expect("Chat must declare the exact point and version");
    assert!(point.context_schema["properties"]["principal"].is_object());

    let server = fake_hindsight("finance");
    for (capability, input) in [
        (
            "configure",
            json!({"server_url": server, "processing": {
                "acknowledged": true, "location": "local", "description": "Test server"
            }}),
        ),
        (
            "configure_namespace",
            json!({"namespace": "finance", "title": "Finance", "bank_id": "kestral-finance",
                "principal": OWNER, "chat_access": true, "retention_days": null, "bank_config": {}}),
        ),
    ] {
        let result = submit(&mut kernel, APP, "dashboard", APP, capability, obj(input));
        assert!(
            matches!(result, InvocationResult::Completed { .. }),
            "{result:?}"
        );
    }

    let namespace = |name: &str| {
        DataScope::resources(vec![ResourceId::new(format!("memory-ns:{name}"))]).unwrap()
    };
    let grant = |kernel: &mut Kernel, holder: &str, name: &str| {
        kernel
            .issue_grant(
                &AppId::new(holder),
                &GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: AppId::new(APP),
                        capability: CapabilityName::new("memory.query"),
                    },
                    data_scope: namespace(name),
                    condition: GrantCondition::Silent,
                    duration: GrantDuration::NonExpiring,
                    reason: "Test scoped recall".into(),
                },
            )
            .unwrap();
    };
    grant(&mut kernel, OWNER, "finance");
    grant(&mut kernel, OTHER, "personal");
    // Recall `finance` as `caller` while requesting `requested`'s resource.
    let recall = |kernel: &mut Kernel, caller: &str, requested: &str| {
        let run = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new(caller),
                    reason: "recall".into(),
                },
                "recall",
            )
            .unwrap();
        let prepared = kernel
            .prepare_invocation(
                &run,
                &CapabilityRef {
                    provider: AppId::new(APP),
                    capability: CapabilityName::new("memory.query"),
                },
                InvocationRequest {
                    input: obj(json!({"namespace": "finance", "thread_id": "t1", "query": "rent"})),
                    data_scope: namespace(requested),
                },
            )
            .unwrap();
        let PrepareInvocation::Prepared(token) = prepared else {
            return None;
        };
        let AuthorizeInvocation::Authorized(token) =
            kernel.authorize_invocation(token.await_approval()).unwrap()
        else {
            panic!("unexpected denial")
        };
        Some(kernel.finalize_invocation(token.execute()).unwrap())
    };
    let failure = |result: Option<InvocationResult>| match result {
        Some(InvocationResult::Failed { error }) => error,
        other => panic!("expected a failed invocation, got {other:?}"),
    };

    let Some(InvocationResult::Completed { result, .. }) = recall(&mut kernel, OWNER, "finance")
    else {
        panic!("the namespace's own identity recalls")
    };
    assert_eq!(result["memories"][0]["text"], "Rent is paid on the first");
    assert!(
        recall(&mut kernel, OTHER, "finance").is_none(),
        "the kernel refuses an identity without a grant for the namespace"
    );
    assert!(
        failure(recall(&mut kernel, OTHER, "personal")).contains("outside authorized scope"),
        "a scope that does not match the namespace input is refused before the backend"
    );
    grant(&mut kernel, OTHER, "finance");
    assert!(
        failure(recall(&mut kernel, OTHER, "finance")).contains("belongs to another principal"),
        "a namespace grant issued to the wrong identity recalls nothing"
    );
}

mod support;
use support::*;
