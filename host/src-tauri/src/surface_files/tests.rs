use super::*;
use std::collections::BTreeMap;
use std::time::Instant;

use crate::held_files::{FilePart, KEPT_FOR, MAX_PART_BYTES};
use app_host_kernel::ids::{CapabilityName, SurfaceInstanceId, SurfaceName};
use app_host_kernel::invocation::CapabilityOutcome;
use app_host_kernel::kernel::PrepareInvocation;
use app_host_kernel::manifest::{seal, AppManifest, GrantRequest};
use app_host_kernel::primitives::capability::{CapabilityDeclaration, CapabilityEffect};
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::primitives::run::RunTerminalState;
use app_host_kernel::primitives::surface::{SurfaceDeclaration, SurfaceKind};
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};

use crate::file_resources::{
    file_broker_handlers, file_broker_manifest, file_resource_grant_request,
};

const APP: &str = "com.example.reader";

/// Approves everything and counts the actions it was asked about.
#[derive(Default)]
struct Counting(Mutex<Vec<String>>);

impl TrustedChrome for Counting {
    fn confirm_grant(&self, _: GrantIssuancePrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }
    fn approve_capability(&self, prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        self.0
            .lock()
            .unwrap()
            .push(prompt.capability.capability.to_string());
        ApprovalDecision::Approved
    }
    fn confirm_event_subscriptions(&self, _: EventSubscriptionPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }
    fn show_notice(&self, _: ChromeNotice) -> Result<(), ChromeNoticeError> {
        Ok(())
    }
}

fn binding(app: &str, instance: &str) -> SurfaceBinding {
    SurfaceBinding {
        app_id: AppId::new(app),
        surface: SurfaceName::new("page"),
        instance_id: SurfaceInstanceId::new(instance),
    }
}

fn part(offset_bytes: usize, total_bytes: usize, content: &[u8]) -> FilePart {
    FilePart {
        offset_bytes,
        total_bytes,
        content_base64: STANDARD.encode(content),
    }
}

fn object(value: Value) -> JsonObject {
    value.as_object().cloned().unwrap()
}

fn reader_schema() -> JsonObject {
    object(json!({
        "type": "object", "x-kestral-file-input-v1": true,
        "properties": {"file": {"type": "string"}, "pages": {"type": "integer"}},
        "required": ["file"], "additionalProperties": false,
    }))
}

fn extract(input_schema: JsonObject) -> CapabilityDeclaration {
    CapabilityDeclaration {
        output_data_class: None,
        projection: false,
        name: CapabilityName::new("extract"),
        description: "Extract text".into(),
        input_schema,
        output_schema: None,
        effect: CapabilityEffect::LocalWrite,
    }
}

fn manifest(app: &str) -> AppManifest {
    let own = CapabilityRef {
        provider: AppId::new(APP),
        capability: CapabilityName::new("extract"),
    };
    let own_app = app == APP;
    AppManifest {
        app_id: AppId::new(app),
        version: "1.0.0".into(),
        display_name: "Reader".into(),
        description: "Reads files".into(),
        capabilities: own_app
            .then(|| extract(reader_schema()))
            .into_iter()
            .collect(),
        surfaces: vec![SurfaceDeclaration {
            name: SurfaceName::new("page"),
            kind: SurfaceKind::Dashboard,
            title: "Reader".into(),
            description: "Reader".into(),
            intents: vec![
                own.clone(),
                CapabilityRef {
                    provider: file_broker_app_id(),
                    capability: CapabilityName::new("file.read"),
                },
            ],
        }],
        agents: vec![],
        skills: vec![],
        assistant_profiles: vec![],
        automations: vec![],
        connectors: vec![],
        config_declarations: vec![],
        artifact_types: vec![],
        extension_points: vec![],
        extension_contributions: vec![],
        grant_requests: vec![GrantRequest {
            scope: GrantScope::ExactCapability {
                provider: own.provider,
                capability: own.capability,
            },
            data_scope: DataScope::None,
            condition: GrantCondition::RequiresApproval,
            reason: "extract".into(),
            duration: GrantDuration::NonExpiring,
        }],
        event_subscriptions: vec![],
    }
}

struct World {
    folder: std::path::PathBuf,
    chrome: Arc<Counting>,
    kernel: Arc<Mutex<Kernel>>,
    registry: Arc<Mutex<FileResourceRegistryService>>,
    files: Arc<SurfaceFiles>,
}

impl World {
    fn new() -> Self {
        let folder =
            std::env::temp_dir().join(format!("host-surface-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let registry = Arc::new(Mutex::new(
            FileResourceRegistryService::new(folder.join("resources.json")).unwrap(),
        ));
        let chrome = Arc::new(Counting::default());
        let mut kernel = Kernel::new(chrome.clone());
        let files = Arc::<SurfaceFiles>::default();
        let broker = kernel
            .prepare_install(
                seal(file_broker_manifest()),
                file_broker_handlers(registry.clone()),
            )
            .unwrap();
        kernel.commit_install(broker.await_approval()).unwrap();
        let store = files.clone();
        let handlers = BTreeMap::from([(
            CapabilityName::new("extract"),
            Box::new(move |input: &JsonObject, context: &InvocationContext| {
                Ok(CapabilityOutcome {
                    result: Value::Object(store.bind(&AppId::new(APP), input, context)?),
                    artifacts: vec![],
                })
            }) as app_host_kernel::invocation::CapabilityHandler,
        )]);
        let app = kernel
            .prepare_install(seal(manifest(APP)), handlers)
            .unwrap();
        kernel.commit_install(app.await_approval()).unwrap();
        let other = kernel
            .prepare_install(seal(manifest("com.example.other")), BTreeMap::new())
            .unwrap();
        kernel.commit_install(other.await_approval()).unwrap();
        Self {
            folder,
            chrome,
            kernel: Arc::new(Mutex::new(kernel)),
            registry,
            files,
        }
    }

    fn register(&self, name: &str, content: &[u8]) -> ResourceId {
        let path = self.folder.join(name);
        std::fs::write(&path, content).unwrap();
        let mut registry = self.registry.lock().unwrap();
        registry
            .register_resource(&path)
            .unwrap()
            .resource
            .resource_id
    }

    fn grant(&self, resource: &ResourceId) {
        let holder = AppId::new(APP);
        self.kernel
            .lock()
            .unwrap()
            .issue_grant(
                &holder,
                &file_resource_grant_request(
                    holder.clone(),
                    resource.clone(),
                    FileResourceGrantOperation::Read,
                ),
            )
            .unwrap();
    }

    fn open(&self, app: &str) -> SurfaceBinding {
        self.kernel
            .lock()
            .unwrap()
            .open_surface(&AppId::new(app), &SurfaceName::new("page"))
            .unwrap()
    }

    fn act(&self, page: &SurfaceBinding, intent: ActionIntent) -> SurfaceActionOutcome {
        let (run_id, prepared): (_, PrepareInvocation) = self
            .kernel
            .lock()
            .unwrap()
            .prepare_surface_action(page, intent)
            .unwrap();
        let outcome = crate::invocation_executor::execute(
            &self.kernel,
            &run_id,
            Ok(prepared),
            RunTerminalState::Cancelled,
            |token| token.execute(),
        );
        SurfaceActionOutcome {
            run_id,
            result: outcome.map_err(|failure| failure.detail).unwrap().result,
        }
    }

    fn read(&self, page: &SurfaceBinding, resource: &ResourceId, max: u64) -> SurfaceActionOutcome {
        let intent = read_intent(&SurfaceFileRequest {
            resource_id: resource.clone(),
            relative_path: None,
            max_bytes: max,
            goal: "read".into(),
        });
        let outcome = self.act(page, intent);
        keep_read(&self.files, &self.kernel, page, outcome).unwrap()
    }

    fn extract(&self, page: &SurfaceBinding, sha256: &str) -> InvocationResult {
        self.act(
            page,
            ActionIntent {
                capability: CapabilityRef {
                    provider: AppId::new(APP),
                    capability: CapabilityName::new("extract"),
                },
                input: object(json!({"file": sha256, "pages": 3})),
                data_scope: DataScope::None,
                goal: "extract".into(),
            },
        )
        .result
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn completed(result: InvocationResult) -> Value {
    match result {
        InvocationResult::Completed { result, .. } => result,
        other => panic!("{other:?}"),
    }
}

/// A file far larger than one bridge message takes one read with one approval
/// and one action of the app itself.
#[test]
fn a_whole_registered_file_takes_one_read_and_one_action() {
    let world = World::new();
    let content = vec![7u8; 3 * 1024 * 1024 + 5];
    let resource = world.register("scan.pdf", &content);
    world.grant(&resource);
    let page = world.open(APP);

    let read = completed(world.read(&page, &resource, 8 << 20).result);
    assert_eq!(read["total_bytes"], content.len());
    assert!(
        read.get("content_base64").is_none(),
        "the page gets no content"
    );
    let sha256 = read["sha256"].as_str().unwrap();
    assert_eq!(*world.chrome.0.lock().unwrap(), ["file.read"]);

    let bound = completed(world.extract(&page, sha256));
    assert_eq!(bound["pages"], 3);
    assert_eq!(bound["_kestral"]["file"]["sha256"], sha256);
    assert_eq!(bound["_kestral"]["file"]["size_bytes"], content.len());
    let sent = bound["_kestral"]["file"]["content_base64"]
        .as_str()
        .unwrap();
    assert_eq!(STANDARD.decode(sent).unwrap(), content);

    let kernel = world.kernel.lock().unwrap();
    let runs: std::collections::BTreeSet<_> = kernel
        .records()
        .iter()
        .filter_map(|record| match &record.event {
            app_host_kernel::services::ledger::LedgerEvent::CapabilityInvoked {
                run_id, ..
            } => Some(run_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(runs.len(), 2, "one Run for the read, one for the action");
}

#[test]
fn a_file_over_the_limit_is_reported_but_not_held() {
    let world = World::new();
    let resource = world.register("big.txt", b"0123456789");
    world.grant(&resource);
    let page = world.open(APP);
    let read = completed(world.read(&page, &resource, 4).result);
    assert_eq!(read["truncated"], true);
    assert_eq!(read["total_bytes"], 10);
    let refused = world.extract(&page, read["sha256"].as_str().unwrap());
    assert!(matches!(refused, InvocationResult::Failed { .. }));
}

#[test]
fn a_read_without_a_permission_holds_nothing() {
    let world = World::new();
    let resource = world.register("private.txt", b"secret");
    let page = world.open(APP);
    let outcome = world.read(&page, &resource, 1024);
    assert!(matches!(outcome.result, InvocationResult::Refused { .. }));
    assert!(world.files.slots_at(Instant::now()).is_empty());
}

#[test]
fn a_read_that_ends_after_its_page_closed_holds_nothing() {
    let world = World::new();
    let resource = world.register("late.txt", b"late");
    world.grant(&resource);
    let page = world.open(APP);
    let outcome = world.act(
        &page,
        read_intent(&SurfaceFileRequest {
            resource_id: resource,
            relative_path: None,
            max_bytes: 1024,
            goal: "read".into(),
        }),
    );
    world.kernel.lock().unwrap().close_surface(&page);
    assert!(keep_read(&world.files, &world.kernel, &page, outcome).is_err());
    assert!(world.files.slots_at(Instant::now()).is_empty());
}

#[test]
fn an_app_is_told_only_about_files_it_may_use() {
    let world = World::new();
    let shared = world.register("shared.txt", b"a");
    world.register("private.txt", b"b");
    let app = AppId::new(APP);
    let seen = |app: &AppId| {
        resources_for(
            &world.kernel.lock().unwrap(),
            &world.registry.lock().unwrap(),
            app,
        )
    };
    assert_eq!(seen(&app), []);
    world.grant(&shared);
    let [resource] = <[_; 1]>::try_from(seen(&app)).unwrap();
    assert_eq!(resource.resource_id, shared);
    assert_eq!(resource.display_name, "shared.txt");
    assert_eq!(resource.operations, [FileResourceGrantOperation::Read]);
    let shown = serde_json::to_string(&resource).unwrap();
    assert!(!shown.contains(&*world.folder.to_string_lossy()));
    assert_eq!(seen(&AppId::new("com.example.other")), []);

    world
        .kernel
        .lock()
        .unwrap()
        .revoke_grants_for_resource(&shared)
        .unwrap();
    assert_eq!(seen(&app), []);
}

/// Another app that names the same content does not reach it.
#[test]
fn a_held_file_belongs_to_the_app_that_handed_it_over() {
    let world = World::new();
    let status = world
        .files
        .append(&binding("com.example.other", "x"), &part(0, 3, b"abc"))
        .unwrap();
    let page = world.open(APP);
    let refused = world.extract(&page, status.sha256.as_deref().unwrap());
    let InvocationResult::Failed { error, .. } = refused else {
        panic!("{refused:?}")
    };
    assert!(error.contains("Choose it again"), "{error}");

    // Nor may that app send its own file to this backend, permission or not.
    let page = world.open("com.example.other");
    let sha256 = world.files.hold(&page, b"abc".to_vec()).unwrap();
    let InvocationResult::Failed { error, .. } = world.extract(&page, &sha256) else {
        panic!("the file reached another app")
    };
    assert!(error.contains("own page"), "{error}");
}

#[test]
fn a_page_file_is_complete_only_after_its_last_part() {
    let files = SurfaceFiles::default();
    let page = binding(APP, "a");
    let first = files.append(&page, &part(0, 6, b"abc")).unwrap();
    assert_eq!((first.received_bytes, first.sha256), (3, None));
    let last = files.append(&page, &part(3, 6, b"def")).unwrap();
    let sha256 = last.sha256.unwrap();
    assert_eq!(**files.content(&page.app_id, &sha256).unwrap(), *b"abcdef");

    // A closed page takes its file with it, and so does an app turned off.
    files.release(&page);
    assert!(files.content(&page.app_id, &sha256).is_none());
    let sha256 = files.hold(&page, b"abcdef".to_vec()).unwrap();
    files.release_app(&AppId::new("com.example.other"));
    assert!(files.content(&page.app_id, &sha256).is_some());
    files.release_app(&page.app_id);
    assert!(files.content(&page.app_id, &sha256).is_none());
}

#[test]
fn parts_that_do_not_continue_the_file_discard_it() {
    for wrong in [
        part(2, 6, b"c"),
        part(3, 7, b"def"),
        part(3, 6, b"defg"),
        part(3, 6, b""),
    ] {
        let files = SurfaceFiles::default();
        let page = binding(APP, "a");
        files.append(&page, &part(0, 6, b"abc")).unwrap();
        assert!(files.append(&page, &wrong).is_err());
        assert!(files.append(&page, &part(3, 6, b"def")).is_err());
    }
}

#[test]
fn held_files_are_bounded_in_size_number_and_time() {
    let files = SurfaceFiles::default();
    let page = binding(APP, "0");
    assert!(files.append(&page, &part(0, 0, b"")).is_err());
    assert!(files
        .append(&page, &part(0, MAX_WHOLE_FILE_BYTES + 1, b"a"))
        .is_err());
    assert!(files
        .append(&page, &part(0, 1 << 20, &vec![0; MAX_PART_BYTES + 1]))
        .is_err());
    for index in 0..MAX_HELD_FILES {
        files
            .hold(&binding(APP, &index.to_string()), vec![1])
            .unwrap();
    }
    // Replacing one's own file is always possible; pushing out another is not.
    files.hold(&page, vec![2]).unwrap();
    let extra = binding(APP, "extra");
    assert!(files.hold(&extra, vec![3]).is_err());
    assert_eq!(files.slots_at(Instant::now()).len(), MAX_HELD_FILES);
    assert!(files.slots_at(Instant::now() + KEPT_FOR).is_empty());
    files.hold(&extra, vec![3]).unwrap();
}

#[test]
fn a_file_input_must_be_declared_completely() {
    assert_eq!(declaration_error(&extract(reader_schema())), None);
    assert_eq!(
        declaration_error(&extract(object(json!({"type": "object"})))),
        None
    );
    for (field, value) in [
        ("required", json!([])),
        ("properties", json!({"file": {"type": "integer"}})),
        ("x-kestral-file-input-v1", json!("yes")),
    ] {
        let mut schema = reader_schema();
        schema.insert(field.into(), value);
        assert!(declaration_error(&extract(schema)).is_some(), "{field}");
    }
}
