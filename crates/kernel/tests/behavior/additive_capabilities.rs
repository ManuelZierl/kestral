//! An in-place upgrade may append capabilities. Nobody may gain access to one
//! without a new trusted-chrome decision, and everyone keeps what they had.

use crate::helpers::*;
use app_host_kernel::primitives::grant::Grant;

fn archive_note() -> CapabilityName {
    CapabilityName::new("archive_note")
}

fn note_ref(capability: CapabilityName) -> CapabilityRef {
    CapabilityRef {
        provider: notes_app(),
        capability,
    }
}

fn manifest_with_archive() -> AppManifest {
    let mut manifest = notes_manifest(GrantCondition::Silent);
    manifest.version = "1.1.0".into();
    let mut added = manifest.capabilities[0].clone();
    added.name = archive_note();
    manifest.capabilities.push(added);
    manifest
}

fn handlers_with_archive() -> BTreeMap<CapabilityName, CapabilityHandler> {
    BTreeMap::from([
        (create_note(), create_note_handler()),
        (archive_note(), create_note_handler()),
    ])
}

fn grant_to_chat(
    kernel: &mut Kernel,
    scope: GrantScope,
    condition: GrantCondition,
    data_scope: DataScope,
    duration: GrantDuration,
) -> Grant {
    let request = GrantRequest {
        scope,
        data_scope,
        condition,
        reason: "test".into(),
        duration,
    };
    match kernel.issue_grant(&chat_app(), &request).unwrap() {
        IssueResult::Issued(grant) => grant,
        IssueResult::Refused => panic!("grant refused"),
    }
}

fn wide() -> GrantScope {
    GrantScope::AllProviderCapabilities {
        provider: notes_app(),
    }
}

fn exact(capability: CapabilityName) -> GrantScope {
    GrantScope::ExactCapability {
        provider: notes_app(),
        capability,
    }
}

fn allowed(kernel: &Kernel, capability: CapabilityName) -> bool {
    matches!(
        kernel.check_grant(&chat_app(), &note_ref(capability)),
        GrantCheck::Allowed(_)
    )
}

#[test]
fn an_appended_capability_keeps_exact_grants_and_reaches_nobody() {
    let (mut kernel, chrome, _) = test_kernel();
    install_notes(&mut kernel, GrantCondition::Silent);
    install_chat(&mut kernel);
    let before: Vec<Grant> = [notes_app(), chat_app()]
        .iter()
        .flat_map(|holder| kernel.grants_for(holder).into_iter().cloned())
        .collect();
    let prompts = chrome.grant_prompts.lock().unwrap().len();

    kernel
        .upgrade_app(seal(manifest_with_archive()), handlers_with_archive())
        .unwrap();

    let after: Vec<Grant> = [notes_app(), chat_app()]
        .iter()
        .flat_map(|holder| kernel.grants_for(holder).into_iter().cloned())
        .collect();
    assert_eq!(after, before);
    assert_eq!(chrome.grant_prompts.lock().unwrap().len(), prompts);
    for holder in [notes_app(), chat_app()] {
        assert!(matches!(
            kernel.check_grant(&holder, &note_ref(archive_note())),
            GrantCheck::Denied(DenialReason::NoGrant)
        ));
    }

    grant_to_chat(
        &mut kernel,
        exact(archive_note()),
        GrantCondition::Silent,
        DataScope::None,
        GrantDuration::NonExpiring,
    );
    assert!(allowed(&kernel, archive_note()));
}

#[test]
fn provider_wide_grants_stay_at_the_capabilities_they_covered() {
    for dormant in [false, true] {
        let clock = FixedClock::new(start_time());
        let store = MemoryKernelStateStore::shared();
        let open = || {
            Kernel::with_clock_and_state_store(FakeChrome::new(), clock.clone(), store.clone())
                .unwrap()
        };
        let mut kernel = open();
        install_notes(&mut kernel, GrantCondition::Silent);
        install_chat(&mut kernel);
        for grant in kernel
            .grants_for(&chat_app())
            .into_iter()
            .cloned()
            .collect::<Vec<_>>()
        {
            kernel.revoke_grant(&grant.grant_id).unwrap();
        }
        let granted = grant_to_chat(
            &mut kernel,
            wide(),
            GrantCondition::Silent,
            DataScope::None,
            expires_after(3600),
        );
        let revoked = grant_to_chat(
            &mut kernel,
            wide(),
            GrantCondition::Silent,
            resource_scope(&["other"]),
            GrantDuration::NonExpiring,
        );
        kernel.revoke_grant(&revoked.grant_id).unwrap();

        if dormant {
            // The bundled-app path at startup: restored from disk, not live.
            drop(kernel);
            kernel = open();
            let prepared = kernel
                .prepare_install(seal(manifest_with_archive()), handlers_with_archive())
                .unwrap();
            kernel.commit_install(prepared.await_approval()).unwrap();
        } else {
            kernel
                .upgrade_app(seal(manifest_with_archive()), handlers_with_archive())
                .unwrap();
        }

        let assert_pinned = |kernel: &Kernel| {
            let grants = kernel.grants_for(&chat_app());
            assert_eq!(grants.len(), 1, "{grants:?}");
            let expected = Grant {
                grant_id: grants[0].grant_id.clone(),
                scope: exact(create_note()),
                ..granted.clone()
            };
            assert_ne!(expected.grant_id, granted.grant_id);
            assert_eq!(grants[0], &expected);
            assert!(!allowed(kernel, archive_note()));
        };
        assert_pinned(&kernel);
        assert!(allowed(&kernel, create_note()));
        drop(kernel);
        assert_pinned(&open());
    }
}

#[test]
fn an_upgrade_without_new_capabilities_leaves_provider_wide_grants_alone() {
    let (mut kernel, _, _) = test_kernel();
    install_notes(&mut kernel, GrantCondition::Silent);
    install_chat(&mut kernel);
    let granted = grant_to_chat(
        &mut kernel,
        wide(),
        GrantCondition::Silent,
        DataScope::None,
        GrantDuration::NonExpiring,
    );
    let mut candidate = notes_manifest(GrantCondition::Silent);
    candidate.version = "1.0.1".into();
    kernel
        .upgrade_app(seal(candidate), notes_handlers())
        .unwrap();
    assert!(kernel.grants_for(&chat_app()).contains(&&granted));
}

#[test]
fn an_appended_capability_cannot_hide_another_contract_change() {
    let (mut kernel, _, _) = test_kernel();
    install_notes(&mut kernel, GrantCondition::Silent);

    let mut inserted_first = manifest_with_archive();
    inserted_first.capabilities.swap(0, 1);
    let mut changed_effect = manifest_with_archive();
    changed_effect.capabilities[0].effect = CapabilityEffect::Destructive;
    let mut changed_description = manifest_with_archive();
    changed_description.capabilities[0].description = "Something else".into();
    let mut own_grant = manifest_with_archive();
    let mut request = own_grant.grant_requests[0].clone();
    request.scope = exact(archive_note());
    own_grant.grant_requests.push(request);
    let mut new_surface = manifest_with_archive();
    new_surface.surfaces[0].intents = vec![note_ref(archive_note())];

    for candidate in [
        inserted_first,
        changed_effect,
        changed_description,
        own_grant,
        new_surface,
    ] {
        assert!(matches!(
            kernel.upgrade_app(seal(candidate), handlers_with_archive()),
            Err(KernelError::AppUpgradeContractChanged { .. })
        ));
    }

    kernel
        .upgrade_app(seal(manifest_with_archive()), handlers_with_archive())
        .unwrap();
    assert!(matches!(
        kernel.upgrade_app(
            seal(notes_manifest(GrantCondition::Silent)),
            notes_handlers()
        ),
        Err(KernelError::AppUpgradeContractChanged { .. })
    ));
}

fn with_input_schema(schema: serde_json::Value) -> AppManifest {
    let mut manifest = notes_manifest(GrantCondition::Silent);
    manifest.capabilities[0].input_schema = schema.as_object().unwrap().clone();
    manifest
}

#[test]
fn an_optional_input_keeps_grants_but_a_required_or_narrower_one_does_not() {
    let released = with_input_schema(json!({
        "type": "object",
        "properties": {
            "text": {"type": "string"},
            "parts": {"type": "array", "items": {"oneOf": [
                {"type": "object", "properties": {"kind": {"const": "a"}},
                 "required": ["kind"], "additionalProperties": false},
                {"type": "object", "properties": {"kind": {"const": "b"}}}
            ]}}
        },
        "required": ["text"],
        "additionalProperties": false
    }));
    let (mut kernel, _, _) = test_kernel();
    kernel
        .install(seal(released.clone()), notes_handlers())
        .unwrap();
    install_chat(&mut kernel);
    let granted = grant_to_chat(
        &mut kernel,
        exact(create_note()),
        GrantCondition::Silent,
        DataScope::None,
        GrantDuration::NonExpiring,
    );
    let edited = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut schema = serde_json::Value::Object(released.capabilities[0].input_schema.clone());
        edit(&mut schema);
        with_input_schema(schema)
    };

    let required = edited(&|schema| {
        schema["properties"]["title"] = json!({"type": "string"});
        schema["required"] = json!(["text", "title"]);
    });
    let removed = edited(&|schema| {
        schema["properties"]
            .as_object_mut()
            .unwrap()
            .remove("parts");
    });
    let narrowed = edited(&|schema| schema["properties"]["text"]["maxLength"] = json!(5));
    let on_an_open_object = edited(&|schema| {
        schema["properties"]["parts"]["items"]["oneOf"][1]["properties"]["size"] =
            json!({"type": "integer"});
    });
    let opened = edited(&|schema| schema["additionalProperties"] = json!(true));
    for candidate in [required, removed, narrowed, on_an_open_object, opened] {
        assert!(matches!(
            kernel.upgrade_app(seal(candidate), notes_handlers()),
            Err(KernelError::AppUpgradeContractChanged { .. })
        ));
    }

    let mut optional = edited(&|schema| {
        schema["properties"]["title"] = json!({"type": "string"});
        schema["properties"]["parts"]["items"]["oneOf"][0]["properties"]["size"] =
            json!({"type": "integer"});
    });
    optional.version = "1.1.0".into();
    kernel
        .upgrade_app(seal(optional), notes_handlers())
        .unwrap();
    assert!(kernel.grants_for(&chat_app()).contains(&&granted));
}
