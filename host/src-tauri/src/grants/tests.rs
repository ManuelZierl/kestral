use super::*;
use crate::startup::install_bundled_apps_phased;
use crate::tests::{build_test_host, startup_test_dir};
use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, InvocationRequest};
use app_host_kernel::manifest::{seal, AppManifest};
use app_host_kernel::primitives::capability::{
    CapabilityDeclaration, CapabilityEffect, CapabilityRef,
};
use app_host_kernel::primitives::grant::{Grant, GrantOrigin};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::PrepareInvocation;
use chrono::Utc;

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

    let error = tauri::async_runtime::block_on(issue_editor_grant(
        &host.kernel,
        &host.identities.store,
        &host.file_resources,
        request,
    ))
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

    let error = tauri::async_runtime::block_on(issue_editor_grant(
        &host.kernel,
        &host.identities.store,
        &host.file_resources,
        request,
    ))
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
        &host.kernel,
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
        &host.kernel,
        &host.identities.store,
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
        &host.kernel,
        &host.identities.store,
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
        &host.kernel,
        &host.identities.store,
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
