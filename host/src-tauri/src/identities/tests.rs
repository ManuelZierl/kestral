use super::*;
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
    host.identities.lock().unwrap().writer =
        Arc::new(FailingAtomicFileWriter::new(FailingFileOperation::Write));
    let error = tauri::async_runtime::block_on(create(host.clone(), spec.clone())).unwrap_err();
    assert!(error.contains("injected write failure"), "{error}");
    assert!(!host
        .kernel
        .lock()
        .unwrap()
        .installed_apps()
        .any(|a| valid_id(a.manifest.app_id.as_str())));
    assert!(list(&host).unwrap().is_empty());
    host.identities.lock().unwrap().writer = standard_writer();
    let saved = tauri::async_runtime::block_on(create(host.clone(), spec)).unwrap();
    let store = Store::open(host.identities.lock().unwrap().path.clone()).unwrap();
    assert_eq!(store.get(&saved.id), Some(saved.clone()));
    assert_eq!(
        serde_json::to_value(&saved).unwrap()["display_name"],
        "Finance"
    );
    let id = identity_app_id(&saved.id);
    assert!(!host.kernel.lock().unwrap().grants_for(&id).is_empty());
    tauri::async_runtime::block_on(delete(host.clone(), saved.id)).unwrap();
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
    let saved = block(Box::pin(create(host.clone(), spec("Finance")))).unwrap();
    let second = block(Box::pin(create(host.clone(), spec("Travel")))).unwrap();
    for name in ["   ", "finance ", &"x".repeat(41)] {
        assert!(block(Box::pin(create(host.clone(), spec(name)))).is_err());
    }
    assert!(block(Box::pin(update(
        host.clone(),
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
    block(Box::pin(update(host.clone(), saved.id.clone(), renamed))).unwrap();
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
        get(&host, &saved.id).unwrap().spec.instructions,
        "Be thorough"
    );

    let moved = IdentitySpec {
        profile_id: other.into(),
        ..spec("Money")
    };
    block(Box::pin(update(host.clone(), saved.id.clone(), moved))).unwrap();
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
    tauri::async_runtime::block_on(restore_for_engine(&host, &engine)).unwrap();
    assert_eq!(grant_ids().len(), before.len());

    tauri::async_runtime::block_on(crate::routines::create(
        host.clone(),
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
    tauri::async_runtime::block_on(delete(host.clone(), saved.id.clone())).unwrap();
    let routine = crate::routines::list(&host).unwrap().remove(0);
    assert!(routine.paused);
    assert_eq!(
        routine.pause_reason.as_deref(),
        Some("The identity Money was deleted")
    );
    assert!(crate::routines::pause(&host, &routine.id, false).is_err());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}
