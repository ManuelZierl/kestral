use super::*;
use crate::chat_runtime::tool_feedback;
use crate::chat_store::{ChatMessageRole, ChatMessageStatus};
use app_host_kernel::ids::{ArtifactId, ArtifactTypeName, CapabilityName, ResourceId, RunId};
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, InvocationRequest};
use app_host_kernel::manifest::{seal, AppManifest};
use app_host_kernel::primitives::capability::{
    CapabilityDeclaration, CapabilityEffect, CapabilityRef,
};
use app_host_kernel::primitives::grant::DenialReason;
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};
use app_host_kernel::services::ledger::{LedgerEvent, LedgerRecord};
use app_host_kernel::PrepareInvocation;
use chrono::Utc;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use uuid::Uuid;

mod grounded_chat;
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
fn download_path_uses_requested_name_and_avoids_existing_files() {
    let directory = startup_test_dir("download-path");
    let first = available_download_path(&directory, "chat-plan.md", |_| false);
    assert_eq!(first, directory.join("chat-plan.md"));

    std::fs::write(&first, "existing").unwrap();
    let second = available_download_path(&directory, "chat-plan.md", |_| false);
    assert_eq!(second, directory.join("chat-plan (1).md"));

    std::fs::write(&second, "existing").unwrap();
    assert_eq!(
        available_download_path(&directory, "chat-plan.md", |_| false),
        directory.join("chat-plan (2).md")
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn download_path_avoids_an_in_flight_reservation() {
    let directory = startup_test_dir("reserved-download-path");
    let reserved = directory.join("chat-plan.md");

    assert_eq!(
        available_download_path(&directory, "chat-plan.md", |candidate| candidate
            == reserved),
        directory.join("chat-plan (1).md")
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn pending_downloads_preserve_every_path_for_the_same_url() {
    let mut pending = PendingDownloads::new();
    let first = PathBuf::from("/tmp/chat-plan.md");
    let second = PathBuf::from("/tmp/chat-plan (1).md");

    reserve_download(&mut pending, "blob:export".to_string(), first.clone());
    reserve_download(&mut pending, "blob:export".to_string(), second.clone());

    assert_eq!(
        take_download(&mut pending, "blob:export", None),
        Some(first)
    );
    assert_eq!(
        take_download(&mut pending, "blob:export", None),
        Some(second)
    );
    assert!(pending.is_empty());
}

#[test]
fn pending_downloads_match_out_of_order_completion_paths() {
    let mut pending = PendingDownloads::new();
    let first = PathBuf::from("/tmp/chat-plan.md");
    let second = PathBuf::from("/tmp/chat-plan (1).md");

    reserve_download(&mut pending, "blob:export".to_string(), first.clone());
    reserve_download(&mut pending, "blob:export".to_string(), second.clone());

    assert_eq!(
        take_download(&mut pending, "blob:export", Some(&second)),
        Some(second)
    );
    assert_eq!(
        take_download(&mut pending, "blob:export", Some(&first)),
        Some(first)
    );
    assert!(pending.is_empty());
}

#[test]
fn download_file_name_never_preserves_parent_components() {
    assert_eq!(
        download_file_name(Path::new("../../chat-plan.md")),
        "chat-plan.md"
    );
    assert_eq!(download_file_name(Path::new("")), "download");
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

#[test]
fn existing_alpha_profile_upgrades_chat_when_a_presentation_point_is_added() {
    // Reproduce an alpha.1 profile: all bundled dependencies are already
    // installed, and Chat 0.7.0 lacks the new message-presentation point.
    let path = startup_test_dir("chat-extension-point-upgrade");
    let host = build_test_host(path.clone()).unwrap();
    let bundled = GrantOrigin::SystemBundled;
    tauri::async_runtime::block_on(async {
        install_kernel_app_phased(
            host.clone(),
            seal(llm_provider::llm_provider_manifest()),
            llm_provider::llm_provider_handlers(host.config.clone()),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.clone(),
            seal(artifacts_app::artifacts_manifest()),
            artifacts_app::artifacts_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.clone(),
            seal(permissions_app::permissions_manifest()),
            permissions_app::permissions_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.clone(),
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
        .retain(|point| point.name.as_str() != "message-presentation");
    tauri::async_runtime::block_on(install_kernel_app_phased(
        host.clone(),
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
        assert_eq!(installed.manifest.version, "0.7.1");
        assert_eq!(installed.installed_at, installed_at);
        assert!(installed.manifest.extension_points.iter().any(|point| {
            point.name.as_str() == "message-presentation" && point.contract_version == 1
        }));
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
        "0.7.1"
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
        install_kernel_app_phased(host.clone(), released, handlers, GrantOrigin::SystemBundled)
            .await
            .unwrap();
        install_kernel_app_phased(
            host.clone(),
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
            host.clone(),
            seal(released_llm),
            llm_provider::llm_provider_handlers(host.config.clone()),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.clone(),
            seal(artifacts_app::artifacts_manifest()),
            artifacts_app::artifacts_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.clone(),
            seal(permissions_app::permissions_manifest()),
            permissions_app::permissions_handlers(),
            bundled,
        )
        .await
        .unwrap();
        install_kernel_app_phased(
            host.clone(),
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
        .retain(|point| point.name.as_str() != "message-presentation");
    tauri::async_runtime::block_on(install_kernel_app_phased(
        host.clone(),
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
            "0.5.0"
        );
        assert_eq!(
            kernel.installed_app(&chat).unwrap().manifest.version,
            "0.7.1"
        );
        let grants: Vec<_> = kernel
            .grants_for(&chat)
            .iter()
            .map(|grant| grant.grant_id.clone())
            .collect();
        assert_eq!(grants, other_grants_before);
    }
    let wanted = reopened.deferred_grants.lock().unwrap().clone();
    assert_eq!(wanted.len(), 1);
    assert_eq!(wanted[0].1.scope, list_active);
    tauri::async_runtime::block_on(issue_grant_group(
        reopened.clone(),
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
fn cancelling_mcp_dial_or_approval_releases_the_slot_for_retry() {
    use app_host_kernel::services::chrome::{InstallApprovalDecision, InstallApprovalPrompt};
    use std::sync::mpsc;
    use std::time::Duration;

    struct BlockingChrome(mpsc::Sender<mpsc::Sender<()>>);
    impl TrustedChrome for BlockingChrome {
        fn confirm_install(&self, prompt: InstallApprovalPrompt) -> InstallApprovalDecision {
            let (release, wait) = mpsc::channel();
            self.0.send(release).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            StartupTestChrome.confirm_install(prompt)
        }
        fn confirm_grant(&self, _: GrantIssuancePrompt) -> ApprovalDecision {
            unreachable!()
        }
        fn approve_capability(&self, _: CapabilityApprovalPrompt) -> ApprovalDecision {
            unreachable!()
        }
        fn confirm_event_subscriptions(&self, _: EventSubscriptionPrompt) -> ApprovalDecision {
            unreachable!()
        }
        fn show_notice(&self, _: ChromeNotice) -> Result<(), ChromeNoticeError> {
            Ok(())
        }
    }

    let path = startup_test_dir("mcp-cancel");
    let host = build_test_host(path.clone()).unwrap();
    let (arrived, approval) = mpsc::channel();
    *host.kernel.lock().unwrap() = Kernel::new(Arc::new(BlockingChrome(arrived)));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let id = "cancel-test";
    let mut server = McpServerConfigView {
        id: id.into(),
        display_name: "Cancellation test".into(),
        transport: config::McpTransportConfig::StreamableHttp {
            url: format!("http://{}/mcp", listener.local_addr().unwrap()),
            authentication: config::McpHttpAuthentication::None,
        },
    };
    let state = || HostState::direct(&host);
    upsert_mcp_server(state(), server.clone()).unwrap();
    tauri::async_runtime::block_on(async {
        let connect = || tokio::spawn(connect_mcp_server_for_host(host.clone(), id.into(), true));
        let task = connect();
        let listener = tokio::net::TcpListener::from_std({
            listener.set_nonblocking(true).unwrap();
            listener
        })
        .unwrap();
        let (socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        assert!(upsert_mcp_server(state(), server.clone())
            .unwrap_err()
            .contains("busy"));
        assert!(delete_mcp_server(state(), id.into())
            .unwrap_err()
            .contains("busy"));
        assert!(clear_mcp_http_auth_secret(state(), id.into())
            .unwrap_err()
            .contains("busy"));
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        drop(socket);
        server.transport = config::McpTransportConfig::Stdio {
            command: "node".into(),
            args: vec![
                concat!(env!("CARGO_MANIFEST_DIR"), "/../demo-mcp-server/server.mjs").into(),
            ],
        };
        upsert_mcp_server(state(), server.clone()).unwrap();
        let task = connect();
        let release = approval.recv_timeout(Duration::from_secs(10)).unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        assert!(!host.mcp_connections.is_active(id).unwrap());
        assert!(!host
            .kernel
            .lock()
            .unwrap()
            .is_app_live(&mcp::app_id_for_server(id)));
        let retry = connect();
        approval
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .send(())
            .unwrap();
        retry.await.unwrap().unwrap();
        assert!(host
            .kernel
            .lock()
            .unwrap()
            .is_app_live(&mcp::app_id_for_server(id)));
        disconnect_mcp_server(state(), id.into()).await.unwrap();
        delete_mcp_server(state(), id.into()).unwrap();
    });
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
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

/// Answers `agent.run` with whether it could read the file named in the prompt.
const FILE_READING_AGENT_WORKER: &str = r#"import { createInterface } from "node:readline";
import { readFileSync } from "node:fs";
const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
const readable = (path) => {
  try { readFileSync(path); return "readable"; } catch { return "denied"; }
};
send({ type: "ready", protocol_version: 1 });
createInterface({ input: process.stdin }).on("line", (line) => {
  const { command, request_id, messages } = JSON.parse(line);
  if (command === "agent-run") {
    const text = readable(messages[0].content);
    send({ type: "completed", request_id, text, reasoning: null, finish_reason: "stop", turns: 1, transcript: [] });
  } else if (command === "shutdown") {
    send({ type: "acknowledged", request_id, command });
    process.exit(0);
  }
});
"#;

fn write_agent_worker_package(path: &std::path::Path, authority_mode: &str) {
    const APP_ID: &str = "com.example.agent-worker";
    let worker = FILE_READING_AGENT_WORKER.as_bytes();
    std::fs::create_dir_all(path.join("backend")).unwrap();
    std::fs::write(path.join("backend/worker.mjs"), worker).unwrap();
    let document = serde_json::json!({
        "format_version": 1,
        "id": APP_ID,
        "version": "1.0.0",
        "display_name": "Agent worker fixture",
        "description": "Host-owned activation fixture.",
        "min_host_version": "0.0.1",
        "manifest": {
            "capabilities": [{
                "name": "agent.run",
                "description": "Run the fixture agent.",
                "input_schema": {
                    "type": "object",
                    "properties": {"messages": {"type": "array", "items": {"type": "object"}}},
                    "required": ["messages"],
                    "additionalProperties": false
                },
                "effect": "external-write"
            }],
            "artifact_types": [{
                "name": "agent-transcript",
                "description": "Fixture agent transcript.",
                "json_schema": {"type": "array", "items": {"type": "object"}}
            }]
        },
        "consumer_grant_requests": [{
            "holder": "chat",
            "request": {
                "scope": {"kind": "exact-capability", "provider": APP_ID, "capability": "agent.run"},
                "data_scope": {"kind": "none"},
                "condition": "silent",
                "reason": "Let Chat use the test agent adapter.",
                "duration": {"kind": "non-expiring"}
            }
        }],
        "backend": {
            "kind": "agent-worker",
            "authority_mode": authority_mode,
            "protocol_version": 1,
            "entry": "backend/worker.mjs"
        },
        "data": {"kind": "none"},
        "integrity": {
            "algorithm": "sha256",
            "assets": {"backend/worker.mjs": format!("sha256-{:x}", Sha256::digest(worker))}
        }
    });
    std::fs::write(
        path.join("app.json"),
        serde_json::to_vec_pretty(&document).unwrap(),
    )
    .unwrap();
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
fn app_status_waits_for_manager_without_owning_kernel() {
    let path = startup_test_dir("app-status-lock-order");
    let host = build_test_host(path.clone()).unwrap();
    let manager = host.app_manager.lock().unwrap();
    let reader_host = host.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        list_installed_apps(HostState::direct(&reader_host))
    });

    started_rx.recv().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(host.kernel.try_lock().is_ok());

    drop(manager);
    reader.join().unwrap().unwrap();
    drop(host);
    let _ = std::fs::remove_dir_all(path);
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
fn editor_grant_uses_an_audit_reason_when_the_optional_reason_is_blank() {
    let request = GrantEditorRequest {
        holder: AppId::new("chat"),
        scope: GrantScope::ExactCapability {
            provider: AppId::new("llm-provider"),
            capability: CapabilityName::new("llm.generate"),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::Silent,
        duration: GrantDuration::NonExpiring,
        reason: "  ".into(),
        allow_all_provider_scope: false,
        acknowledge_less_interactive_mcp: false,
    };

    assert_eq!(
        request.grant_request().unwrap().reason,
        "Added from the permissions page"
    );
}

#[test]
fn editor_grant_requires_acknowledgement_for_less_interactive_mcp_access() {
    let mut request = GrantEditorRequest {
        holder: AppId::new("chat"),
        scope: GrantScope::ExactCapability {
            provider: AppId::new("mcp-calendar"),
            capability: CapabilityName::new("create_event"),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::Silent,
        duration: GrantDuration::NonExpiring,
        reason: "User chose silent access".into(),
        allow_all_provider_scope: false,
        acknowledge_less_interactive_mcp: false,
    };

    assert!(request.grant_request().is_err());
    request.acknowledge_less_interactive_mcp = true;
    assert!(request.grant_request().is_ok());
}

#[test]
fn editor_rejects_an_equivalent_active_non_expiring_permission() {
    let path = startup_test_dir("duplicate-editor-grant");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();
    let request = GrantEditorRequest {
        holder: AppId::new("chat"),
        scope: GrantScope::ExactCapability {
            provider: permissions_app::permissions_app_id(),
            capability: CapabilityName::new(permissions_app::PROPOSE_GRANT),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::Silent,
        duration: GrantDuration::NonExpiring,
        reason: "Duplicate permission".into(),
        allow_all_provider_scope: false,
        acknowledge_less_interactive_mcp: false,
    };

    let error =
        tauri::async_runtime::block_on(issue_editor_grant(HostState::direct(&host), request))
            .unwrap_err();

    assert_eq!(error, "an equivalent active permission already exists");
    let matching = host
        .kernel
        .lock()
        .unwrap()
        .grants_for(&AppId::new("chat"))
        .into_iter()
        .filter(|grant| {
            grant.scope
                == (GrantScope::ExactCapability {
                    provider: permissions_app::permissions_app_id(),
                    capability: CapabilityName::new(permissions_app::PROPOSE_GRANT),
                })
        })
        .count();
    assert_eq!(matching, 1);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn editor_rejects_artifact_capabilities_without_artifact_access() {
    let path = startup_test_dir("unscoped-artifact-editor-grant");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();
    let request = GrantEditorRequest {
        holder: AppId::new("chat"),
        scope: GrantScope::ExactCapability {
            provider: artifacts_app::artifacts_app_id(),
            capability: CapabilityName::new(artifacts_app::ARTIFACTS_READ),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::RequiresApproval,
        duration: GrantDuration::NonExpiring,
        reason: "Broken artifact access".into(),
        allow_all_provider_scope: false,
        acknowledge_less_interactive_mcp: false,
    };

    let error =
        tauri::async_runtime::block_on(issue_editor_grant(HostState::direct(&host), request))
            .unwrap_err();

    assert_eq!(
        error,
        "Artifact permissions must allow selected artifacts or all current and future artifacts"
    );
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn artifact_access_command_groups_exact_query_and_read_permissions() {
    let path = startup_test_dir("grant-all-artifact-access");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();

    tauri::async_runtime::block_on(grant_artifact_access(
        HostState::direct(&host),
        AppId::new("chat"),
        artifacts_app::ArtifactAccessTarget::AllArtifacts,
    ))
    .unwrap();

    let kernel = host.kernel.lock().unwrap();
    let artifact_grants = kernel
        .grants_for(&AppId::new("chat"))
        .into_iter()
        .filter(|grant| grant.scope.provider() == &artifacts_app::artifacts_app_id())
        .collect::<Vec<_>>();
    assert_eq!(artifact_grants.len(), 2);
    assert!(artifact_grants
        .iter()
        .all(|grant| grant.data_scope == DataScope::AllResources));
    assert!(artifact_grants
        .iter()
        .all(|grant| matches!(grant.scope, GrantScope::ExactCapability { .. })));
    drop(kernel);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn submitted_permission_proposal_issues_an_exact_approval_required_grant() {
    let path = startup_test_dir("permission-proposal");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();

    let artifact_id = {
        let mut kernel = host.kernel.lock().unwrap();
        let notes_capability = CapabilityName::new("notes.create");
        let notes_handler: CapabilityHandler = Box::new(|_, _| {
            Ok(CapabilityOutcome {
                result: serde_json::json!({"created": true}),
                artifacts: vec![],
            })
        });
        let prepared = kernel
            .prepare_install(
                seal(AppManifest {
                    app_id: AppId::new("com.example.notes"),
                    version: "0.1.0".into(),
                    display_name: "Notes".into(),
                    description: "Permission proposal fixture".into(),
                    capabilities: vec![CapabilityDeclaration {
                        output_data_class: None,
                        projection: false,
                        name: notes_capability.clone(),
                        description: "Create a note".into(),
                        input_schema: serde_json::json!({
                            "type": "object",
                            "additionalProperties": false
                        })
                        .as_object()
                        .unwrap()
                        .clone(),
                        output_schema: None,
                        effect: CapabilityEffect::LocalWrite,
                    }],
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
                std::collections::BTreeMap::from([(notes_capability, notes_handler)]),
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();

        let mut available = kernel
            .available_capabilities_for(&AppId::new("chat"))
            .unwrap();
        permissions_app::contextualize_tools(&kernel, &AppId::new("chat"), &mut available).unwrap();
        let list_tool = available
            .iter()
            .find(|view| {
                view.provider_app_id == permissions_app::permissions_app_id()
                    && view.capability == CapabilityName::new(permissions_app::LIST_ACTIVE)
            })
            .unwrap();
        assert!(list_tool
            .description
            .contains("standing active capability grants"));
        assert!(list_tool
            .description
            .contains("not necessarily a tool supplied to the model"));
        let snapshot = list_tool.input_schema["properties"]["snapshot"]["const"].clone();
        assert_eq!(snapshot["holder"], "chat");
        assert!(snapshot["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|permission| { permission["capability"] == permissions_app::LIST_ACTIVE }));

        let list_run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "test active permission inspection".into(),
                },
                "List active permissions",
            )
            .unwrap();
        let prepared = match kernel
            .prepare_invocation(
                &list_run_id,
                &app_host_kernel::primitives::capability::CapabilityRef {
                    provider: permissions_app::permissions_app_id(),
                    capability: CapabilityName::new(permissions_app::LIST_ACTIVE),
                },
                InvocationRequest {
                    input: serde_json::json!({"snapshot": snapshot})
                        .as_object()
                        .unwrap()
                        .clone(),
                    data_scope: DataScope::None,
                },
            )
            .unwrap()
        {
            PrepareInvocation::Prepared(prepared) => prepared,
            PrepareInvocation::Refused(result) => panic!("permission read refused: {result:?}"),
        };
        let authorized = match kernel
            .authorize_invocation(prepared.await_approval())
            .unwrap()
        {
            app_host_kernel::kernel::AuthorizeInvocation::Authorized(authorized) => authorized,
            app_host_kernel::kernel::AuthorizeInvocation::Refused(result) => {
                panic!("permission read authorization refused: {result:?}")
            }
        };
        let result = kernel.finalize_invocation(authorized.execute()).unwrap();
        kernel
            .end_run(&list_run_id, RunTerminalState::Completed)
            .unwrap();
        assert!(matches!(
            result,
            app_host_kernel::invocation::InvocationResult::Completed { ref result, .. }
                if result["holder"] == "chat"
        ));

        let requestable_tool = available
            .iter()
            .find(|view| {
                view.provider_app_id == permissions_app::permissions_app_id()
                    && view.capability == CapabilityName::new(permissions_app::LIST_REQUESTABLE)
            })
            .unwrap();
        let requestable_snapshot =
            requestable_tool.input_schema["properties"]["snapshot"]["const"].clone();
        assert!(requestable_snapshot["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|permission| permission
                == &serde_json::json!({
                    "provider": "com.example.notes",
                    "provider_display_name": "Notes",
                    "capability": "notes.create",
                    "description": "Create a note",
                    "effect": "local-write"
                })));

        let requestable_run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "test requestable permission inspection".into(),
                },
                "List requestable permissions",
            )
            .unwrap();
        let prepared = match kernel
            .prepare_invocation(
                &requestable_run_id,
                &CapabilityRef {
                    provider: permissions_app::permissions_app_id(),
                    capability: CapabilityName::new(permissions_app::LIST_REQUESTABLE),
                },
                InvocationRequest {
                    input: serde_json::json!({"snapshot": requestable_snapshot})
                        .as_object()
                        .unwrap()
                        .clone(),
                    data_scope: DataScope::None,
                },
            )
            .unwrap()
        {
            PrepareInvocation::Prepared(prepared) => prepared,
            PrepareInvocation::Refused(result) => {
                panic!("requestable permission read refused: {result:?}")
            }
        };
        let authorized = match kernel
            .authorize_invocation(prepared.await_approval())
            .unwrap()
        {
            app_host_kernel::kernel::AuthorizeInvocation::Authorized(authorized) => authorized,
            app_host_kernel::kernel::AuthorizeInvocation::Refused(result) => {
                panic!("requestable permission read authorization refused: {result:?}")
            }
        };
        let result = kernel.finalize_invocation(authorized.execute()).unwrap();
        kernel
            .end_run(&requestable_run_id, RunTerminalState::Completed)
            .unwrap();
        assert!(matches!(
            result,
            app_host_kernel::invocation::InvocationResult::Completed { ref result, .. }
                if result["permissions"].as_array().is_some_and(|permissions| {
                    permissions.iter().any(|permission| {
                        permission["provider"] == "com.example.notes"
                            && permission["capability"] == "notes.create"
                    })
                })
        ));

        let proposal_tool = available
            .iter()
            .find(|view| {
                view.provider_app_id == permissions_app::permissions_app_id()
                    && view.capability == CapabilityName::new(permissions_app::PROPOSE_GRANT)
            })
            .unwrap();
        assert!(proposal_tool.input_schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .any(|choice| {
                choice["properties"]["provider"]["const"] == "com.example.notes"
                    && choice["properties"]["capability"]["const"] == "notes.create"
            }));
        assert!(proposal_tool
            .description
            .contains("exact requestable choice"));
        let proposal_snapshot =
            proposal_tool.input_schema["properties"]["snapshot"]["const"].clone();

        let run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "test permission proposal".into(),
                },
                "Propose permission",
            )
            .unwrap();
        let prepared = match kernel
            .prepare_invocation(
                &run_id,
                &permissions_app::propose_grant_ref(),
                InvocationRequest {
                    input: serde_json::json!({
                        "provider": "com.example.notes",
                        "capability": "notes.create",
                        "reason": "Create the note requested by the user",
                        "snapshot": proposal_snapshot
                    })
                    .as_object()
                    .unwrap()
                    .clone(),
                    data_scope: DataScope::None,
                },
            )
            .unwrap()
        {
            PrepareInvocation::Prepared(prepared) => prepared,
            PrepareInvocation::Refused(result) => panic!("proposal refused: {result:?}"),
        };
        let authorized = match kernel
            .authorize_invocation(prepared.await_approval())
            .unwrap()
        {
            app_host_kernel::kernel::AuthorizeInvocation::Authorized(authorized) => authorized,
            app_host_kernel::kernel::AuthorizeInvocation::Refused(result) => {
                panic!("proposal authorization refused: {result:?}")
            }
        };
        let result = kernel.finalize_invocation(authorized.execute()).unwrap();
        kernel
            .end_run(&run_id, RunTerminalState::Completed)
            .unwrap();
        match result {
            app_host_kernel::invocation::InvocationResult::Completed { artifacts, .. } => {
                artifacts[0].artifact_id.clone()
            }
            other => panic!("proposal failed: {other:?}"),
        }
    };

    let submission = tauri::async_runtime::block_on(submit_permission_proposal(
        HostState::direct(&host),
        artifact_id.clone(),
    ))
    .unwrap();
    let PermissionProposalSubmission::Issued {
        effective_condition,
        ..
    } = submission
    else {
        panic!("proposal was not issued")
    };
    assert_eq!(effective_condition, GrantCondition::RequiresApproval);
    let kernel = host.kernel.lock().unwrap();
    assert!(kernel.grants_for(&AppId::new("chat")).iter().any(|grant| {
        grant.condition == GrantCondition::RequiresApproval
            && grant.scope
                == (GrantScope::ExactCapability {
                    provider: AppId::new("com.example.notes"),
                    capability: CapabilityName::new("notes.create"),
                })
    }));
    let mut available_after_grant = kernel
        .available_capabilities_for(&AppId::new("chat"))
        .unwrap();
    // Simulate a later caller narrowing the turn's tool list. Permission state
    // must still come from the broker, not from this transient presentation.
    available_after_grant.retain(|view| view.provider_app_id != AppId::new("com.example.notes"));
    permissions_app::contextualize_tools(&kernel, &AppId::new("chat"), &mut available_after_grant)
        .unwrap();
    let active_after_grant = available_after_grant
        .iter()
        .find(|view| {
            view.provider_app_id == permissions_app::permissions_app_id()
                && view.capability == CapabilityName::new(permissions_app::LIST_ACTIVE)
        })
        .unwrap();
    assert!(
        active_after_grant.input_schema["properties"]["snapshot"]["const"]["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|permission| {
                permission["provider"] == "com.example.notes"
                    && permission["capability"] == "notes.create"
            })
    );
    let requestable_after_grant = available_after_grant
        .iter()
        .find(|view| {
            view.provider_app_id == permissions_app::permissions_app_id()
                && view.capability == CapabilityName::new(permissions_app::LIST_REQUESTABLE)
        })
        .unwrap();
    assert!(
        !requestable_after_grant.input_schema["properties"]["snapshot"]["const"]["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|permission| {
                permission["provider"] == "com.example.notes"
                    && permission["capability"] == "notes.create"
            })
    );
    assert!(available_after_grant.iter().any(|view| {
        view.provider_app_id == permissions_app::permissions_app_id()
            && view.capability == CapabilityName::new(permissions_app::PROPOSE_GRANT)
    }));
    drop(kernel);

    let repeated = tauri::async_runtime::block_on(submit_permission_proposal(
        HostState::direct(&host),
        artifact_id.clone(),
    ))
    .unwrap();
    assert!(matches!(
        repeated,
        PermissionProposalSubmission::AlreadyActive {
            effective_condition: GrantCondition::RequiresApproval,
            ..
        }
    ));

    host.kernel
        .lock()
        .unwrap()
        .issue_grant(
            &AppId::new("chat"),
            &GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: AppId::new("com.example.notes"),
                    capability: CapabilityName::new("notes.create"),
                },
                data_scope: DataScope::None,
                condition: GrantCondition::Silent,
                duration: GrantDuration::NonExpiring,
                reason: "User deliberately relaxed the permission policy".into(),
            },
        )
        .unwrap();
    let less_interactive = tauri::async_runtime::block_on(submit_permission_proposal(
        HostState::direct(&host),
        artifact_id,
    ))
    .unwrap();
    assert!(matches!(
        less_interactive,
        PermissionProposalSubmission::AlreadyActive {
            effective_condition: GrantCondition::Silent,
            ..
        }
    ));

    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn permission_proposal_is_hidden_when_every_installed_capability_is_granted() {
    let path = startup_test_dir("no-requestable-permissions");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();

    let mut kernel = host.kernel.lock().unwrap();
    let providers = kernel
        .installed_apps()
        .filter(|app| !app.manifest.capabilities.is_empty())
        .map(|app| app.manifest.app_id.clone())
        .collect::<Vec<_>>();
    for provider in providers {
        kernel
            .issue_grant(
                &AppId::new("chat"),
                &GrantRequest {
                    scope: GrantScope::AllProviderCapabilities { provider },
                    data_scope: DataScope::None,
                    condition: GrantCondition::Silent,
                    duration: GrantDuration::NonExpiring,
                    reason: "Test complete permission catalog".into(),
                },
            )
            .unwrap();
    }

    let mut available = kernel
        .available_capabilities_for(&AppId::new("chat"))
        .unwrap();
    permissions_app::contextualize_tools(&kernel, &AppId::new("chat"), &mut available).unwrap();
    let requestable = available
        .iter()
        .find(|view| {
            view.provider_app_id == permissions_app::permissions_app_id()
                && view.capability == CapabilityName::new(permissions_app::LIST_REQUESTABLE)
        })
        .unwrap();
    assert!(
        requestable.input_schema["properties"]["snapshot"]["const"]["permissions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!available.iter().any(|view| {
        view.provider_app_id == permissions_app::permissions_app_id()
            && view.capability == CapabilityName::new(permissions_app::PROPOSE_GRANT)
    }));

    drop(kernel);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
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
fn agent_worker_package_installs_and_grants_chat() {
    let path = startup_test_dir("agent-worker-package");
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();
    let package_dir = path.join("agent-package");
    write_agent_worker_package(&package_dir, "unsandboxed");
    let (record, prepared) = {
        let mut manager = host.app_manager.lock().unwrap();
        let inspection = manager.inspect(&package_dir).unwrap();
        assert!(inspection.installable);
        assert_eq!(inspection.signature.label(), "unsigned");
        let record = manager
            .install_record(
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-07-17T00:00:00Z",
            )
            .unwrap();
        assert_eq!(record.revisions[0].signature_verdict, "unsigned");
        assert!(record.revisions[0].signature_key_id.is_none());
        let prepared = manager
            .prepare_activation_with_invoker(&record.id, host.kernel_invoker.clone())
            .unwrap();
        (record, prepared)
    };

    tauri::async_runtime::block_on(activate_managed_app(
        host.clone(),
        record.id.clone(),
        prepared,
        false,
    ))
    .unwrap();

    let kernel = host.kernel.lock().unwrap();
    assert!(kernel
        .installed_app(&AppId::new("com.example.agent-worker"))
        .is_ok());
    assert!(kernel.grants_for(&AppId::new("chat")).iter().any(|grant| {
        grant.scope
            == GrantScope::ExactCapability {
                provider: AppId::new("com.example.agent-worker"),
                capability: CapabilityName::new("agent.run"),
            }
    }));
    drop(kernel);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

/// Install the fixture agent and let Chat run it once through the kernel.
fn run_installed_agent(authority_mode: &str) -> String {
    let path = startup_test_dir(&format!("agent-worker-{authority_mode}"));
    let host = build_test_host(path.clone()).unwrap();
    tauri::async_runtime::block_on(install_bundled_apps_phased(
        host.clone(),
        host.config.clone(),
        host.file_resources.clone(),
    ))
    .unwrap();
    let package_dir = path.join("agent-package");
    write_agent_worker_package(&package_dir, authority_mode);
    let outside = path.join("outside.txt");
    std::fs::write(&outside, "synthetic private data").unwrap();
    let (id, prepared) = {
        let mut manager = host.app_manager.lock().unwrap();
        let inspection = manager.inspect(&package_dir).unwrap();
        let record = manager
            .install_record(
                &inspection.staged_id,
                &inspection.package_digest,
                "2026-07-17T00:00:00Z",
            )
            .unwrap();
        let prepared = manager
            .prepare_activation_with_invoker(&record.id, host.kernel_invoker.clone())
            .unwrap();
        (record.id, prepared)
    };
    tauri::async_runtime::block_on(activate_managed_app(host.clone(), id, prepared, false))
        .unwrap();

    let (run_id, prepared) = {
        let mut kernel = host.kernel.lock().unwrap();
        let run_id = kernel
            .start_run(
                Initiator::App {
                    app_id: AppId::new("chat"),
                    reason: "test agent isolation".into(),
                },
                "Run the fixture agent",
            )
            .unwrap();
        let input = serde_json::json!({
            "messages": [{"role": "user", "content": outside.to_str().unwrap()}]
        });
        let prepared = kernel
            .prepare_invocation(
                &run_id,
                &app_host_kernel::primitives::capability::CapabilityRef {
                    provider: AppId::new("com.example.agent-worker"),
                    capability: CapabilityName::new("agent.run"),
                },
                InvocationRequest {
                    input: input.as_object().unwrap().clone(),
                    data_scope: DataScope::None,
                },
            )
            .map_err(|error| error.to_string());
        (run_id, prepared)
    };
    let outcome = invocation_executor::execute(
        &host.kernel,
        &run_id,
        prepared,
        RunTerminalState::Completed,
        |token| token.execute(),
    );
    let Ok(outcome) = outcome else {
        panic!("agent invocation failed");
    };
    drop(host);
    let _ = std::fs::remove_dir_all(path);
    match outcome.result {
        app_host_kernel::invocation::InvocationResult::Completed { result, .. } => {
            result["text"].as_str().unwrap().to_owned()
        }
        other => panic!("agent did not complete: {other:?}"),
    }
}

#[test]
fn a_packages_declared_authority_mode_decides_what_its_agent_worker_can_read() {
    assert_eq!(run_installed_agent("unsandboxed"), "readable");
    if mcp_adapter::stdio::native_backend_sandbox_support().supports_sandboxed_execution() {
        assert_eq!(run_installed_agent("sandboxed"), "denied");
    } else {
        assert!(std::env::var_os("KESTRAL_REQUIRE_SANDBOX_TEST").is_none());
    }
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
        revoke_and_remember(&host, &mut kernel, &grant).unwrap();
        kernel.grants_for(&chat).len()
    };
    drop(host);

    let reopened = build_test_host(path.clone()).unwrap();
    install(reopened.clone());
    assert!(reopened.deferred_grants.lock().unwrap().is_empty());
    assert_eq!(
        reopened.kernel.lock().unwrap().grants_for(&chat).len(),
        held
    );
    drop(reopened);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn an_app_is_asked_only_for_what_no_active_grant_covers() {
    let provider = AppId::new("notes");
    let holder = AppId::new("identity.9f8b6c2e-1d4a-4c3b-8a2e-5f6d7c8b9a01");
    let exact = |provider: &AppId, capability: &str| GrantScope::ExactCapability {
        provider: provider.clone(),
        capability: CapabilityName::new(capability),
    };
    let request = |scope| GrantRequest {
        scope,
        data_scope: DataScope::None,
        condition: GrantCondition::RequiresApproval,
        duration: GrantDuration::NonExpiring,
        reason: "test".into(),
    };
    let held = |status| GrantStatusView {
        grant: Grant {
            grant_id: app_host_kernel::ids::GrantId::new("g"),
            holder: holder.clone(),
            scope: exact(&provider, "read"),
            data_scope: DataScope::None,
            condition: GrantCondition::Silent,
            origin: GrantOrigin::UserAdded,
            issued_at: Utc::now(),
            expires_at: None,
        },
        status,
    };
    let requests = [
        request(exact(&provider, "read")),
        request(exact(&provider, "write")),
        // Releasing its own summaries is not needed to run.
        request(exact(&holder, "release")),
    ];

    let asked = uncovered_grant_requests(&holder, &requests, &[held(GrantStatus::Active)]);
    assert_eq!(asked, [requests[1].clone()]);
    let asked = uncovered_grant_requests(&holder, &requests, &[held(GrantStatus::Revoked)]);
    assert_eq!(asked, requests[..2]);
}
