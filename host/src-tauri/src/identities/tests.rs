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
    tauri::async_runtime::block_on(delete(host.identities.clone(), saved.id)).unwrap();
    assert!(host.kernel.lock().unwrap().grants_for(&id).is_empty());
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}
