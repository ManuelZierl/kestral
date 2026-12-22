use super::*;

#[test]
fn delete_excludes_sends_until_release_and_cancellation_does_not_release_early() {
    let path = std::env::temp_dir().join(format!("chat-ops-{}.json", uuid::Uuid::new_v4()));
    let mut store = ChatStore::new(path).unwrap();
    let id = store.create_thread().unwrap().id;
    let store = Mutex::new(store);
    let ops = Arc::new(ChatOperations::default());
    let cancelled = Arc::new(AtomicBool::new(false));
    let admit = || ops.admit(&store, &id, "request", "hello", cancelled.clone());
    let deleting = ops.reserve_delete(&id).unwrap();
    assert!(admit().is_err());
    assert!(ops.cancel(&id).is_err());
    drop(deleting);
    let Admission::Started(send) = admit().unwrap() else {
        panic!("unexpected replay")
    };
    let run = app_host_kernel::ids::new_run_id();
    ops.track(&id, run.clone());
    assert_eq!(ops.cancel(&id).unwrap(), [run]);
    assert!(cancelled.load(Ordering::Acquire));
    assert!(ops.reserve_delete(&id).is_err());
    assert!(ops.without_sends(|| Ok(())).is_err());
    drop(send);
    ops.without_sends(|| Ok(())).unwrap();
    ops.reserve_delete(&id).unwrap();
}

#[test]
fn request_status_follows_a_send_without_admitting_one() {
    let path = std::env::temp_dir().join(format!("chat-ops-{}.json", uuid::Uuid::new_v4()));
    let mut store = ChatStore::new(path.clone()).unwrap();
    let id = store.create_thread().unwrap().id;
    let store = Mutex::new(store);
    let ops = Arc::new(ChatOperations::default());
    let status = |request: &str| ops.request_status(&store, &id, request).unwrap();
    let event = |kind: &str, content: &str| ChatStreamEvent {
        kind: kind.into(),
        content: content.into(),
        reasoning: String::new(),
    };

    assert_eq!(status("request"), ChatRequestStatus::Unknown);
    assert!(ops.0.lock().unwrap().is_empty(), "reading must not reserve");

    let cancelled = Arc::new(AtomicBool::new(false));
    let Admission::Started(send) = ops
        .admit(&store, &id, "request", "hello", cancelled)
        .unwrap()
    else {
        panic!("unexpected replay")
    };
    // Running even before the user's message is recorded, for example while an
    // egress approval is open.
    ops.record_stream(&id, &event("llm-stream-delta", "stale"));
    ops.record_stream(&id, &event("llm-stream-start", ""));
    ops.record_stream(&id, &event("llm-stream-delta", "Hel"));
    ops.record_stream(&id, &event("llm-stream-delta", "lo"));
    assert_eq!(
        serde_json::to_value(status("request")).unwrap(),
        serde_json::json!({ "state": "running", "text": "Hello", "reasoning": "" })
    );
    assert_eq!(status("other"), ChatRequestStatus::Unknown);

    store
        .lock()
        .unwrap()
        .append_user_message(&id, "hello".into(), "request".into())
        .unwrap();
    assert!(matches!(status("request"), ChatRequestStatus::Running(_)));
    drop(send);
    assert_eq!(status("request"), ChatRequestStatus::Interrupted);
    store
        .lock()
        .unwrap()
        .complete_request(&id, "request", vec![])
        .unwrap();
    assert_eq!(status("request"), ChatRequestStatus::Completed);
    assert!(ops.request_status(&store, "missing", "request").is_err());
    let _ = std::fs::remove_file(path);
}
