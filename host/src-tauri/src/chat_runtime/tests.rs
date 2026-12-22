use super::*;

#[test]
fn provider_timeout_is_not_reported_as_user_cancellation() {
    assert_eq!(
        user_facing_chat_error("LLM call failed: pi-ai worker response timed out"),
        "The model provider did not respond within 120 seconds. Completed tool calls remain in the run history."
    );
}

#[test]
fn unconfigured_provider_failure_has_actionable_guidance() {
    assert_eq!(
        user_facing_chat_error(&format!(
            "LLM call failed: {}",
            crate::llm_provider::NO_PROVIDER_CONFIGURED_ERROR
        )),
        "I can't generate a model response because no model provider is configured. Use Configure model provider below or open Settings -> Model providers, then add a profile and select it as the default for Chat."
    );
}

#[test]
fn unavailable_execution_path_does_not_point_to_a_nonexistent_run() {
    assert_eq!(
        user_facing_chat_error("chat has no available execution path"),
        "Chat has no available model execution path. Configure a model provider or restore Chat's model or agent permission in Settings -> Permissions."
    );
}

#[test]
fn provider_failure_points_to_provider_settings() {
    assert_eq!(
        user_facing_chat_error("LLM call failed: provider authentication failed"),
        "The selected model provider could not complete the request. Check its connection and credentials in Settings -> Model providers. Completed tool calls remain in the run history."
    );
}

#[test]
fn agent_denial_points_to_permissions() {
    assert_eq!(
        user_facing_chat_error("Agent Engine was denied. Technical detail: GrantRevoked"),
        "Chat's Agent Engine permission is no longer available. Open Settings -> Permissions to review it, then try again."
    );
}

#[test]
fn agent_failure_does_not_prescribe_reinstalling_the_engine() {
    assert_eq!(
        user_facing_chat_error(
            "Agent Engine could not complete this message. Technical detail: invalid tool input"
        ),
        "Agent Engine could not complete this request. Retry once. If it keeps failing, open System for the run details."
    );
}

#[test]
fn post_dispatch_recording_failure_warns_against_blind_retry() {
    use crate::tests::{build_test_host, failing_kernel, startup_test_dir, FailAt, FailingStore};
    use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome};
    use app_host_kernel::primitives::grant::GrantOrigin;
    use std::sync::atomic::AtomicUsize;

    let path = startup_test_dir("chat-recording-failure");
    let host = build_test_host(path.clone()).unwrap();
    let store = FailingStore::new(FailAt::Finalization);
    let calls = Arc::new(AtomicUsize::new(0));
    {
        let mut kernel = host.kernel.lock().unwrap();
        *kernel = failing_kernel(&store);
        let handler = |result: serde_json::Value, calls: Option<Arc<AtomicUsize>>| {
            Box::new(move |_: &_, _: &_| {
                if let Some(calls) = &calls {
                    calls.fetch_add(1, Ordering::SeqCst);
                }
                Ok(CapabilityOutcome {
                    result: result.clone(),
                    artifacts: vec![],
                })
            }) as CapabilityHandler
        };
        let prepared = kernel
            .prepare_install_with_grant_origin(
                app_host_kernel::manifest::seal(crate::llm_provider::llm_provider_manifest()),
                std::collections::BTreeMap::from([
                    (
                        CapabilityName::new("llm.generate"),
                        handler(
                            serde_json::json!({
                                "message": {"role": "assistant", "content": "Hello"},
                                "finish_reason": "stop"
                            }),
                            Some(calls.clone()),
                        ),
                    ),
                    (
                        CapabilityName::new("llm.models.list"),
                        handler(serde_json::json!({"models": [], "refreshed": false}), None),
                    ),
                    (
                        CapabilityName::new("llm.models.refresh"),
                        handler(serde_json::json!({"models": [], "refreshed": true}), None),
                    ),
                ]),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
        let prepared = kernel
            .prepare_install_with_grant_origin(
                chat_app::chat_manifest_for_kernel(&kernel),
                chat_app::chat_handlers(host.chat_store.clone()),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    let thread = host.chat_store.lock().unwrap().create_thread().unwrap();

    let result = tauri::async_runtime::block_on(send_chat_message_with_progress(
        host.chat.clone(),
        thread.id,
        "hello".into(),
        "request-1".into(),
        Arc::new(|_| {}),
    ))
    .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let reply = result.thread.messages().pop().unwrap();
    assert_eq!(reply.status, Some(ChatMessageStatus::Failed));
    assert_eq!(
        reply.text,
        "A model or tool call may have run, but Kestral could not record it. Restart Kestral and check System before retrying."
    );
    assert!(host.kernel.try_lock().is_ok());
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn a_send_that_cannot_be_planned_stores_no_message() {
    use crate::tests::{build_test_host, startup_test_dir};

    let path = startup_test_dir("chat-unplannable");
    let host = build_test_host(path.clone()).unwrap();
    let thread = {
        let mut store = host.chat_store.lock().unwrap();
        let thread = store.create_thread().unwrap();
        store
            .bind_identity(&thread.id, Some("identity.missing".into()))
            .unwrap();
        thread
    };

    let error = tauri::async_runtime::block_on(send_chat_message_with_progress(
        host.chat.clone(),
        thread.id.clone(),
        "Hello".into(),
        "request-1".into(),
        Arc::new(|_| {}),
    ))
    .unwrap_err();

    assert_eq!(error, "unknown identity: identity.missing");
    let stored = host.chat_store.lock().unwrap();
    assert!(stored.get_thread(&thread.id).unwrap().messages().is_empty());
    drop(stored);
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}
