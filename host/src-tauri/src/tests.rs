use super::*;
use crate::chat_runtime::tool_feedback;
use crate::chat_store::{ChatMessageRole, ChatMessageStatus};
use crate::file_resources::{file_broker_handlers, file_broker_manifest};
use crate::kernel_access::install_kernel_app_phased;
use crate::startup::install_bundled_apps_phased;
use app_host_kernel::ids::{ArtifactId, ArtifactTypeName, CapabilityName, ResourceId, RunId};
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, InvocationRequest};
use app_host_kernel::kernel::PrepareInvocation;
use app_host_kernel::manifest::{seal, AppManifest};
use app_host_kernel::primitives::capability::{
    CapabilityDeclaration, CapabilityEffect, CapabilityRef,
};
use app_host_kernel::primitives::grant::{
    DataScope, DenialReason, GrantCondition, GrantDuration, GrantOrigin, GrantScope,
};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};
use app_host_kernel::services::ledger::{LedgerEvent, LedgerRecord};
use app_host_kernel::services::router::AppDataChangeKind;
use chrono::Utc;
use std::path::PathBuf;
use uuid::Uuid;
mod grounded_chat;

mod app_secrets;
mod chat_images;
mod provider_change;

pub(super) struct StartupTestChrome;

impl TrustedChrome for StartupTestChrome {
    fn confirm_grant(&self, _prompt: GrantIssuancePrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn approve_capability(&self, _prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn confirm_event_subscriptions(&self, _prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }

    fn show_notice(&self, _notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        Ok(())
    }
}

pub(super) fn startup_test_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("host-startup-{label}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn startup_failure_message_includes_the_cause_and_recovery() {
    let message = startup_failure_message("read host config failed: permission denied");

    assert!(message.starts_with("Kestral could not start:"));
    assert!(message.contains("read host config failed: permission denied"));
    assert!(message.contains("Delete the named file (or the profile data directory)"));
}

#[test]
fn startup_waiters_share_results_even_across_an_immediate_retry() {
    tauri::async_runtime::block_on(async {
        let startup = Startup::default();
        let (release, gate) = tokio::sync::oneshot::channel();
        let first = startup
            .join(async move {
                gate.await.unwrap();
                Err("installation failed".into())
            })
            .unwrap();
        let waiter = startup
            .join(async { panic!("duplicate initialization") })
            .unwrap();
        assert!(waiter.borrow().is_none());
        release.send(()).unwrap();
        assert_eq!(
            Startup::result(first).await.unwrap_err(),
            "installation failed"
        );
        let (release, gate) = tokio::sync::oneshot::channel();
        let retry = startup
            .join(async move {
                gate.await.unwrap();
                Ok(())
            })
            .unwrap();
        let second = startup.join(async { panic!("duplicate retry") }).unwrap();
        assert!(second.borrow().is_none());
        drop(retry);
        release.send(()).unwrap();
        Startup::result(second).await.unwrap();
        assert_eq!(
            Startup::result(waiter).await.unwrap_err(),
            "installation failed"
        );
        let ready = startup.join(async { panic!("already ready") }).unwrap();
        Startup::result(ready).await.unwrap();
    });
}

/// Chat extension points that the released alpha's Chat 0.7.0 did not declare.
const ADDED_SINCE_ALPHA: [&str; 2] = ["message-presentation", "thread-principal-actions"];

#[test]
fn existing_alpha_profile_upgrades_chat_when_extension_points_are_added() {
    // Reproduce an alpha.1 profile: all bundled dependencies are already
    // installed, and Chat 0.7.0 lacks the points added since.
    let path = startup_test_dir("chat-extension-point-upgrade");
    let host = build_test_host(path.clone()).unwrap();
    let bundled = GrantOrigin::SystemBundled;
    tauri::async_runtime::block_on(async {
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(llm_provider::llm_provider_manifest()),
            llm_provider::llm_provider_handlers(host.config.clone()),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(artifacts_app::artifacts_manifest()),
            artifacts_app::artifacts_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(permissions_app::permissions_manifest()),
            permissions_app::permissions_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(file_broker_manifest()),
            file_broker_handlers(host.file_resources.clone()),
            bundled,
        )
        .await
        .unwrap();
    });

    let mut released = {
        let kernel = host.kernel.lock().unwrap();
        chat_app::chat_manifest_for_kernel(&kernel).manifest
    };
    released.version = "0.7.0".into();
    released
        .extension_points
        .retain(|point| !ADDED_SINCE_ALPHA.contains(&point.name.as_str()));
    tauri::async_runtime::block_on(install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        seal(released),
        chat_app::chat_handlers(host.chat_store.clone()),
        bundled,
    ))
    .unwrap();

    let (grants_before, installed_at) = {
        let kernel = host.kernel.lock().unwrap();
        let chat = AppId::new("chat");
        assert_eq!(
            kernel.installed_app(&chat).unwrap().manifest.version,
            "0.7.0"
        );
        (
            kernel
                .grants_for(&chat)
                .iter()
                .map(|grant| grant.grant_id.clone())
                .collect::<Vec<_>>(),
            kernel.installed_app(&chat).unwrap().installed_at,
        )
    };

    // The exact normal startup orchestration must succeed with the old Chat
    // manifest, without reinstalling the app or silently expanding grants.
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();

    {
        let kernel = host.kernel.lock().unwrap();
        let chat = AppId::new("chat");
        let installed = kernel.installed_app(&chat).unwrap();
        assert_eq!(installed.manifest.version, "0.7.2");
        assert_eq!(installed.installed_at, installed_at);
        for name in ADDED_SINCE_ALPHA {
            assert!(installed
                .manifest
                .extension_points
                .iter()
                .any(|point| point.name.as_str() == name && point.contract_version == 1));
        }
        assert_eq!(
            kernel
                .grants_for(&chat)
                .iter()
                .map(|grant| grant.grant_id.clone())
                .collect::<Vec<_>>(),
            grants_before
        );
    }
    drop(host);

    // The upgraded declaration must also survive a real profile reopen.
    let reopened = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        reopened.clone(),
        reopened.config.clone(),
        reopened.file_resources.clone(),
    ))
    .unwrap();
    let kernel = reopened.kernel.lock().unwrap();
    assert_eq!(
        kernel
            .installed_app(&AppId::new("chat"))
            .unwrap()
            .manifest
            .version,
        "0.7.2"
    );
    drop(kernel);
    drop(reopened);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn alpha_profile_gains_ranged_reads_without_losing_or_widening_file_grants() {
    // A v0.1.0-alpha.1 profile on disk: the File Broker declaration that release
    // pinned by hash, with per-operation grants and one provider-wide grant.
    let path = startup_test_dir("alpha-file-broker-ranged-read");
    let host = build_test_host(path.clone()).unwrap();
    let note = path.join("note.txt");
    std::fs::write(&note, "note").unwrap();
    let mut released = file_broker_manifest();
    released.version = "0.1.0".into();
    released.capabilities.truncate(4);
    let released = seal(released);
    let released_hash = "e1b9eb4163898ef0ff66a7c00b77e9e3f3de0bd6f29bf54a13b4b5e82c1f19f8";
    assert_eq!(released.content_hash, released_hash);
    let mut handlers = file_broker_handlers(host.file_resources.clone());
    handlers.retain(|name, _| {
        released
            .manifest
            .capabilities
            .iter()
            .any(|capability| capability.name == *name)
    });
    tauri::async_runtime::block_on(async {
        // First, so that the normal startup below keeps this declaration.
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            released,
            handlers,
            GrantOrigin::SystemBundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(permissions_app::permissions_manifest()),
            permissions_app::permissions_handlers(),
            GrantOrigin::SystemBundled,
        )
        .await
        .unwrap();
    });
    let resource = host
        .file_resources
        .lock()
        .unwrap()
        .register_resource(&note)
        .unwrap()
        .resource
        .resource_id;
    let holder = permissions_app::permissions_manifest().app_id;
    let broker = file_resources::file_broker_app_id();
    let data = DataScope::resources(vec![resource.clone()]).unwrap();
    let (kept, wide) = {
        let mut kernel = host.kernel.lock().unwrap();
        for operation in [
            FileResourceGrantOperation::Read,
            FileResourceGrantOperation::Delete,
        ] {
            let request = file_resource_grant_request(holder.clone(), resource.clone(), operation);
            kernel.issue_grant(&holder, &request).unwrap();
        }
        let kept: Vec<_> = kernel.grants_for(&holder).into_iter().cloned().collect();
        assert_eq!(kept.len(), 2);
        let mut request = file_resource_grant_request(
            holder.clone(),
            resource.clone(),
            FileResourceGrantOperation::Read,
        );
        request.scope = GrantScope::AllProviderCapabilities {
            provider: broker.clone(),
        };
        let wide = match kernel.issue_grant(&holder, &request).unwrap() {
            app_host_kernel::services::broker::IssueResult::Issued(grant) => grant,
            other => panic!("{other:?}"),
        };
        (kept, wide)
    };
    drop(host);

    let mut installed_at = None;
    for restart in 0..2 {
        let host = build_test_host(path.clone()).unwrap();
        let before = {
            let kernel = host.kernel.lock().unwrap();
            let installed = kernel.installed_app(&broker).unwrap();
            if restart == 0 {
                assert_eq!(installed.content_hash, released_hash);
                installed_at = Some(installed.installed_at);
            }
            kernel.grants_for(&holder).len()
        };
        tauri::async_runtime::block_on(install_bundled_apps_phased(
            host.clone(),
            host.config.clone(),
            host.file_resources.clone(),
        ))
        .unwrap();

        let kernel = host.kernel.lock().unwrap();
        let installed = kernel.installed_app(&broker).unwrap();
        assert_eq!(installed.manifest, file_broker_manifest());
        assert_eq!(Some(installed.installed_at), installed_at);
        let grants = kernel.grants_for(&holder);
        for grant in &kept {
            assert!(grants.contains(&grant), "lost {grant:?}");
        }
        // The wide grant became one exact grant per capability it covered.
        assert_eq!(grants.len(), kept.len() + 4);
        assert_eq!(before, if restart == 0 { 3 } else { grants.len() });
        assert!(grants.iter().all(|grant| {
            grant.data_scope == data
                && grant.condition == GrantCondition::RequiresApproval
                && matches!(&grant.scope, GrantScope::ExactCapability { capability, .. }
                    if capability.as_str() != "file.read-range")
        }));
        assert!(!grants.iter().any(|grant| grant.grant_id == wide.grant_id));
        drop(kernel);

        for (capability, granted) in [("file.read", true), ("file.read-range", false)] {
            let mut kernel = host.kernel.lock().unwrap();
            let run = kernel
                .start_run(
                    Initiator::App {
                        app_id: holder.clone(),
                        reason: "test".into(),
                    },
                    "read",
                )
                .unwrap();
            let input = serde_json::json!({"resource_id": resource, "offset_bytes": 0});
            let mut input = input.as_object().unwrap().clone();
            if granted {
                input.remove("offset_bytes");
            }
            let prepared = kernel
                .prepare_invocation(
                    &run,
                    &CapabilityRef {
                        provider: broker.clone(),
                        capability: CapabilityName::new(capability),
                    },
                    InvocationRequest {
                        input,
                        data_scope: data.clone(),
                    },
                )
                .unwrap();
            assert_eq!(
                matches!(prepared, PrepareInvocation::Prepared(_)),
                granted,
                "{capability}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn restored_chat_is_asked_later_for_a_lost_grant_when_it_upgrades() {
    // On the first startup after an update, a replaced LLM Provider and a
    // compatibly changed Chat must not wait for an answer. A grant that went
    // missing is kept as a question for after startup.
    let path = startup_test_dir("alpha-provider-replaced-chat-upgraded");
    let host = build_test_host(path.clone()).unwrap();
    let bundled = GrantOrigin::SystemBundled;
    let mut released_llm = llm_provider::llm_provider_manifest();
    released_llm.version = "0.4.0".into();
    for connector in &mut released_llm.connectors {
        connector.secret_prefixes.clear();
    }
    tauri::async_runtime::block_on(async {
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(released_llm),
            llm_provider::llm_provider_handlers(host.config.clone()),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(artifacts_app::artifacts_manifest()),
            artifacts_app::artifacts_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(permissions_app::permissions_manifest()),
            permissions_app::permissions_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(file_broker_manifest()),
            file_broker_handlers(host.file_resources.clone()),
            bundled,
        )
        .await
        .unwrap();
    });
    let mut released_chat = {
        let kernel = host.kernel.lock().unwrap();
        chat_app::chat_manifest_for_kernel(&kernel).manifest
    };
    released_chat.version = "0.7.0".into();
    released_chat
        .extension_points
        .retain(|point| !ADDED_SINCE_ALPHA.contains(&point.name.as_str()));
    tauri::async_runtime::block_on(install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        seal(released_chat),
        chat_app::chat_handlers(host.chat_store.clone()),
        bundled,
    ))
    .unwrap();

    let chat = AppId::new("chat");
    let list_active = GrantScope::ExactCapability {
        provider: permissions_app::permissions_app_id(),
        capability: CapabilityName::new(permissions_app::LIST_ACTIVE),
    };
    let other_grants_before: Vec<_> = {
        let mut kernel = host.kernel.lock().unwrap();
        let lost = kernel
            .grants_for(&chat)
            .iter()
            .find(|grant| grant.scope == list_active)
            .unwrap()
            .grant_id
            .clone();
        // Lost without the owner's doing, so nothing remembers a refusal.
        kernel.revoke_grant(&lost).unwrap();
        kernel
            .grants_for(&chat)
            .iter()
            .map(|grant| grant.grant_id.clone())
            .collect()
    };
    drop(host);

    // First startup of the new build: every app is restored dormant.
    let reopened = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        reopened.clone(),
        reopened.config.clone(),
        reopened.file_resources.clone(),
    ))
    .unwrap();
    {
        let kernel = reopened.kernel.lock().unwrap();
        assert_eq!(
            kernel
                .installed_app(&llm_provider::llm_provider_app_id())
                .unwrap()
                .manifest
                .version,
            "0.6.0"
        );
        assert_eq!(
            kernel.installed_app(&chat).unwrap().manifest.version,
            "0.7.2"
        );
        let grants: Vec<_> = kernel
            .grants_for(&chat)
            .iter()
            .map(|grant| grant.grant_id.clone())
            .collect();
        assert_eq!(grants, other_grants_before);
    }
    let wanted = reopened.permission_memory.take_deferred().unwrap();
    assert_eq!(wanted.len(), 1);
    assert_eq!(wanted[0].1.scope, list_active);
    tauri::async_runtime::block_on(crate::grants::issue_grant_group(
        reopened.kernel.clone(),
        chat.clone(),
        vec![wanted[0].1.clone()],
    ))
    .unwrap();
    assert!(reopened
        .kernel
        .lock()
        .unwrap()
        .grants_for(&chat)
        .iter()
        .any(|grant| grant.scope == list_active));
    drop(reopened);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn fresh_profile_docs_shortcut_remains_inert_during_bootstrap() {
    let path = startup_test_dir("inert-docs-shortcut");
    let host = build_test_host(path.clone()).unwrap();
    let server_id = config::KESTRAL_GITMCP_SERVER_ID;

    assert!(host.config.lock().unwrap().mcp_server(server_id).is_some());
    tauri::async_runtime::block_on(bootstrap_startup_apps(HostState::direct(&host))).unwrap();

    assert!(!host.mcp_connections.is_active(server_id).unwrap());
    assert!(host
        .kernel
        .lock()
        .unwrap()
        .installed_app(&mcp::app_id_for_server(server_id))
        .is_err());

    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

fn seed_stale_mcp_app(path: &std::path::Path) -> Vec<u8> {
    HostPaths::resolve_startup_from(
        path.to_path_buf(),
        std::iter::empty::<std::ffi::OsString>(),
        |_| None,
    )
    .unwrap();
    let state_path = path.join("kernel-state-v1.json");
    let store = kernel_state::FileKernelStateStore::open(state_path.clone()).unwrap();
    let mut kernel = Kernel::with_state_store(Arc::new(StartupTestChrome), store).unwrap();
    let prepared = kernel
        .prepare_install(
            seal(AppManifest {
                app_id: AppId::new("mcp-stale"),
                version: "0.1.0".into(),
                display_name: "Stale MCP".into(),
                description: "Startup reconciliation fixture".into(),
                capabilities: vec![],
                surfaces: vec![],
                agents: vec![],
                skills: vec![],
                assistant_profiles: vec![],
                automations: vec![],
                connectors: vec![],
                config_declarations: vec![],
                artifact_types: vec![],
                extension_points: vec![],
                extension_contributions: vec![],
                grant_requests: vec![],
                event_subscriptions: vec![],
            }),
            std::collections::BTreeMap::new(),
        )
        .unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    drop(kernel);
    std::fs::read(state_path).unwrap()
}

/// Startup approvals that, like the production chrome, persist every notice
/// in the host's trusted-notice store.
struct NoticeRecordingChrome(Arc<Mutex<TrustedNoticeStore>>);

impl TrustedChrome for NoticeRecordingChrome {
    fn confirm_grant(&self, prompt: GrantIssuancePrompt) -> ApprovalDecision {
        StartupTestChrome.confirm_grant(prompt)
    }

    fn approve_capability(&self, prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        StartupTestChrome.approve_capability(prompt)
    }

    fn confirm_event_subscriptions(&self, prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        StartupTestChrome.confirm_event_subscriptions(prompt)
    }

    fn show_notice(&self, notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        self.0
            .lock()
            .unwrap()
            .record(notice)
            .map(|_| ())
            .map_err(|error| ChromeNoticeError::Persistence {
                message: error.to_string(),
            })
    }
}

pub(super) fn build_test_host(path: PathBuf) -> Result<Arc<Host>, String> {
    let notices_path = path.join("trusted-notices.json");
    let paths =
        HostPaths::resolve_startup_from(path, std::iter::empty::<std::ffi::OsString>(), |_| None)?;
    let notices = Arc::new(Mutex::new(TrustedNoticeStore::new(notices_path).unwrap()));
    build_host(
        paths,
        Arc::new(NoticeRecordingChrome(notices.clone())),
        Arc::new(PendingApprovals::default()),
        notices,
    )
}

pub(super) const INJECTED_FAILURE: &str = "injected persistence failure";

/// The kernel transition a [`FailingStore`] refuses to commit.
#[derive(Clone, Copy)]
pub(super) enum FailAt {
    Authorization,
    Finalization,
    RunEnd,
}

/// Kernel persistence that refuses one kind of transition and remembers the
/// terminal state of every Run end it was asked to commit.
pub(super) struct FailingStore {
    fail_at: FailAt,
    run_ends: Mutex<Vec<RunTerminalState>>,
}

impl FailingStore {
    pub(super) fn new(fail_at: FailAt) -> Arc<Self> {
        Arc::new(Self {
            fail_at,
            run_ends: Mutex::new(Vec::new()),
        })
    }

    pub(super) fn run_ends(&self) -> Vec<RunTerminalState> {
        self.run_ends.lock().unwrap().clone()
    }
}

impl app_host_kernel::durable::KernelStateStore for FailingStore {
    fn load(&self) -> Result<Option<app_host_kernel::durable::DurableKernelState>, String> {
        Ok(None)
    }

    fn commit(
        &self,
        _state: &app_host_kernel::durable::DurableKernelState,
    ) -> app_host_kernel::durable::CommitOutcome {
        app_host_kernel::durable::CommitOutcome::Committed
    }

    fn commit_transition(
        &self,
        _prefix: &[LedgerRecord],
        state: app_host_kernel::durable::DurableKernelState,
    ) -> app_host_kernel::durable::CommitOutcome {
        let mut refused = false;
        for record in &state.ledger_records {
            if let LedgerEvent::RunEnded { terminal_state, .. } = &record.event {
                self.run_ends.lock().unwrap().push(*terminal_state);
            }
            refused |= matches!(
                (self.fail_at, &record.event),
                (FailAt::Authorization, LedgerEvent::ApprovalGranted { .. })
                    | (
                        FailAt::Finalization,
                        LedgerEvent::CapabilityCompleted { .. }
                    )
                    | (FailAt::RunEnd, LedgerEvent::RunEnded { .. })
            );
        }
        if refused {
            app_host_kernel::durable::CommitOutcome::NotCommitted(INJECTED_FAILURE.into())
        } else {
            app_host_kernel::durable::CommitOutcome::Committed
        }
    }
}

pub(super) fn failing_kernel(store: &Arc<FailingStore>) -> Kernel {
    Kernel::with_state_store(Arc::new(StartupTestChrome), store.clone()).unwrap()
}

pub(super) fn test_manifest(
    app_id: &AppId,
    capabilities: Vec<CapabilityDeclaration>,
    surfaces: Vec<app_host_kernel::primitives::surface::SurfaceDeclaration>,
) -> AppManifest {
    AppManifest {
        app_id: app_id.clone(),
        version: "1.0.0".into(),
        display_name: app_id.to_string(),
        description: "Recording failure fixture".into(),
        capabilities,
        surfaces,
        agents: vec![],
        skills: vec![],
        assistant_profiles: vec![],
        automations: vec![],
        connectors: vec![],
        config_declarations: vec![],
        artifact_types: vec![],
        extension_points: vec![],
        extension_contributions: vec![],
        grant_requests: vec![],
        event_subscriptions: vec![],
    }
}

/// Installs a provider whose one external-write capability returns `result`
/// and counts how often its handler ran.
pub(super) fn install_counted_provider(
    kernel: &mut Kernel,
    capability: &str,
    result: serde_json::Value,
) -> (CapabilityRef, Arc<std::sync::atomic::AtomicUsize>) {
    let provider = AppId::new("com.example.recorded");
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let handler: CapabilityHandler = Box::new(move |_, _| {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(CapabilityOutcome {
            result: result.clone(),
            artifacts: vec![],
        })
    });
    let declaration = CapabilityDeclaration {
        output_data_class: None,
        projection: false,
        name: CapabilityName::new(capability),
        description: "Counted external write".into(),
        input_schema: serde_json::json!({"type": "object"})
            .as_object()
            .cloned()
            .unwrap(),
        effect: CapabilityEffect::ExternalWrite,
        output_schema: None,
    };
    let prepared = kernel
        .prepare_install(
            seal(test_manifest(&provider, vec![declaration], vec![])),
            std::collections::BTreeMap::from([(CapabilityName::new(capability), handler)]),
        )
        .unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    (
        CapabilityRef {
            provider,
            capability: CapabilityName::new(capability),
        },
        calls,
    )
}

/// Installs `holder` with `surfaces` and, given a condition, grants it
/// `capability`.
pub(super) fn install_holder(
    kernel: &mut Kernel,
    holder: &AppId,
    surfaces: Vec<app_host_kernel::primitives::surface::SurfaceDeclaration>,
    capability: &CapabilityRef,
    condition: Option<app_host_kernel::primitives::grant::GrantCondition>,
) {
    let prepared = kernel
        .prepare_install(
            seal(test_manifest(holder, vec![], surfaces)),
            std::collections::BTreeMap::new(),
        )
        .unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    let Some(condition) = condition else {
        return;
    };
    kernel
        .issue_grant(
            holder,
            &app_host_kernel::manifest::GrantRequest {
                scope: app_host_kernel::primitives::grant::GrantScope::ExactCapability {
                    provider: capability.provider.clone(),
                    capability: capability.capability.clone(),
                },
                data_scope: DataScope::None,
                condition,
                reason: "recording failure test".into(),
                duration: app_host_kernel::primitives::grant::GrantDuration::NonExpiring,
            },
        )
        .unwrap();
}

#[test]
fn event_inbox_requires_live_binding_and_preserves_overflow_count() {
    use app_host_kernel::ids::EventTopic;
    use app_host_kernel::services::router::MessageRouter;

    let path = startup_test_dir("event-inbox");
    let host = build_test_host(path.clone()).unwrap();
    let (closed, live) = {
        let mut kernel = host.kernel.lock().unwrap();
        let mut manifest = chat_app::chat_manifest_for_kernel(&kernel).manifest;
        manifest.event_subscriptions = vec![
            EventTopic::new("app-data-changed"),
            EventTopic::new("run-started"),
        ];
        let id = manifest.app_id.clone();
        let surface = manifest.surfaces[0].name.clone();
        let prepared = kernel
            .prepare_install(
                seal(manifest),
                chat_app::chat_handlers(host.chat_store.clone()),
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
        let closed = kernel.open_surface(&id, &surface).unwrap();
        kernel.close_surface(&closed);
        for revision in 0..MessageRouter::MAX_INBOX_EVENTS {
            kernel
                .publish_app_data_change(
                    &id,
                    "thread:1",
                    revision as u64,
                    AppDataChangeKind::Updated,
                )
                .unwrap();
        }
        kernel
            .start_run(
                Initiator::App {
                    app_id: id.clone(),
                    reason: "private reason".into(),
                },
                "private goal",
            )
            .unwrap();
        (closed, kernel.open_surface(&id, &surface).unwrap())
    };
    assert!(event_inbox_status(HostState::direct(&host), closed.clone()).is_err());
    assert!(drain_event_inbox(HostState::direct(&host), closed).is_err());
    let status = || event_inbox_status(HostState::direct(&host), live.clone()).unwrap();
    assert_eq!(status().queued_events, MessageRouter::MAX_INBOX_EVENTS);
    let events = drain_event_inbox(HostState::direct(&host), live.clone()).unwrap();
    let wire = serde_json::to_value(events).unwrap();
    assert_eq!(wire[0]["kind"], "app-data-changed");
    assert_eq!(wire[0]["revision"], 1);
    assert_eq!(
        wire[MessageRouter::MAX_INBOX_EVENTS - 1]["kind"],
        "run-event"
    );
    assert!(!wire.to_string().contains("private"));
    assert_eq!(status().queued_events, 0);
    assert_eq!(status().dropped_events, 1);
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn chat_choice_read_waits_for_a_kernel_transition() {
    let path = startup_test_dir("chat-choice-kernel-wait");
    let host = build_test_host(path.clone()).unwrap();
    let lock_host = host.clone();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let lock_owner = std::thread::spawn(move || {
        let _kernel = lock_host.kernel.lock().unwrap();
        locked_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    locked_rx.recv().unwrap();

    let reader_host = host.clone();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let result =
            tauri::async_runtime::block_on(list_chat_profiles(HostState::direct(&reader_host)));
        result_tx.send(result).unwrap();
    });

    assert!(result_rx
        .recv_timeout(std::time::Duration::from_millis(50))
        .is_err());
    release_tx.send(()).unwrap();
    assert!(result_rx.recv().unwrap().is_ok());

    reader.join().unwrap();
    lock_owner.join().unwrap();
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

fn record(event: LedgerEvent, sequence: u64) -> LedgerRecord {
    LedgerRecord {
        sequence,
        recorded_at: Utc::now(),
        event,
    }
}

fn tool_capability() -> CapabilityRef {
    CapabilityRef {
        provider: AppId::new("notes"),
        capability: CapabilityName::new("create"),
    }
}

#[test]
fn invalid_host_config_does_not_mutate_durable_kernel_state() {
    let path = startup_test_dir("invalid-config");
    let before = seed_stale_mcp_app(&path);
    std::fs::write(path.join("host-config.json"), b"{").unwrap();

    let error = match build_test_host(path.clone()) {
        Ok(_) => panic!("invalid host config must fail startup"),
        Err(error) => error,
    };

    assert!(error.contains("parse host config failed"));
    assert_eq!(
        std::fs::read(path.join("kernel-state-v1.json")).unwrap(),
        before
    );
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn successful_startup_reconciles_stale_mcp_apps() {
    let path = startup_test_dir("stale-mcp");
    seed_stale_mcp_app(&path);

    let host = build_test_host(path.clone()).unwrap();

    assert!(host
        .kernel
        .lock()
        .unwrap()
        .installed_app(&AppId::new("mcp-stale"))
        .is_err());
    drop(host);

    let store =
        kernel_state::FileKernelStateStore::open(path.join("kernel-state-v1.json")).unwrap();
    let kernel = Kernel::with_state_store(Arc::new(StartupTestChrome), store).unwrap();
    assert!(kernel.installed_app(&AppId::new("mcp-stale")).is_err());
    drop(kernel);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn harmless_bundled_app_manifest_upgrade_preserves_authority() {
    let path = startup_test_dir("llm-provider-drift");
    let host = build_test_host(path.clone()).unwrap();
    {
        let mut kernel = host.kernel.lock().unwrap();
        let mut old_provider = llm_provider::llm_provider_manifest();
        old_provider.version = "0.0.9".into();
        let prepared = kernel
            .prepare_install(
                seal(old_provider),
                llm_provider::llm_provider_handlers(host.config.clone()),
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }

    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();

    let kernel = host.kernel.lock().unwrap();
    assert_eq!(
        kernel
            .installed_app(&llm_provider::llm_provider_app_id())
            .unwrap()
            .manifest
            .version,
        llm_provider::llm_provider_manifest().version
    );
    drop(kernel);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn image_support_arrives_without_touching_model_permissions() {
    let path = startup_test_dir("llm-provider-images");
    let host = build_test_host(path.clone()).unwrap();
    let mut kernel = host.kernel.lock().unwrap();
    let mut released = llm_provider::llm_provider_manifest();
    released.version = "0.5.0".into();
    let added = released.capabilities.pop().unwrap();
    assert_eq!(added.name.as_str(), llm_provider::GENERATE_WITH_IMAGES);
    let mut handlers = llm_provider::llm_provider_handlers(host.config.clone());
    handlers.remove(&added.name);
    let prepared = kernel.prepare_install(seal(released), handlers).unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    let chat = AppId::new("model-user");
    let capability = |name: &str| CapabilityRef {
        provider: llm_provider::llm_provider_app_id(),
        capability: CapabilityName::new(name),
    };
    let mut user = test_manifest(&chat, vec![], vec![]);
    user.grant_requests = vec![app_host_kernel::manifest::GrantRequest {
        scope: GrantScope::ExactCapability {
            provider: llm_provider::llm_provider_app_id(),
            capability: CapabilityName::new(llm_provider::GENERATE),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::Silent,
        reason: "Use a model".into(),
        duration: GrantDuration::NonExpiring,
    }];
    let prepared = kernel.prepare_install(seal(user), BTreeMap::new()).unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    let before = kernel.grants_for(&chat)[0].grant_id.clone();
    drop(kernel);

    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();

    let kernel = host.kernel.lock().unwrap();
    let after = kernel.grants_for(&chat);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].grant_id, before);
    assert!(!after[0]
        .scope
        .covers(&capability(llm_provider::GENERATE_WITH_IMAGES)));
    drop(kernel);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn tool_feedback_surfaces_completed_tool_use_as_compact_status() {
    let run_id = RunId::new("run-parent");
    let tool_run = RunId::new("run-tool");
    let records = vec![
        record(
            LedgerEvent::RunStarted {
                run_id: run_id.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "chat".into(),
                },
                goal: "chat".into(),
            },
            0,
        ),
        record(
            LedgerEvent::RunStarted {
                run_id: tool_run.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::Run {
                    app_id: AppId::new("chat"),
                    parent_run_id: run_id.clone(),
                },
                goal: "tool: notes__create".into(),
            },
            1,
        ),
        record(
            LedgerEvent::CapabilityCompleted {
                run_id: tool_run.clone(),
                capability: tool_capability(),
                grant_id: GrantId::new("grant-1"),
                result_sha256: "digest".into(),
                data_scope: DataScope::None,
            },
            2,
        ),
        record(
            LedgerEvent::ArtifactProduced {
                run_id: tool_run.clone(),
                artifact_id: ArtifactId::new("artifact-1"),
                artifact_type: ArtifactTypeName::new("note"),
            },
            3,
        ),
    ];

    let feedback = tool_feedback(&records, run_id.as_str());

    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].role, ChatMessageRole::ToolStatus);
    assert_eq!(feedback[0].status, Some(ChatMessageStatus::Completed));
    assert_eq!(
        feedback[0].text,
        "Used notes / create and produced 1 artifact."
    );
}

#[test]
fn tool_feedback_excludes_agent_runtime_but_keeps_descendants() {
    let run_id = RunId::new("run-parent");
    let agent_run = RunId::new("run-agent");
    let note_run = RunId::new("run-note");
    let records = vec![
        record(
            LedgerEvent::RunStarted {
                run_id: run_id.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "chat".into(),
                },
                goal: "chat".into(),
            },
            0,
        ),
        record(
            LedgerEvent::RunStarted {
                run_id: agent_run.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::Run {
                    app_id: AppId::new("chat"),
                    parent_run_id: run_id.clone(),
                },
                goal: "agent.run".into(),
            },
            1,
        ),
        record(
            LedgerEvent::RunStarted {
                run_id: note_run.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::Run {
                    app_id: AppId::new("com.example.agent-worker"),
                    parent_run_id: agent_run.clone(),
                },
                goal: "tool: notes__create".into(),
            },
            2,
        ),
        record(
            LedgerEvent::CapabilityCompleted {
                run_id: agent_run,
                capability: CapabilityRef {
                    provider: AppId::new("com.example.agent-worker"),
                    capability: CapabilityName::new("agent.run"),
                },
                grant_id: GrantId::new("grant-agent"),
                result_sha256: "digest".into(),
                data_scope: DataScope::None,
            },
            3,
        ),
        record(
            LedgerEvent::CapabilityCompleted {
                run_id: note_run.clone(),
                capability: tool_capability(),
                grant_id: GrantId::new("grant-note"),
                result_sha256: "digest".into(),
                data_scope: DataScope::None,
            },
            4,
        ),
        record(
            LedgerEvent::ArtifactProduced {
                run_id: note_run.clone(),
                artifact_id: ArtifactId::new("artifact-note"),
                artifact_type: ArtifactTypeName::new("note"),
            },
            5,
        ),
    ];

    let feedback = tool_feedback(&records, run_id.as_str());

    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].run_id.as_deref(), Some(note_run.as_str()));
    assert_eq!(
        feedback[0].text,
        "Used notes / create and produced 1 artifact."
    );
}

#[test]
fn build_assistant_messages_prepends_tool_status_hint() {
    let reply = crate::chat_app::ChatReply {
        text: "delegated answer".into(),
        reasoning: None,
        run_id: Some(RunId::new("run-parent")),
        artifacts: vec![],
        truncated: false,
    };
    let hint = crate::chat_store::ChatMessage {
        message_id: String::new(),
        role: ChatMessageRole::ToolStatus,
        text: "restore permission".into(),
        reasoning: None,
        run_id: None,
        artifact_ids: vec![],
        images: vec![],
        status: Some(ChatMessageStatus::Completed),
        client_request_id: None,
        created_at: String::new(),
        completed_at: None,
    };

    let messages = crate::chat_runtime::build_assistant_messages(&[], reply, Some(hint));

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, ChatMessageRole::ToolStatus);
    assert_eq!(messages[0].text, "restore permission");
    assert_eq!(messages[1].role, ChatMessageRole::Assistant);
}

#[test]
fn tool_feedback_surfaces_refused_tool_calls() {
    let run_id = RunId::new("run-parent");
    let tool_run = RunId::new("run-tool");
    let records = vec![
        record(
            LedgerEvent::RunStarted {
                run_id: run_id.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "chat".into(),
                },
                goal: "chat".into(),
            },
            0,
        ),
        record(
            LedgerEvent::RunStarted {
                run_id: tool_run.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::Run {
                    app_id: AppId::new("chat"),
                    parent_run_id: run_id.clone(),
                },
                goal: "tool: notes__create".into(),
            },
            1,
        ),
        record(
            LedgerEvent::InvocationRefused {
                run_id: tool_run,
                capability: tool_capability(),
                reason: DenialReason::NoGrant,
                data_scope: DataScope::None,
            },
            2,
        ),
    ];

    let feedback = tool_feedback(&records, run_id.as_str());

    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].status, Some(ChatMessageStatus::Failed));
    assert!(feedback[0].text.contains("Open Settings -> Permissions"));
}

#[test]
fn tool_feedback_points_file_scope_refusals_to_file_resources() {
    let run_id = RunId::new("run-parent");
    let tool_run = RunId::new("run-tool");
    let records = vec![
        record(
            LedgerEvent::RunStarted {
                run_id: run_id.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "chat".into(),
                },
                goal: "chat".into(),
            },
            0,
        ),
        record(
            LedgerEvent::RunStarted {
                run_id: tool_run.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::Run {
                    app_id: AppId::new("chat"),
                    parent_run_id: run_id.clone(),
                },
                goal: "tool: file.read".into(),
            },
            1,
        ),
        record(
            LedgerEvent::InvocationRefused {
                run_id: tool_run,
                capability: CapabilityRef {
                    provider: crate::file_resources::file_broker_app_id(),
                    capability: CapabilityName::new("file.read"),
                },
                reason: DenialReason::Revoked,
                data_scope: DataScope::resources(vec![ResourceId::new("resource-missing")])
                    .unwrap(),
            },
            2,
        ),
    ];

    let feedback = tool_feedback(&records, run_id.as_str());

    assert_eq!(feedback.len(), 1);
    assert!(feedback[0].text.contains("Settings -> File resources"));
    assert!(!feedback[0].text.contains("not permitted right now"));
}

#[test]
fn tool_feedback_distinguishes_declined_approval_from_missing_permission() {
    let run_id = RunId::new("run-parent");
    let tool_run = RunId::new("run-tool");
    let records = vec![
        record(
            LedgerEvent::RunStarted {
                run_id: run_id.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "chat".into(),
                },
                goal: "chat".into(),
            },
            0,
        ),
        record(
            LedgerEvent::RunStarted {
                run_id: tool_run.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::Run {
                    app_id: AppId::new("chat"),
                    parent_run_id: run_id.clone(),
                },
                goal: "tool: notes.create".into(),
            },
            1,
        ),
        record(
            LedgerEvent::ApprovalDenied {
                run_id: tool_run,
                capability: tool_capability(),
                grant_id: GrantId::new("grant-1"),
                data_scope: DataScope::None,
            },
            2,
        ),
    ];

    let feedback = tool_feedback(&records, run_id.as_str());

    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].status, Some(ChatMessageStatus::Failed));
    assert!(feedback[0].text.contains("declined approval"));
    assert!(!feedback[0].text.contains("Settings -> Permissions"));
}

#[test]
fn failed_tool_call_is_scoped_to_tool_feedback() {
    let run_id = RunId::new("run-parent");
    let tool_run = RunId::new("run-tool");
    let records = vec![
        record(
            LedgerEvent::RunStarted {
                run_id: run_id.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "chat".into(),
                },
                goal: "chat".into(),
            },
            0,
        ),
        record(
            LedgerEvent::RunStarted {
                run_id: tool_run.clone(),
                initiator: app_host_kernel::primitives::run::Initiator::Run {
                    app_id: AppId::new("chat"),
                    parent_run_id: run_id.clone(),
                },
                goal: "tool: notes__create".into(),
            },
            1,
        ),
        record(
            LedgerEvent::CapabilityFailed {
                run_id: tool_run,
                capability: tool_capability(),
                grant_id: GrantId::new("grant-1"),
                error: "disk full".into(),
                data_scope: DataScope::None,
            },
            2,
        ),
        record(
            LedgerEvent::RunEnded {
                run_id: run_id.clone(),
                terminal_state: app_host_kernel::primitives::run::RunTerminalState::Completed,
            },
            3,
        ),
    ];

    let feedback = tool_feedback(&records, run_id.as_str());

    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].status, Some(ChatMessageStatus::Failed));
    assert_eq!(feedback[0].text, "notes / create failed: disk full");
    let reply = crate::chat_app::ChatReply {
        text: "I could not save the note.".into(),
        reasoning: None,
        run_id: Some(run_id),
        artifacts: vec![],
        truncated: false,
    };

    let messages = crate::chat_runtime::build_assistant_messages(&records, reply, None);

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, ChatMessageRole::ToolStatus);
    assert_eq!(messages[0].status, Some(ChatMessageStatus::Failed));
    assert_eq!(messages[1].role, ChatMessageRole::Assistant);
    assert_eq!(messages[1].status, Some(ChatMessageStatus::Completed));
}

#[test]
fn failed_chat_run_still_marks_its_assistant_reply_failed() {
    let run_id = RunId::new("run-parent");
    let records = vec![record(
        LedgerEvent::RunEnded {
            run_id: run_id.clone(),
            terminal_state: app_host_kernel::primitives::run::RunTerminalState::Failed,
        },
        0,
    )];
    let reply = crate::chat_app::ChatReply {
        text: "Sorry, something went wrong.".into(),
        reasoning: None,
        run_id: Some(run_id),
        artifacts: vec![],
        truncated: false,
    };

    let messages = crate::chat_runtime::build_assistant_messages(&records, reply, None);

    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].role, ChatMessageRole::Assistant);
    assert_eq!(messages[0].status, Some(ChatMessageStatus::Failed));
}

#[test]
fn truncated_chat_reply_appends_system_notice_without_altering_reply_text() {
    let run_id = RunId::new("run-parent");
    let records = vec![record(
        LedgerEvent::RunEnded {
            run_id: run_id.clone(),
            terminal_state: app_host_kernel::primitives::run::RunTerminalState::Completed,
        },
        0,
    )];
    let reply = crate::chat_app::ChatReply {
        text: "Partial answer that got cut off".into(),
        reasoning: Some("Thinking before cutoff".into()),
        run_id: Some(run_id.clone()),
        artifacts: vec![],
        truncated: true,
    };

    let messages = crate::chat_runtime::build_assistant_messages(&records, reply, None);

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, ChatMessageRole::Assistant);
    assert_eq!(messages[0].status, Some(ChatMessageStatus::Completed));
    assert_eq!(messages[0].text, "Partial answer that got cut off");
    assert_eq!(messages[1].role, ChatMessageRole::System);
    assert_eq!(messages[1].status, Some(ChatMessageStatus::Completed));
    assert_eq!(messages[1].run_id.as_deref(), Some(run_id.as_str()));
    assert!(messages[1].text.contains("length limit"));
}

#[test]
fn surface_action_recording_failure_says_whether_the_action_ran() {
    use app_host_kernel::ids::SurfaceName;
    use app_host_kernel::primitives::grant::GrantCondition;
    use app_host_kernel::primitives::surface::{SurfaceDeclaration, SurfaceKind};

    for (fail_at, dispatched) in [(FailAt::Authorization, false), (FailAt::Finalization, true)] {
        let path = startup_test_dir("surface-recording-failure");
        let host = build_test_host(path.clone()).unwrap();
        let store = FailingStore::new(fail_at);
        let holder = AppId::new("com.example.surface");
        let (binding, capability, calls) = {
            let mut kernel = host.kernel.lock().unwrap();
            *kernel = failing_kernel(&store);
            let (capability, calls) =
                install_counted_provider(&mut kernel, "act", serde_json::json!({}));
            let surface = SurfaceDeclaration {
                name: SurfaceName::new("panel"),
                kind: SurfaceKind::Panel,
                title: "Panel".into(),
                description: "Recording failure fixture".into(),
                intents: vec![capability.clone()],
            };
            install_holder(
                &mut kernel,
                &holder,
                vec![surface],
                &capability,
                Some(GrantCondition::RequiresApproval),
            );
            let binding = kernel
                .open_surface(&holder, &SurfaceName::new("panel"))
                .unwrap();
            (binding, capability, calls)
        };

        let Err(error) = tauri::async_runtime::block_on(submit_action_inner(
            host.clone(),
            binding,
            ActionIntent {
                capability,
                input: Default::default(),
                data_scope: DataScope::None,
                goal: "act".into(),
            },
            app_host_kernel::ProgressReporter::default(),
        )) else {
            panic!("a recording failure must fail the surface action");
        };

        assert!(error.contains(INJECTED_FAILURE), "{error}");
        assert_eq!(error.contains("may have executed"), dispatched, "{error}");
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            usize::from(dispatched)
        );
        assert!(host.kernel.try_lock().is_ok());
        drop(host);
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn a_revoked_permission_is_not_asked_for_again_after_a_restart() {
    let path = startup_test_dir("revoked-stays-revoked");
    let chat = AppId::new("chat");
    let host = build_test_host(path.clone()).unwrap();
    let install = |host: Arc<Host>| {
        tauri::async_runtime::block_on(install_bundled_apps_phased(
            host.clone(),
            host.config.clone(),
            host.file_resources.clone(),
        ))
        .unwrap();
    };
    install(host.clone());
    let held = {
        let mut kernel = host.kernel.lock().unwrap();
        let grant = kernel.grants_for(&chat)[0].grant_id.clone();
        host.permission_memory.revoke(&mut kernel, &grant).unwrap();
        kernel.grants_for(&chat).len()
    };
    drop(host);

    let reopened = build_test_host(path.clone()).unwrap();
    install(reopened.clone());
    assert!(reopened
        .permission_memory
        .take_deferred()
        .unwrap()
        .is_empty());
    assert_eq!(
        reopened.kernel.lock().unwrap().grants_for(&chat).len(),
        held
    );
    drop(reopened);
    let _ = std::fs::remove_dir_all(path);
}
