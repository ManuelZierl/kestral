use super::*;
use crate::{
    agent_worker,
    config::{ConnectorConfigView, ConnectorKind},
    identities::IdentitySpec,
    test_app,
    tests::{build_test_host, startup_test_dir},
};
use app_host_kernel::primitives::grant::GrantCondition::{RequiresApproval, Silent};

#[test]
fn local_handoff_reads_only_with_target_permission_and_releases_a_linked_summary() {
    let path = startup_test_dir("identity-handoff");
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
    let target = Identity {
        id: "identity.finance".into(),
        zone: "local".into(),
        spec: IdentitySpec {
            display_name: "Finance".into(),
            agent_app_id: agent_worker::test_agent_app_id().to_string(),
            profile_id: profile.into(),
            instructions: String::new(),
            skills: vec![],
        },
    };
    let mut caller = target.clone();
    caller.id = "identity.general".into();
    caller.zone = "cloud".into();
    caller.spec.profile_id = "llm-provider/cloud".into();
    let local = AppId::new(&target.id);
    let cloud = AppId::new(&caller.id);
    let create = test_app::test_capability_ref("create");
    let recorded = Arc::new(std::sync::Mutex::new(vec![]));
    let run = {
        let mut kernel = host.kernel.lock().unwrap();
        crate::egress::refresh(&mut kernel, &host.config.lock().unwrap());
        llm_provider::install_fake_llm_provider_recording(
            &mut kernel,
            vec![json!({
                "message":{"role":"assistant","content":"Total: 42"},"finish_reason":"stop"
            })],
            Some(recorded.clone()),
        )
        .unwrap();
        let stub: CapabilityHandler =
            Box::new(|_, _| panic!("handoff must not delegate raw data to the agent engine"));
        for (app, handlers) in [
            test_app::test_app_install_parts(Default::default()),
            (
                seal(artifacts_app::artifacts_manifest()),
                artifacts_app::artifacts_handlers(),
            ),
            (
                agent_worker::test_agent_sealed_manifest(),
                BTreeMap::from([(CapabilityName::new("agent.run"), stub)]),
            ),
            install_parts(&host.identities, &target),
            install_parts(&host.identities, &caller),
        ] {
            let token = kernel.prepare_install(app, handlers).unwrap();
            kernel.commit_install(token.await_approval()).unwrap();
        }
        kernel
            .issue_grant(
                &local,
                &grant(
                    create.provider.clone(),
                    "create",
                    DataScope::None,
                    Silent,
                    "create fixture",
                ),
            )
            .unwrap();
        kernel
            .issue_grant(
                &cloud,
                &grant(
                    local.clone(),
                    IDENTITY_ASK,
                    DataScope::None,
                    RequiresApproval,
                    "ask for summary",
                ),
            )
            .unwrap();
        kernel
            .start_run(
                Initiator::App {
                    app_id: local.clone(),
                    reason: "fixture".into(),
                },
                "private source",
            )
            .unwrap()
    };
    invoke(
        &host.identities,
        &run,
        create.provider,
        "create",
        json!({"title":"Account","body":"Private transactions"}),
        DataScope::None,
    )
    .unwrap();
    let (parent, source) = {
        let mut k = host.kernel.lock().unwrap();
        k.end_run(&run, RunTerminalState::Completed).unwrap();
        let source = k.artifacts().next().unwrap().artifact_id.clone();
        let parent = k
            .start_run(
                Initiator::App {
                    app_id: cloud.clone(),
                    reason: "test".into(),
                },
                "ask",
            )
            .unwrap();
        (parent, source)
    };
    let question = json!({"artifact_id":source,"question":"What was the total?"});
    assert!(invoke(
        &host.identities,
        &parent,
        local.clone(),
        IDENTITY_ASK,
        question.clone(),
        DataScope::None
    )
    .is_err());
    assert!(recorded.lock().unwrap().is_empty());
    let scope = DataScope::Resources {
        resource_ids: vec![ResourceId::new(source.as_str())],
    };
    host.kernel
        .lock()
        .unwrap()
        .issue_grant(
            &local,
            &grant(
                artifacts_app::artifacts_app_id(),
                "artifacts.read",
                scope.clone(),
                Silent,
                "read private data",
            ),
        )
        .unwrap();
    let answer = invoke(
        &host.identities,
        &parent,
        local.clone(),
        IDENTITY_ASK,
        question,
        DataScope::None,
    )
    .unwrap();
    assert_eq!(answer, json!({"summary":"Total: 42"}));
    assert!(invoke(
        &host.identities,
        &parent,
        artifacts_app::artifacts_app_id(),
        "artifacts.read",
        json!({"artifact_id":source}),
        scope
    )
    .is_err());
    let k = host.kernel.lock().unwrap();
    let released = k
        .artifacts()
        .find(|a| a.data_class == ArtifactDataClass::Standard)
        .unwrap();
    assert_eq!(released.derived_from, vec![source]);
    assert_eq!(released.content, answer);
    assert_eq!(
        k.run_view(&released.provenance.run_id).unwrap().initiator,
        Initiator::DelegatedRun {
            app_id: local,
            parent_run_id: parent,
            delegated_by: cloud
        }
    );
    drop(k);
    // The kernel owns the identity handlers, so a handler that kept the kernel
    // alive would also keep the profile locked after the host is gone.
    let kernel = Arc::downgrade(&host.kernel);
    drop(host);
    assert!(kernel.upgrade().is_none());
    std::fs::remove_dir_all(path).unwrap();
}
