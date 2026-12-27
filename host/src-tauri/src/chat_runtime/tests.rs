use super::*;

#[test]
fn provider_timeout_is_not_reported_as_user_cancellation() {
    assert_eq!(
        user_facing_chat_error("LLM call failed: pi-ai worker response timed out", true),
        "The model provider did not respond within 120 seconds. Completed tool calls remain in the run history."
    );
}

#[test]
fn unconfigured_provider_failure_has_actionable_guidance() {
    assert_eq!(
        user_facing_chat_error(&format!(
            "LLM call failed: {}",
            crate::llm_provider::NO_PROVIDER_CONFIGURED_ERROR
        ), false),
        "I can't generate a model response because no model provider is configured. Use Configure model provider below or open Settings -> Model providers, then add a profile and select it as the default for Chat."
    );
}

#[test]
fn unavailable_execution_path_does_not_point_to_a_nonexistent_run() {
    assert_eq!(
        user_facing_chat_error("chat has no available execution path", false),
        "Chat has no available model execution path. Configure a model provider or restore Chat's model or agent permission in Settings -> Permissions."
    );
}

#[test]
fn a_refused_model_request_says_who_refused_it() {
    let message =
        |reason: &str| user_facing_chat_error(&format!("LLM call refused: {reason}"), false);
    assert!(message("ApprovalDenied").starts_with("You did not allow"));
    assert!(message("ApprovalExpired").contains("waited too long"));
    assert!(message("GrantRevoked").contains("Settings -> Permissions"));
}

#[test]
fn each_provider_failure_cause_has_its_own_sentence() {
    let codes = [
        "provider_auth",
        "provider_rate_limit",
        "provider_server",
        "provider_no_images",
        "provider_rejected",
        "provider_redirect",
        "provider_unreachable",
        "provider_disconnected",
        "provider_not_api",
        "provider_invalid_response",
        "provider_error",
    ];
    let sentences: std::collections::BTreeSet<String> = codes
        .iter()
        .map(|code| {
            user_facing_chat_error(&format!("LLM call failed: {code}: upstream words"), false)
        })
        .collect();
    assert_eq!(sentences.len(), codes.len());
    assert!(sentences
        .iter()
        .all(|sentence| !sentence.contains("tool calls") && !sentence.contains("upstream words")));
}

#[test]
fn provider_wording_is_never_read_as_a_cancel_or_a_timeout() {
    for wording in [
        "Your subscription was cancelled",
        "quota deadline exceeded, timed out",
        "kernel busy",
    ] {
        let error = format!("LLM call failed: provider_auth: {wording}");
        assert!(!was_cancelled(&error));
        assert!(user_facing_chat_error(&error, false).contains("refused the API key"));
    }
    assert!(was_cancelled("chat request cancelled"));
    assert!(was_cancelled("LLM call failed: LLM request cancelled"));
}

#[test]
fn the_tool_call_remark_appears_only_when_tools_ran() {
    let error = "LLM call failed: provider_server: unavailable";
    assert!(user_facing_chat_error(error, true).ends_with("remain in the run history."));
    assert!(!user_facing_chat_error(error, false).contains("tool calls"));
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
                        CapabilityName::new(crate::llm_provider::GENERATE_WITH_IMAGES),
                        handler(serde_json::json!({}), None),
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
        vec![],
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
        vec![],
        "request-1".into(),
        Arc::new(|_| {}),
    ))
    .unwrap_err();

    assert!(
        error.contains("identity this chat uses was deleted"),
        "{error}"
    );
    let stored = host.chat_store.lock().unwrap();
    assert!(stored.get_thread(&thread.id).unwrap().messages().is_empty());
    drop(stored);
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn a_cancelled_reply_keeps_the_streamed_text_and_says_it_is_incomplete() {
    let mut partial = PartialReply::default();
    for (kind, content) in [
        (ChatStreamEventKind::LlmStreamStart, ""),
        (ChatStreamEventKind::LlmStreamDelta, "earlier step"),
        (ChatStreamEventKind::LlmStreamStart, ""),
        (ChatStreamEventKind::LlmStreamDelta, "Half an "),
        (ChatStreamEventKind::LlmStreamDelta, "answer"),
    ] {
        partial.record(&ChatStreamEvent {
            kind,
            content: content.into(),
            reasoning: String::new(),
        });
    }

    let explanation = ChatMessage {
        message_id: String::new(),
        role: ChatMessageRole::Assistant,
        status: Some(ChatMessageStatus::Cancelled),
        text: "Stopped.".into(),
        reasoning: None,
        run_id: None,
        artifact_ids: vec![],
        images: vec![],
        client_request_id: None,
        created_at: chrono::Utc::now().to_rfc3339(),
        completed_at: None,
    };
    let mut messages = vec![explanation.clone()];

    keep_partial_reply(&mut messages, &partial);

    assert_eq!(messages[0].text, "Half an answer");
    assert_eq!(messages[0].status, Some(ChatMessageStatus::Cancelled));
    assert_eq!(messages[1].text, "The reply above is incomplete. Stopped.");
    let mut nothing_shown = vec![explanation];
    keep_partial_reply(&mut nothing_shown, &PartialReply::default());
    assert_eq!(nothing_shown.len(), 1);
    assert_eq!(nothing_shown[0].text, "Stopped.");
}
