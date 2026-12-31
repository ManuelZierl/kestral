use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex as StdMutex;

use super::*;
use crate::llm_client::LlmResponse;

#[test]
fn bundled_manifest_identity_is_pinned_for_durable_installs() {
    assert_eq!(
        seal(llm_provider_manifest()).content_hash,
        "447fc80d8bb171a5e66a3cf0f3a3cd9556efc76cd8bee66e74d3da31b2e17412"
    );
}

/// Otherwise an update of Kestral would revoke every app's model permission.
#[test]
fn image_input_keeps_the_permissions_of_the_earlier_version() {
    let current = llm_provider_manifest();
    let mut earlier = current.clone();
    earlier.version = "0.5.0".into();
    let user = earlier
        .capabilities
        .iter_mut()
        .find(|capability| capability.name.as_str() == "llm.generate")
        .and_then(|capability| capability.input_schema.get_mut("properties"))
        .and_then(|properties| properties.pointer_mut("/messages/items/oneOf"))
        .and_then(Value::as_array_mut)
        .unwrap()
        .iter_mut()
        .find(|message| message["properties"]["role"]["const"] == "user")
        .unwrap();
    assert!(user["properties"]
        .as_object_mut()
        .unwrap()
        .remove("images")
        .is_some());
    assert!(earlier.has_same_upgrade_contract(&current));
}

#[test]
fn generate_schema_exactly_describes_host_messages_and_tools() {
    let schema = generate_input_schema();
    let properties = schema["properties"].as_object().unwrap();

    let mut property_names = properties.keys().map(String::as_str).collect::<Vec<_>>();
    property_names.sort_unstable();
    assert_eq!(
        property_names,
        vec![
            "max_output_tokens",
            "messages",
            "model",
            "profile",
            "reasoning",
            "response_format",
            "temperature",
            "tools",
        ]
    );
    assert_eq!(properties["messages"]["items"], message_schema());
    assert_eq!(properties["tools"]["items"], tool_definition_schema());
    assert_eq!(properties["temperature"]["minimum"], 0);
    assert_eq!(properties["temperature"]["maximum"], 2);
    assert_eq!(properties["max_output_tokens"]["minimum"], 1);
    assert_eq!(schema["required"], json!(["messages"]));
    assert_eq!(schema["additionalProperties"], false);

    let variants = message_schema()["oneOf"].as_array().unwrap().clone();
    assert_eq!(variants.len(), 4);
    assert_eq!(
        variants[0]["properties"]["role"],
        json!({"const": "system"})
    );
    assert_eq!(variants[0]["required"], json!(["role", "content"]));
    assert_eq!(variants[1]["properties"]["role"], json!({"const": "user"}));
    assert_eq!(
        variants[2]["properties"]["tool_calls"],
        json!({"type": "array", "items": tool_call_schema()})
    );
    assert_eq!(
        variants[3]["required"],
        json!(["role", "content", "tool_call_id"])
    );
    assert!(variants
        .iter()
        .all(|variant| variant["additionalProperties"] == false));

    assert_eq!(
        tool_definition_schema(),
        json!({
            "type": "object",
            "properties": {
                "type": {"const": "function"},
                "function": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "minLength": 1},
                        "description": {"type": "string"},
                        "parameters": {"type": "object"}
                    },
                    "required": ["name", "description", "parameters"],
                    "additionalProperties": false
                }
            },
            "required": ["type", "function"],
            "additionalProperties": false
        })
    );
}

#[test]
fn output_schemas_are_strict_and_exact() {
    assert_eq!(
        llm_response_schema(),
        object(json!({
            "type": "object",
            "properties": {
                "message": assistant_message_schema(),
                "reasoning": {"type": "string"},
                "finish_reason": {"type": "string"},
                "usage": {
                    "type": "object",
                    "properties": {
                        "prompt_tokens": {"type": "integer", "minimum": 0},
                        "completion_tokens": {"type": "integer", "minimum": 0},
                        "total_tokens": {"type": "integer", "minimum": 0},
                        "cache_read_tokens": {"type": "integer", "minimum": 0},
                        "cache_write_tokens": {"type": "integer", "minimum": 0},
                        "cost": {"type": "number", "minimum": 0}
                    },
                    "additionalProperties": false
                },
                "provider_metrics": {
                    "type": "object",
                    "properties": {
                        "time_to_first_token_ms": {"type": "integer", "minimum": 0},
                        "total_latency_ms": {"type": "integer", "minimum": 0}
                    },
                    "required": ["total_latency_ms"],
                    "additionalProperties": false
                }
            },
            "required": ["message", "finish_reason"],
            "additionalProperties": false
        }))
    );
    assert_eq!(
        models_input_schema(),
        object(json!({
            "type": "object",
            "properties": {"profile": {"type": "string", "minLength": 1}},
            "additionalProperties": false
        }))
    );
    assert_eq!(
        models_output_schema(),
        object(json!({
            "type": "object",
            "properties": {
                "models": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "display_name": {"type": "string"},
                            "reasoning": {"type": "boolean"},
                            "context_window": {"type": "integer", "minimum": 0},
                            "max_output_tokens": {"type": "integer", "minimum": 0}
                        },
                        "required": ["id", "display_name", "reasoning", "context_window", "max_output_tokens"],
                        "additionalProperties": false
                    }
                },
                "refreshed": {"type": "boolean"}
            },
            "required": ["models", "refreshed"],
            "additionalProperties": false
        }))
    );
}

#[test]
fn models_capability_keeps_its_sealed_output_shape() {
    let result = models_capability_result(
        vec![NormalizedModel {
            image_input: Default::default(),
            id: "gpt-5.6-sol".into(),
            display_name: "GPT-5.6 Sol".into(),
            reasoning: true,
            variants: vec![crate::config::ModelVariant::High],
            text_verbosity: vec![crate::config::TextVerbosity::High],
            context_window: 372_000,
            max_output_tokens: 128_000,
        }],
        false,
    );

    assert_eq!(
        result,
        json!({
            "models": [{
                "id": "gpt-5.6-sol",
                "display_name": "GPT-5.6 Sol",
                "reasoning": true,
                "context_window": 372_000,
                "max_output_tokens": 128_000,
            }],
            "refreshed": false,
        })
    );
}

#[test]
fn llm_capability_contracts_declare_effects_and_output_schemas() {
    let manifest = llm_provider_manifest();
    assert_eq!(manifest.version, "0.6.0");
    assert_eq!(manifest.capabilities.len(), 3);

    let contracts = manifest
        .capabilities
        .iter()
        .map(|capability| {
            (
                capability.name.as_str(),
                capability.effect,
                capability.output_schema.clone(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        contracts,
        vec![
            (
                "llm.generate",
                CapabilityEffect::ExternalWrite,
                Some(llm_response_schema())
            ),
            (
                "llm.models.list",
                CapabilityEffect::ReadOnly,
                Some(models_output_schema())
            ),
            (
                "llm.models.refresh",
                CapabilityEffect::ExternalWrite,
                Some(models_output_schema())
            ),
        ]
    );
}

#[test]
fn completion_forwards_the_cancellation_callback() {
    struct CancellationBackend<'a>(&'a AtomicBool);

    impl LlmBackend for CancellationBackend<'_> {
        fn complete(&self, _: &CompletionRequest) -> Result<LlmResponse, LlmProviderError> {
            unreachable!("interruptible completion must be used")
        }

        fn complete_stream_interruptible(
            &self,
            _: &CompletionRequest,
            _: &dyn Fn(&str, &str),
            is_cancelled: &dyn Fn() -> bool,
        ) -> Result<LlmResponse, LlmProviderError> {
            self.0.store(is_cancelled(), Ordering::Release);
            Err(LlmProviderError("cancelled".into()))
        }
    }

    let observed = AtomicBool::new(false);
    let request = CompletionRequest {
        model: "model".into(),
        messages: vec![],
        tools: None,
        response_format: None,
        reasoning: None,
        text_verbosity: None,
        temperature: None,
        max_tokens: None,
    };

    let error = complete_provider_request(
        &CancellationBackend(&observed),
        &request,
        &|_, _| {},
        &|| true,
    )
    .unwrap_err();

    assert_eq!(error.to_string(), "cancelled");
    assert!(observed.load(Ordering::Acquire));
}

#[test]
fn profile_variant_defaults_reasoning_without_overriding_a_request() {
    let input = JsonObject::new();
    assert_eq!(
        reasoning_for_request(&input, Some(crate::config::ModelVariant::Xhigh)).as_deref(),
        Some("xhigh")
    );

    let input = JsonObject::from_iter([("reasoning".into(), json!("low"))]);
    assert_eq!(
        reasoning_for_request(&input, Some(crate::config::ModelVariant::Xhigh)).as_deref(),
        Some("low")
    );
}

#[test]
fn profile_resolution_waits_for_a_brief_config_transition() {
    let config = Arc::new(Mutex::new(HostConfigService::default()));
    let guard = config.lock().unwrap();
    let worker_config = config.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        result_tx
            .send(resolve_profile(&JsonObject::new(), &worker_config))
            .unwrap();
    });

    started_rx.recv().unwrap();
    assert!(result_rx
        .recv_timeout(std::time::Duration::from_millis(50))
        .is_err());
    drop(guard);

    assert!(result_rx.recv().unwrap().unwrap().is_none());
    worker.join().unwrap();
}

#[test]
fn generation_persists_oauth_rotation_on_success_and_failure() {
    struct RotatingBackend {
        result: Result<LlmResponse, LlmProviderError>,
        update: StdMutex<Option<OAuthCredential>>,
    }

    impl LlmBackend for RotatingBackend {
        fn complete(&self, _: &CompletionRequest) -> Result<LlmResponse, LlmProviderError> {
            self.result.clone()
        }

        fn take_credential_update(&self) -> Result<Option<OAuthCredential>, LlmProviderError> {
            Ok(self.update.lock().unwrap().take())
        }
    }

    let config = Arc::new(Mutex::new(HostConfigService::default()));
    let connector_id = "llm-provider/codex";
    config
        .lock()
        .unwrap()
        .upsert_connector_config(crate::config::ConnectorConfigView {
            id: connector_id.into(),
            kind: crate::config::ConnectorKind::OpenaiCodex,
            base_url: "https://api.openai.com/v1".into(),
            default_model: "model".into(),
            default_variant: None,
            default_text_verbosity: Some(crate::config::TextVerbosity::High),
            secret_refs: BTreeMap::from([("oauth".into(), "codex-oauth".into())]),
        })
        .unwrap();
    let profile = config.lock().unwrap().llm_profile(connector_id).unwrap();
    let request = CompletionRequest {
        model: "model".into(),
        messages: vec![],
        tools: None,
        response_format: None,
        reasoning: None,
        text_verbosity: Some(crate::config::TextVerbosity::High),
        temperature: None,
        max_tokens: None,
    };
    let response = LlmResponse {
        message: ChatMessage {
            images: vec![],
            role: "assistant".into(),
            content: "ok".into(),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        },
        reasoning: None,
        usage: None,
        provider_metrics: None,
        finish_reason: "stop".into(),
    };

    for (result, access) in [
        (Ok(response.clone()), "rotated-success"),
        (
            Err(LlmProviderError("provider failed".into())),
            "rotated-failure",
        ),
    ] {
        let credential = OAuthCredential::parse_serialized(&format!(
            r#"{{"type":"oauth","access":"{access}","refresh":"refresh","expires":1}}"#
        ))
        .unwrap();
        let backend = RotatingBackend {
            result,
            update: StdMutex::new(Some(credential)),
        };
        let previous = config
            .lock()
            .unwrap()
            .read_llm_profile_oauth_credential(connector_id)
            .unwrap();
        let _ = complete_provider_request_and_persist(
            &backend,
            &request,
            &|_, _| {},
            &|| false,
            &config,
            &profile,
            previous.as_deref(),
        );
        let stored = config
            .lock()
            .unwrap()
            .read_llm_profile_oauth_credential(connector_id)
            .unwrap()
            .unwrap();
        assert!(stored.contains(access));
    }
    let previous = config
        .lock()
        .unwrap()
        .read_llm_profile_oauth_credential(connector_id)
        .unwrap()
        .unwrap();
    let updated = OAuthCredential::parse_serialized(
        r#"{"type":"oauth","access":"listed","refresh":"new","expires":2}"#,
    )
    .unwrap();
    let failure = finish_listing(
        &config,
        &profile,
        Some(&previous),
        Err(LlmProviderError("catalog offline".into())),
        Some(updated.clone()),
    )
    .unwrap_err();
    assert!(failure.0.contains("catalog offline"));
    let stale = persist_oauth_credential(&config, &profile, Some(&previous), Some(updated.clone()))
        .unwrap_err();
    assert!(stale.0.contains("credential changed"));
    assert_eq!(
        config
            .lock()
            .unwrap()
            .read_llm_profile_oauth_credential(connector_id)
            .unwrap()
            .unwrap(),
        updated.serialize().unwrap()
    );
    let first = rotation_lock(&config, &profile).unwrap().unwrap();
    let second = rotation_lock(&config, &profile).unwrap().unwrap();
    let _guard = first.lock().unwrap();
    assert!(second.try_lock().is_err());
    config
        .lock()
        .unwrap()
        .delete_connector_config(connector_id)
        .unwrap();
    assert!(persist_oauth_credential(&config, &profile, None, Some(updated)).is_err());
}

#[test]
fn resolve_profile_allows_non_default_authenticated_local_and_acknowledged_cloud_profiles() {
    let config = Arc::new(Mutex::new(HostConfigService::default()));
    {
        let mut guard = config.lock().unwrap();
        guard
            .upsert_connector_config(crate::config::ConnectorConfigView {
                id: "llm-provider/local-ollama".into(),
                kind: crate::config::ConnectorKind::Ollama,
                base_url: "http://127.0.0.1:11434".into(),
                default_model: "llama3.2".into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::new(),
            })
            .unwrap();
        guard
            .update_host_config(
                serde_json::from_value(json!({
                    "host": {
                        "default_llm_profile": "local-ollama"
                    }
                }))
                .unwrap(),
            )
            .unwrap();
        guard
            .upsert_connector_config(crate::config::ConnectorConfigView {
                id: "llm-provider/local-vllm".into(),
                kind: crate::config::ConnectorKind::OpenAiCompatible,
                base_url: "http://127.0.0.1:8000/v1".into(),
                default_model: "qwen2.5".into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::from([("api_key".into(), "vllm-key".into())]),
            })
            .unwrap();
        guard
            .upsert_connector_config(crate::config::ConnectorConfigView {
                id: "llm-provider/unacked-cloud".into(),
                kind: crate::config::ConnectorKind::Openai,
                base_url: "https://api.openai.com/v1".into(),
                default_model: "gpt-4.1".into(),
                default_variant: None,
                default_text_verbosity: None,
                secret_refs: BTreeMap::from([("api_key".into(), "unacked-key".into())]),
            })
            .unwrap();
        guard
            .upsert_connector_config_with_egress_acknowledgement(
                crate::config::ConnectorConfigView {
                    id: "llm-provider/acked-cloud".into(),
                    kind: crate::config::ConnectorKind::Anthropic,
                    base_url: "https://api.anthropic.com/v1".into(),
                    default_model: "claude-sonnet-4-5".into(),
                    default_variant: None,
                    default_text_verbosity: None,
                    secret_refs: BTreeMap::from([("api_key".into(), "acked-key".into())]),
                },
            )
            .unwrap();
    }

    let local_auth = resolve_profile(
        &object(json!({"profile": "llm-provider/local-vllm"})),
        &config,
    )
    .unwrap()
    .unwrap();
    assert_eq!(local_auth.connector_id, "llm-provider/local-vllm");

    let unacked_err = resolve_profile(
        &object(json!({"profile": "llm-provider/unacked-cloud"})),
        &config,
    )
    .unwrap_err();
    assert!(unacked_err
        .0
        .contains("requires data-egress acknowledgement"));

    let acked = resolve_profile(
        &object(json!({"profile": "llm-provider/acked-cloud"})),
        &config,
    )
    .unwrap()
    .unwrap();
    assert_eq!(acked.connector_id, "llm-provider/acked-cloud");
}

#[test]
fn llm_zone_and_profile_grants_block_cloud_egress_for_local_only_apps() {
    use app_host_kernel::manifest::GrantRequest;
    use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
    use app_host_kernel::primitives::run::Initiator;
    use app_host_kernel::services::chrome::{
        ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
        EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
    };

    struct ApproveAll;
    impl TrustedChrome for ApproveAll {
        fn confirm_grant(&self, _prompt: GrantIssuancePrompt) -> ApprovalDecision {
            ApprovalDecision::Approved
        }
        fn approve_capability(&self, _prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
            ApprovalDecision::Approved
        }
        fn confirm_event_subscriptions(
            &self,
            _prompt: EventSubscriptionPrompt,
        ) -> ApprovalDecision {
            ApprovalDecision::Approved
        }
        fn show_notice(&self, _notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
            Ok(())
        }
    }

    let mut config_service = HostConfigService::default();
    config_service
        .upsert_connector_config(crate::config::ConnectorConfigView {
            id: "llm-provider/local-ollama".into(),
            kind: crate::config::ConnectorKind::Ollama,
            base_url: "http://127.0.0.1:11434".into(),
            default_model: "llama3.2".into(),
            default_variant: None,
            default_text_verbosity: None,
            secret_refs: BTreeMap::new(),
        })
        .unwrap();
    config_service
        .upsert_connector_config_with_egress_acknowledgement(crate::config::ConnectorConfigView {
            id: "llm-provider/cloud-openai".into(),
            kind: crate::config::ConnectorKind::Openai,
            base_url: "https://api.openai.com/v1".into(),
            default_model: "gpt-4.1".into(),
            default_variant: None,
            default_text_verbosity: None,
            secret_refs: BTreeMap::from([("api_key".into(), "cloud-key".into())]),
        })
        .unwrap();

    let local_profile = config_service
        .llm_profile("llm-provider/local-ollama")
        .unwrap();
    let cloud_profile = config_service
        .llm_profile("llm-provider/cloud-openai")
        .unwrap();
    assert_eq!(local_profile.egress_zone, LlmEgressZone::Local);
    assert_eq!(cloud_profile.egress_zone, LlmEgressZone::Cloud);

    let mut kernel = Kernel::new(Arc::new(ApproveAll));
    let config = Arc::new(Mutex::new(config_service));
    install_llm_provider(&mut kernel, config.clone()).unwrap();

    let local_app = AppId::new("finance-local");
    let local_manifest = AppManifest {
        app_id: local_app.clone(),
        version: "0.1.0".into(),
        display_name: "Finance Local".into(),
        description: "Local-only consumer".into(),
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
        grant_requests: vec![GrantRequest {
            scope: GrantScope::ExactCapability {
                provider: llm_provider_app_id(),
                capability: CapabilityName::new("llm.generate"),
            },
            data_scope: DataScope::Resources {
                resource_ids: vec![llm_zone_resource_id(LlmEgressZone::Local)],
            },
            condition: GrantCondition::Silent,
            reason: "Local model access only".into(),
            duration: GrantDuration::NonExpiring,
        }],
        event_subscriptions: vec![],
    };
    let install = kernel
        .prepare_install(seal(local_manifest.clone()), BTreeMap::new())
        .unwrap();
    kernel.commit_install(install.await_approval()).unwrap();
    let legacy_app = AppId::new("legacy-unscoped-llm");
    let mut legacy_manifest = local_manifest.clone();
    legacy_manifest.app_id = legacy_app.clone();
    legacy_manifest.grant_requests[0].data_scope = DataScope::None;
    let install = kernel
        .prepare_install(seal(legacy_manifest), BTreeMap::new())
        .unwrap();
    kernel.commit_install(install.await_approval()).unwrap();

    let llm_cap = CapabilityRef {
        provider: llm_provider_app_id(),
        capability: CapabilityName::new("llm.generate"),
    };

    // Local profile resolves to llm-zone:local and is permitted by the grant.
    let local_scope = invocation_data_scope_for_target(
        &kernel,
        &local_app,
        &llm_cap,
        Some("llm-provider/local-ollama"),
        Some(LlmEgressZone::Local),
    );
    assert_eq!(
        local_scope,
        DataScope::Resources {
            resource_ids: vec![llm_zone_resource_id(LlmEgressZone::Local)]
        }
    );
    // A legacy unscoped grant must not become authority over every provider
    // profile after scoped LLM grants are introduced.
    let legacy_scope = invocation_data_scope_for_target(
        &kernel,
        &legacy_app,
        &llm_cap,
        Some("llm-provider/local-ollama"),
        Some(LlmEgressZone::Local),
    );
    assert_eq!(
        legacy_scope,
        DataScope::Resources {
            resource_ids: vec![llm_profile_resource_id("llm-provider/local-ollama")]
        }
    );
    assert!(enforce_authorized_profile_scope(&DataScope::None, &local_profile).is_err());

    // Cloud profile resolves to llm-profile:llm-provider/cloud-openai and is refused by the kernel.
    let cloud_scope = invocation_data_scope_for_target(
        &kernel,
        &local_app,
        &llm_cap,
        Some("llm-provider/cloud-openai"),
        Some(LlmEgressZone::Cloud),
    );
    assert_eq!(
        cloud_scope,
        DataScope::Resources {
            resource_ids: vec![llm_profile_resource_id("llm-provider/cloud-openai")]
        }
    );
    let run_id = kernel
        .start_run(
            Initiator::App {
                app_id: local_app.clone(),
                reason: "test cloud refusal".into(),
            },
            "attempt cloud call",
        )
        .unwrap();
    let prepared = kernel
        .prepare_invocation(
            &run_id,
            &llm_cap,
            app_host_kernel::invocation::InvocationRequest {
                input: object(json!({
                    "profile": "llm-provider/cloud-openai",
                    "messages": [{"role": "user", "content": "hi"}]
                })),
                data_scope: cloud_scope,
            },
        )
        .unwrap();
    assert!(matches!(
        prepared,
        app_host_kernel::kernel::PrepareInvocation::Refused(_)
    ));

    // Defense-in-depth: even if a caller passes llm-zone:local scope alongside a cloud profile,
    // the handler check rejects the mismatch.
    assert!(enforce_authorized_profile_scope(&local_scope, &local_profile).is_ok());
    let mismatch = enforce_authorized_profile_scope(&local_scope, &cloud_profile).unwrap_err();
    assert!(mismatch.0.contains("does not permit LLM profile"));

    // An unscoped surface invoke is resolved to the exact target profile or
    // zone, so a legacy unscoped grant cannot satisfy it and a zone grant can.
    let intent =
        |profile: &str, data_scope: DataScope| app_host_kernel::primitives::surface::ActionIntent {
            capability: llm_cap.clone(),
            input: object(json!({
                "profile": profile,
                "messages": [{"role": "user", "content": "hi"}]
            })),
            data_scope,
            goal: "suggest".into(),
        };
    let resolved = crate::surface_actions::surface_intent_with_llm_scope(
        &kernel,
        &config,
        &local_app,
        intent("llm-provider/local-ollama", DataScope::None),
    )
    .unwrap();
    assert_eq!(resolved.data_scope, local_scope);
    let resolved = crate::surface_actions::surface_intent_with_llm_scope(
        &kernel,
        &config,
        &legacy_app,
        intent("llm-provider/cloud-openai", DataScope::None),
    )
    .unwrap();
    assert_eq!(
        resolved.data_scope,
        DataScope::Resources {
            resource_ids: vec![llm_profile_resource_id("llm-provider/cloud-openai")]
        }
    );
    let explicit = intent("llm-provider/cloud-openai", local_scope.clone());
    let resolved = crate::surface_actions::surface_intent_with_llm_scope(
        &kernel, &config, &local_app, explicit,
    )
    .unwrap();
    assert_eq!(resolved.data_scope, local_scope);
}

const CONSUMER: &str = "consumer";

/// A kernel with the provider and an app that may use one profile.
fn consumer_kernel(
    connector_id: &str,
    handlers: BTreeMap<CapabilityName, CapabilityHandler>,
) -> Arc<StdMutex<Kernel>> {
    use app_host_kernel::manifest::GrantRequest;
    use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
    use app_host_kernel::services::chrome::{
        ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
        EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
    };

    struct ApproveAll;
    impl TrustedChrome for ApproveAll {
        fn confirm_grant(&self, _: GrantIssuancePrompt) -> ApprovalDecision {
            ApprovalDecision::Approved
        }
        fn approve_capability(&self, _: CapabilityApprovalPrompt) -> ApprovalDecision {
            ApprovalDecision::Approved
        }
        fn confirm_event_subscriptions(&self, _: EventSubscriptionPrompt) -> ApprovalDecision {
            ApprovalDecision::Approved
        }
        fn show_notice(&self, _: ChromeNotice) -> Result<(), ChromeNoticeError> {
            Ok(())
        }
    }

    let mut kernel = Kernel::new(Arc::new(ApproveAll));
    let install = kernel
        .prepare_install_with_grant_origin(
            seal(llm_provider_manifest()),
            handlers,
            GrantOrigin::SystemBundled,
        )
        .unwrap();
    kernel.commit_install(install.await_approval()).unwrap();
    let scope = DataScope::Resources {
        resource_ids: vec![llm_profile_resource_id(connector_id)],
    };
    let install = kernel
        .prepare_install(
            seal(AppManifest {
                app_id: AppId::new(CONSUMER),
                version: "0.1.0".into(),
                display_name: "Consumer".into(),
                description: "Calls one profile".into(),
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
                grant_requests: vec![GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: llm_provider_app_id(),
                        capability: CapabilityName::new("llm.generate"),
                    },
                    data_scope: scope.clone(),
                    condition: GrantCondition::Silent,
                    reason: "Generate".into(),
                    duration: GrantDuration::NonExpiring,
                }],
                event_subscriptions: vec![],
            }),
            BTreeMap::new(),
        )
        .unwrap();
    kernel.commit_install(install.await_approval()).unwrap();
    Arc::new(StdMutex::new(kernel))
}

/// Prepare and authorize under the kernel lock. The caller runs the handler
/// without it, exactly like the phased action path of the host.
fn authorize_generation(
    kernel: &StdMutex<Kernel>,
    connector_id: &str,
) -> app_host_kernel::kernel::AuthorizedInvocation {
    use app_host_kernel::kernel::{AuthorizeInvocation, PrepareInvocation};
    use app_host_kernel::primitives::run::Initiator;

    let mut locked = kernel.lock().unwrap();
    let run_id = locked
        .start_run(
            Initiator::App {
                app_id: AppId::new(CONSUMER),
                reason: "generation test".into(),
            },
            "generate",
        )
        .unwrap();
    let PrepareInvocation::Prepared(prepared) = locked
        .prepare_invocation(
            &run_id,
            &CapabilityRef {
                provider: llm_provider_app_id(),
                capability: CapabilityName::new("llm.generate"),
            },
            app_host_kernel::invocation::InvocationRequest {
                input: object(json!({
                    "profile": connector_id,
                    "messages": [{"role": "user", "content": "hi"}]
                })),
                data_scope: DataScope::Resources {
                    resource_ids: vec![llm_profile_resource_id(connector_id)],
                },
            },
        )
        .unwrap()
    else {
        panic!("generation refused");
    };
    let AuthorizeInvocation::Authorized(authorized) = locked
        .authorize_invocation(prepared.await_approval())
        .unwrap()
    else {
        panic!("generation refused during authorization");
    };
    authorized
}

#[test]
fn concurrent_oauth_generations_serialize_refresh_and_reject_stale_writeback() {
    use app_host_kernel::invocation::InvocationResult;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Stands in for the pi-ai worker: reports the access token it was
    /// handed, waits for the test, then refreshes it to `refreshed`.
    struct RefreshingBackend {
        access: String,
        refreshed: StdMutex<Option<OAuthCredential>>,
        entered: StdMutex<mpsc::Sender<String>>,
        release: Arc<StdMutex<mpsc::Receiver<()>>>,
    }

    impl LlmBackend for RefreshingBackend {
        fn complete(&self, _: &CompletionRequest) -> Result<LlmResponse, LlmProviderError> {
            self.entered
                .lock()
                .unwrap()
                .send(self.access.clone())
                .unwrap();
            self.release.lock().unwrap().recv().unwrap();
            Ok(LlmResponse {
                message: ChatMessage {
                    images: vec![],
                    role: "assistant".into(),
                    content: "ok".into(),
                    tool_calls: None,
                    tool_call_id: None,
                    name: None,
                },
                reasoning: None,
                usage: None,
                provider_metrics: None,
                finish_reason: "stop".into(),
            })
        }

        fn take_credential_update(&self) -> Result<Option<OAuthCredential>, LlmProviderError> {
            Ok(self.refreshed.lock().unwrap().take())
        }
    }

    fn credential(access: &str) -> String {
        format!(r#"{{"type":"oauth","access":"{access}","refresh":"r-{access}","expires":1}}"#)
    }
    fn access_of(serialized: &str) -> String {
        serde_json::from_str::<Value>(serialized).unwrap()["access"]
            .as_str()
            .unwrap()
            .to_string()
    }

    let connector_id = "llm-provider/codex";
    let config = Arc::new(Mutex::new(HostConfigService::default()));
    {
        let mut config = config.lock().unwrap();
        config
            .upsert_connector_config_with_egress_acknowledgement(
                crate::config::ConnectorConfigView {
                    id: connector_id.into(),
                    kind: crate::config::ConnectorKind::OpenaiCodex,
                    base_url: "https://api.openai.com/v1".into(),
                    default_model: "model".into(),
                    default_variant: None,
                    default_text_verbosity: None,
                    secret_refs: BTreeMap::from([("oauth".into(), "codex-oauth".into())]),
                },
            )
            .unwrap();
        config
            .write_llm_profile_oauth_credential_persisted(connector_id, credential("access-0"))
            .unwrap();
    }
    let stored = || {
        access_of(
            &config
                .lock()
                .unwrap()
                .read_llm_profile_oauth_credential(connector_id)
                .unwrap()
                .unwrap(),
        )
    };

    let usage = Arc::new(UsageStore::in_memory());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let entered_tx = StdMutex::new(entered_tx);
    let release_rx = Arc::new(StdMutex::new(release_rx));
    let handlers = llm_provider_handlers_with_backend(
        config.clone(),
        usage.clone(),
        move |_, _, oauth: Option<String>| {
            let access = access_of(&oauth.expect("OAuth profile captures its credential"));
            let refreshed = OAuthCredential::parse_serialized(&credential(&format!("{access}+")))?;
            Ok(Box::new(RefreshingBackend {
                access,
                refreshed: StdMutex::new(Some(refreshed)),
                entered: StdMutex::new(entered_tx.lock().unwrap().clone()),
                release: release_rx.clone(),
            }))
        },
    );

    let kernel = consumer_kernel(connector_id, handlers);

    let spawn_generate = || {
        let kernel = kernel.clone();
        let authorized = authorize_generation(&kernel, connector_id);
        std::thread::spawn(move || {
            let executed = authorized.execute();
            kernel
                .lock()
                .unwrap()
                .finalize_invocation(executed)
                .unwrap()
        })
    };
    let profile = config.lock().unwrap().llm_profile(connector_id).unwrap();
    let rotation_held = || {
        rotation_lock(&config, &profile)
            .unwrap()
            .unwrap()
            .try_lock()
            .is_err()
    };

    // Two refreshing calls on one profile: the second waits for the first's
    // rotation and then starts from its refreshed credential.
    let first = spawn_generate();
    assert_eq!(entered_rx.recv().unwrap(), "access-0");
    let second = spawn_generate();
    assert!(entered_rx.recv_timeout(Duration::from_millis(200)).is_err());
    assert!(rotation_held());
    release_tx.send(()).unwrap();
    assert!(matches!(
        first.join().unwrap(),
        InvocationResult::Completed { .. }
    ));
    assert_eq!(entered_rx.recv().unwrap(), "access-0+");
    release_tx.send(()).unwrap();
    assert!(matches!(
        second.join().unwrap(),
        InvocationResult::Completed { .. }
    ));
    assert_eq!(stored(), "access-0++");
    assert!(!rotation_held());

    // A rotation that lands while a call is in flight (for example a new
    // sign-in) wins: the in-flight call's stale refresh is not written back.
    let third = spawn_generate();
    assert_eq!(entered_rx.recv().unwrap(), "access-0++");
    config
        .lock()
        .unwrap()
        .write_llm_profile_oauth_credential_persisted(connector_id, credential("signed-in"))
        .unwrap();
    release_tx.send(()).unwrap();
    let InvocationResult::Failed { error } = third.join().unwrap() else {
        panic!("a stale OAuth writeback must fail the call");
    };
    assert!(error.contains("credential changed"), "{error}");
    assert_eq!(stored(), "signed-in");

    // The provider did not say how much any of them used.
    let today = crate::usage::now().1;
    let records = usage.records(today, today).unwrap();
    assert_eq!(records.len(), 3);
    assert!(records
        .iter()
        .all(|record| record.billing == Billing::Subscription && record.input.is_none()));
}

#[test]
fn every_generation_is_recorded_and_a_used_budget_stops_the_next() {
    use crate::usage::{BudgetPeriod, BudgetUnit, UsageBudget};
    use app_host_kernel::invocation::InvocationResult;

    struct Scripted(Result<LlmResponse, LlmProviderError>);
    impl LlmBackend for Scripted {
        fn complete(&self, _: &CompletionRequest) -> Result<LlmResponse, LlmProviderError> {
            self.0.clone()
        }
    }
    let answer = |usage| LlmResponse {
        message: ChatMessage {
            images: vec![],
            role: "assistant".into(),
            content: "ok".into(),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        },
        reasoning: None,
        usage,
        provider_metrics: Some(crate::llm_client::ProviderMetrics {
            time_to_first_token_ms: Some(40),
            total_latency_ms: 90,
        }),
        finish_reason: "stop".into(),
    };
    let counted = crate::llm_client::Usage {
        prompt_tokens: Some(100),
        completion_tokens: Some(20),
        total_tokens: Some(120),
        cache_read_tokens: Some(60),
        cache_write_tokens: None,
        cost: Some(0.25),
    };

    let connector_id = "llm-provider/cloud";
    let config = Arc::new(Mutex::new(HostConfigService::default()));
    config
        .lock()
        .unwrap()
        .upsert_connector_config_with_egress_acknowledgement(crate::config::ConnectorConfigView {
            id: connector_id.into(),
            kind: crate::config::ConnectorKind::OpenAiCompatible,
            base_url: "https://models.example.com/v1".into(),
            default_model: "model".into(),
            default_variant: None,
            default_text_verbosity: None,
            secret_refs: BTreeMap::new(),
        })
        .unwrap();
    let answers = StdMutex::new(vec![
        Ok(answer(Some(counted))),
        Err(LlmProviderError("provider failed".into())),
        Ok(answer(None)),
    ]);
    let usage = Arc::new(UsageStore::in_memory());
    let handlers = llm_provider_handlers_with_backend(config, usage.clone(), move |_, _, _| {
        Ok(Box::new(Scripted(answers.lock().unwrap().pop().unwrap())))
    });
    let kernel = consumer_kernel(connector_id, handlers);
    let generate = || {
        let executed = authorize_generation(&kernel, connector_id).execute();
        kernel
            .lock()
            .unwrap()
            .finalize_invocation(executed)
            .unwrap()
    };

    assert!(matches!(generate(), InvocationResult::Completed { .. }));
    assert!(matches!(generate(), InvocationResult::Failed { .. }));
    assert!(matches!(generate(), InvocationResult::Completed { .. }));
    let today = crate::usage::now().1;
    let records = usage.records(today, today).unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(
        (records[0].outcome, records[0].input, records[0].cost),
        (Outcome::Completed, None, None)
    );
    assert_eq!(
        (records[1].outcome, records[1].input),
        (Outcome::Failed, None)
    );
    let counted = &records[2];
    assert_eq!(
        (
            counted.app.as_str(),
            counted.model.as_str(),
            counted.billing
        ),
        (CONSUMER, "model", Billing::PerUse)
    );
    assert_eq!(
        (counted.input, counted.output, counted.cache_read),
        (Some(100), Some(20), Some(60))
    );
    assert_eq!(
        (counted.cache_write, counted.cost, counted.first_text_ms),
        (None, Some(0.25), Some(40))
    );

    // No answer is left in the script, so a request that got through would panic.
    let budget = UsageBudget {
        period: BudgetPeriod::Day,
        unit: BudgetUnit::Dollars,
        amount: 0.25,
        stops: true,
    };
    usage.set_budget(connector_id, Some(budget)).unwrap();
    let InvocationResult::Failed { error } = generate() else {
        panic!("a used budget must stop the request");
    };
    assert!(error.contains(crate::usage::USED_UP), "{error}");
    assert_eq!(usage.records(today, today).unwrap().len(), 3);
}
