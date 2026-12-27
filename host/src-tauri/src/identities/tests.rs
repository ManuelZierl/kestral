use super::*;
use crate::Host;
use crate::{
    agent_worker,
    atomic_json::{FailingAtomicFileWriter, FailingFileOperation},
    config::{ConnectorConfigView, ConnectorKind},
    llm_provider,
    tests::{build_test_host, startup_test_dir},
};
use app_host_kernel::{ids::CapabilityName, invocation::CapabilityHandler};
use std::collections::BTreeMap;

#[test]
fn identity_creation_compensates_a_failed_write_and_reopens_a_committed_record() {
    let path = startup_test_dir("identity-write");
    let host = build_test_host(path.clone()).unwrap();
    let profile = "llm-provider/local-ollama";
    host.config
        .lock()
        .unwrap()
        .upsert_connector_config(ConnectorConfigView {
            id: profile.into(),
            kind: ConnectorKind::Ollama,
            base_url: "http://127.0.0.1:11434".into(),
            default_model: "test".into(),
            default_variant: None,
            default_text_verbosity: None,
            secret_refs: BTreeMap::new(),
        })
        .unwrap();
    let spec = IdentitySpec {
        display_name: "Finance".into(),
        agent_app_id: agent_worker::test_agent_app_id().to_string(),
        profile_id: profile.into(),
        instructions: "Be concise".into(),
        skills: vec![],
    };
    {
        let mut k = host.kernel.lock().unwrap();
        llm_provider::install_fake_llm_provider(&mut k, vec![]).unwrap();
        let stub: CapabilityHandler = Box::new(|_, _| panic!("installation cannot run the engine"));
        let token = k
            .prepare_install(
                agent_worker::test_agent_sealed_manifest(),
                BTreeMap::from([(CapabilityName::new("agent.run"), stub)]),
            )
            .unwrap();
        k.commit_install(token.await_approval()).unwrap();
    }
    host.identities.store.lock().unwrap().writer =
        Arc::new(FailingAtomicFileWriter::new(FailingFileOperation::Write));
    let error =
        tauri::async_runtime::block_on(create(host.identities.clone(), spec.clone())).unwrap_err();
    assert!(error.contains("injected write failure"), "{error}");
    assert!(!host
        .kernel
        .lock()
        .unwrap()
        .installed_apps()
        .any(|a| valid_id(a.manifest.app_id.as_str())));
    assert!(list(&host.identities.store).unwrap().is_empty());
    host.identities.store.lock().unwrap().writer = standard_writer();
    let saved = tauri::async_runtime::block_on(create(host.identities.clone(), spec)).unwrap();
    let store = Store::open(host.identities.store.lock().unwrap().path.clone()).unwrap();
    assert_eq!(store.get(&saved.id), Some(saved.clone()));
    assert_eq!(
        serde_json::to_value(&saved).unwrap()["display_name"],
        "Finance"
    );
    let id = identity_app_id(&saved.id);
    assert!(!host.kernel.lock().unwrap().grants_for(&id).is_empty());
    tauri::async_runtime::block_on(delete(
        host.identities.clone(),
        host.routines.clone(),
        saved.id,
    ))
    .unwrap();
    assert!(host.kernel.lock().unwrap().grants_for(&id).is_empty());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn editing_keeps_permissions_and_deleting_pauses_the_identitys_routines() {
    let path = startup_test_dir("identity-edit");
    let host = build_test_host(path.clone()).unwrap();
    let profile = "llm-provider/local-ollama";
    let other = "llm-provider/second-ollama";
    for id in [profile, other] {
        host.config
            .lock()
            .unwrap()
            .upsert_connector_config(ConnectorConfigView {
                id: id.into(),
                kind: ConnectorKind::Ollama,
                base_url: "http://127.0.0.1:11434".into(),
                default_model: "test".into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::new(),
            })
            .unwrap();
    }
    {
        let mut k = host.kernel.lock().unwrap();
        llm_provider::install_fake_llm_provider(&mut k, vec![]).unwrap();
        let stub: CapabilityHandler = Box::new(|_, _| panic!("nothing runs the engine"));
        let token = k
            .prepare_install(
                agent_worker::test_agent_sealed_manifest(),
                BTreeMap::from([(CapabilityName::new("agent.run"), stub)]),
            )
            .unwrap();
        k.commit_install(token.await_approval()).unwrap();
    }
    let engine = agent_worker::test_agent_app_id().to_string();
    let spec = |name: &str| IdentitySpec {
        display_name: name.into(),
        agent_app_id: engine.clone(),
        profile_id: profile.into(),
        instructions: "Be concise".into(),
        skills: vec![],
    };
    let block = tauri::async_runtime::block_on::<
        std::pin::Pin<Box<dyn std::future::Future<Output = Result<Identity, String>>>>,
    >;
    let saved = block(Box::pin(create(host.identities.clone(), spec("Finance")))).unwrap();
    let second = block(Box::pin(create(host.identities.clone(), spec("Travel")))).unwrap();
    for name in ["   ", "finance ", &"x".repeat(41)] {
        assert!(block(Box::pin(create(host.identities.clone(), spec(name)))).is_err());
    }
    assert!(block(Box::pin(update(
        host.identities.clone(),
        second.id.clone(),
        spec("FINANCE")
    )))
    .is_err());

    let principal = identity_app_id(&saved.id);
    let grant_ids = || {
        let kernel = host.kernel.lock().unwrap();
        let mut ids = kernel
            .grants_for(&principal)
            .iter()
            .map(|grant| grant.grant_id.clone())
            .collect::<Vec<_>>();
        ids.sort();
        ids
    };
    let before = grant_ids();
    let renamed = IdentitySpec {
        instructions: "Be thorough".into(),
        ..spec("Money")
    };
    block(Box::pin(update(
        host.identities.clone(),
        saved.id.clone(),
        renamed,
    )))
    .unwrap();
    assert_eq!(grant_ids(), before);
    assert_eq!(
        host.kernel
            .lock()
            .unwrap()
            .installed_app(&principal)
            .unwrap()
            .manifest
            .display_name,
        "Money"
    );
    assert_eq!(
        get(&host.identities.store, &saved.id)
            .unwrap()
            .spec
            .instructions,
        "Be thorough"
    );

    let moved = IdentitySpec {
        profile_id: other.into(),
        ..spec("Money")
    };
    block(Box::pin(update(
        host.identities.clone(),
        saved.id.clone(),
        moved,
    )))
    .unwrap();
    assert_eq!(grant_ids().len(), before.len());
    assert!(grant_ids().iter().all(|id| !before.contains(id)));

    // What turning the engine off revokes is asked for again when it returns.
    for id in grant_ids() {
        host.kernel.lock().unwrap().revoke_grant(&id).unwrap();
    }
    assert!(host
        .kernel
        .lock()
        .unwrap()
        .grants_for(&principal)
        .is_empty());
    tauri::async_runtime::block_on(restore_for_engine(&host.identities, &engine)).unwrap();
    assert_eq!(grant_ids().len(), before.len());

    tauri::async_runtime::block_on(crate::routines::create(
        host.routines.clone(),
        serde_json::from_value(serde_json::json!({
            "name": "Morning",
            "identity_id": saved.id,
            "capability": { "provider": "llm-provider", "capability": "llm.generate" },
            "input": { "profile": other, "messages": [{ "role": "user", "content": "hi" }] },
            "data_scope": { "kind": "none" },
            "trigger": { "kind": "interval", "seconds": 3600 },
            "budget": { "max_runs": 1, "window_seconds": 60, "max_concurrent": 1,
                        "max_children": 0, "max_failures": 1 },
            "approval_ttl_seconds": 60
        }))
        .unwrap(),
    ))
    .unwrap();
    tauri::async_runtime::block_on(delete(
        host.identities.clone(),
        host.routines.clone(),
        saved.id.clone(),
    ))
    .unwrap();
    let routine = crate::routines::list(&host.routines).unwrap().remove(0);
    assert!(routine.paused);
    assert_eq!(
        routine.pause_reason.as_deref(),
        Some("The identity Money was deleted")
    );
    assert!(crate::routines::pause(&host.routines, &routine.id, false).is_err());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

const LOCAL: &str = "llm-provider/local";
const CLOUD: &str = "llm-provider/cloud";

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(future)
}

/// A host with one local and one acknowledged cloud model, Chat, and an engine.
fn host_with_models(label: &str) -> (PathBuf, Arc<Host>) {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    for (id, kind, base_url) in [
        (LOCAL, ConnectorKind::Ollama, "http://127.0.0.1:11434"),
        (
            CLOUD,
            ConnectorKind::OpenAiCompatible,
            "https://models.example.com/v1",
        ),
    ] {
        block_on(crate::upsert_connector_config(
            crate::HostState::direct(&host),
            ConnectorConfigView {
                id: id.into(),
                kind,
                base_url: base_url.into(),
                default_model: "test".into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::new(),
            },
            id == CLOUD,
        ))
        .unwrap();
    }
    let mut kernel = host.kernel.lock().unwrap();
    llm_provider::install_fake_llm_provider(&mut kernel, vec![]).unwrap();
    let stub: CapabilityHandler = Box::new(|_, _| panic!("no engine run is expected"));
    for (manifest, handlers) in [
        (
            agent_worker::test_agent_sealed_manifest(),
            BTreeMap::from([(CapabilityName::new("agent.run"), stub)]),
        ),
        (
            crate::chat_app::chat_manifest_for_kernel(&kernel),
            crate::chat_app::chat_handlers(host.chat_store.clone()),
        ),
    ] {
        let token = kernel.prepare_install(manifest, handlers).unwrap();
        kernel.commit_install(token.await_approval()).unwrap();
    }
    drop(kernel);
    (path, host)
}

/// The name claims a zone on purpose: a label must never decide the badge.
fn misleading(name: &str, profile: &str) -> IdentitySpec {
    IdentitySpec {
        display_name: name.into(),
        agent_app_id: agent_worker::test_agent_app_id().to_string(),
        profile_id: profile.into(),
        instructions: "Answer in haiku.".into(),
        skills: vec![],
    }
}

fn model_grant(scope: DataScope) -> GrantRequest {
    GrantRequest {
        scope: GrantScope::ExactCapability {
            provider: llm_provider::llm_provider_app_id(),
            capability: CapabilityName::new("llm.generate"),
        },
        data_scope: scope,
        condition: GrantCondition::Silent,
        reason: "test".into(),
        duration: app_host_kernel::primitives::grant::GrantDuration::NonExpiring,
    }
}

fn resource(id: app_host_kernel::ids::ResourceId) -> DataScope {
    DataScope::Resources {
        resource_ids: vec![id],
    }
}

#[test]
fn model_access_follows_live_grants_instead_of_the_name_or_the_stored_zone() {
    let (path, host) = host_with_models("identity-model-access");
    let local = block_on(create(
        host.identities.clone(),
        misleading("General Cloud", LOCAL),
    ))
    .unwrap();
    let cloud = block_on(create(
        host.identities.clone(),
        misleading("Finance Local", CLOUD),
    ))
    .unwrap();
    let access = |id: &str| {
        block_on(list_views(&host.identities))
            .unwrap()
            .into_iter()
            .find(|view| view.identity.id == id)
            .unwrap()
            .model_access
    };
    assert_eq!(access(&local.id), ModelAccess::LocalOnly);
    assert_eq!(access(&cloud.id), ModelAccess::CloudEnabled);
    let wire = serde_json::to_value(block_on(list_views(&host.identities)).unwrap()).unwrap();
    assert_eq!(wire[0]["display_name"], "General Cloud");
    assert_eq!(wire[0]["model_access"], "local-only");

    let holder = identity_app_id(&local.id);
    let revoke = |scope: &DataScope| {
        let mut kernel = host.kernel.lock().unwrap();
        let id = kernel
            .grants_for(&holder)
            .iter()
            .find(|grant| &grant.data_scope == scope)
            .unwrap()
            .grant_id
            .clone();
        kernel.revoke_grant(&id).unwrap();
    };
    let issue = |scope: DataScope| {
        host.kernel
            .lock()
            .unwrap()
            .issue_grant(&holder, &model_grant(scope))
            .unwrap();
    };
    // Host commands refuse a second model for an identity. The badge must
    // still tell the truth if such a grant exists.
    let every_cloud_model = resource(llm_provider::llm_zone_resource_id(LlmEgressZone::Cloud));
    issue(every_cloud_model.clone());
    assert_eq!(access(&local.id), ModelAccess::CloudEnabled);
    revoke(&every_cloud_model);
    assert_eq!(access(&local.id), ModelAccess::LocalOnly);
    let pinned = resource(llm_provider::llm_profile_resource_id(LOCAL));
    revoke(&pinned);
    assert_eq!(access(&local.id), ModelAccess::None);
    issue(pinned);
    assert_eq!(access(&local.id), ModelAccess::LocalOnly);

    block_on(crate::delete_connector_config(
        crate::HostState::direct(&host),
        CLOUD.into(),
    ))
    .unwrap();
    assert_eq!(access(&cloud.id), ModelAccess::None);
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn a_thread_reports_the_principal_and_model_access_of_its_next_message() {
    let (path, host) = host_with_models("identity-thread-view");
    let state = || crate::HostState::direct(&host);
    let identity = block_on(create(
        host.identities.clone(),
        misleading("Finance", LOCAL),
    ))
    .unwrap();
    let thread = host.chat_store.lock().unwrap().create_thread().unwrap().id;
    let view = || block_on(thread_view(&host.chat, &thread)).unwrap();
    let chat = |model_access| ThreadIdentityView {
        identity_id: None,
        display_name: Some("Chat".into()),
        model_access,
    };
    let select = |profile: &str| {
        let patch = serde_json::json!({"host": {"default_llm_profile": profile}});
        block_on(crate::update_host_config(
            state(),
            patch.as_object().unwrap().clone(),
        ))
        .unwrap();
    };
    select("local");
    assert_eq!(view(), chat(ModelAccess::LocalOnly));
    // Chat holds no grant for this model yet, but the next message asks for it.
    select("cloud");
    assert_eq!(view(), chat(ModelAccess::CloudEnabled));
    // A standing cloud grant keeps Chat cloud-enabled on a local model, which
    // is also why it may not read local-only artifacts silently.
    host.kernel
        .lock()
        .unwrap()
        .issue_grant(
            &crate::chat_app::chat_app_id(),
            &model_grant(resource(llm_provider::llm_profile_resource_id(CLOUD))),
        )
        .unwrap();
    select("local");
    assert_eq!(view(), chat(ModelAccess::CloudEnabled));

    crate::bind_thread_identity(state(), thread.clone(), identity.id.clone()).unwrap();
    assert_eq!(
        view(),
        ThreadIdentityView {
            identity_id: Some(identity.id.clone()),
            display_name: Some("Finance".into()),
            model_access: ModelAccess::LocalOnly,
        }
    );
    // Model context shows what this thread sends, not Chat's own setup.
    let preview = block_on(crate::get_chat_prompt_preview(
        state(),
        None,
        Some(thread.clone()),
    ))
    .unwrap();
    assert!(preview.system_prompt.contains("Answer in haiku."));
    assert_eq!(preview.runtime.connector_kind.as_deref(), Some("ollama"));
    assert_eq!(preview.runtime.mode, "delegated-agent");

    block_on(delete(
        host.identities.clone(),
        host.routines.clone(),
        identity.id.clone(),
    ))
    .unwrap();
    assert_eq!(
        view(),
        ThreadIdentityView {
            identity_id: Some(identity.id),
            display_name: None,
            model_access: ModelAccess::None,
        }
    );
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn an_impossible_edit_keeps_the_pinned_model_grant() {
    let (path, host) = host_with_models("identity-grant-edit");
    let identity = block_on(create(
        host.identities.clone(),
        misleading("Finance", LOCAL),
    ))
    .unwrap();
    let holder = identity_app_id(&identity.id);
    let pinned = resource(llm_provider::llm_profile_resource_id(LOCAL));
    let current = || {
        host.kernel
            .lock()
            .unwrap()
            .grants_for(&holder)
            .iter()
            .find(|grant| grant.data_scope == pinned)
            .map(|grant| grant.grant_id.clone())
    };
    let grant_id = current().unwrap();
    let error = block_on(crate::replace_grant(
        crate::HostState::direct(&host),
        grant_id.clone(),
        crate::GrantEditorRequest {
            holder: holder.clone(),
            scope: model_grant(DataScope::None).scope,
            data_scope: resource(llm_provider::llm_zone_resource_id(LlmEgressZone::Cloud)),
            condition: GrantCondition::Silent,
            duration: app_host_kernel::primitives::grant::GrantDuration::NonExpiring,
            reason: String::new(),
            allow_all_provider_scope: false,
            acknowledge_less_interactive_mcp: false,
        },
    ))
    .unwrap_err();
    assert!(error.contains("pinned model profile"), "{error}");
    assert_eq!(current(), Some(grant_id));
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn an_engine_turned_on_after_a_restart_asks_again_except_for_refused_permissions() {
    let (path, host) = host_with_models("identity-engine-restart");
    let identity = block_on(create(
        host.identities.clone(),
        misleading("Finance", LOCAL),
    ))
    .unwrap();
    let holder = identity_app_id(&identity.id);
    let engine = agent_worker::test_agent_app_id();
    let model = llm_provider::llm_provider_app_id();
    {
        let mut kernel = host.kernel.lock().unwrap();
        let pinned = kernel
            .grants_for(&holder)
            .iter()
            .find(|grant| grant.scope.provider() == &model)
            .unwrap()
            .grant_id
            .clone();
        host.permission_memory.revoke(&mut kernel, &pinned).unwrap();
        // Turning an app off removes it from the kernel, with every permission to use it.
        kernel.uninstall(&engine).unwrap();
    }
    drop(host);

    let reopened = build_test_host(path.clone()).unwrap();
    let holds = |provider: &AppId| {
        reopened
            .kernel
            .lock()
            .unwrap()
            .grants_for(&holder)
            .iter()
            .any(|grant| grant.scope.provider() == provider)
    };
    block_on(rebind(reopened.identities.clone())).unwrap();
    {
        let mut kernel = reopened.kernel.lock().unwrap();
        let stub: CapabilityHandler = Box::new(|_, _| panic!("no engine run is expected"));
        let token = kernel
            .prepare_install(
                agent_worker::test_agent_sealed_manifest(),
                BTreeMap::from([(CapabilityName::new("agent.run"), stub)]),
            )
            .unwrap();
        kernel.commit_install(token.await_approval()).unwrap();
    }
    assert!(!holds(&engine));
    block_on(restore_for_engine(&reopened.identities, engine.as_str())).unwrap();
    assert!(holds(&engine));
    assert!(
        !holds(&model),
        "a revoked permission is not asked for again"
    );
    drop(reopened);
    std::fs::remove_dir_all(path).unwrap();
}
