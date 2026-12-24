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
fn an_abandoned_send_is_marked_interrupted_and_never_replayed() {
    let path = std::env::temp_dir().join(format!("chat-ops-{}.json", uuid::Uuid::new_v4()));
    let mut store = ChatStore::new(path).unwrap();
    let id = store.create_thread().unwrap().id;
    let store = Mutex::new(store);
    let ops = Arc::new(ChatOperations::default());
    let cancelled = Arc::new(AtomicBool::new(false));
    let Admission::Started(send) = ops
        .admit(&store, &id, "lost", "hello", cancelled.clone())
        .unwrap()
    else {
        panic!("unexpected replay")
    };
    store
        .lock()
        .unwrap()
        .append_user_message(&id, "hello".into(), "lost".into())
        .unwrap();
    let status = |ops: &ChatOperations| {
        ops.read_thread(&store, &id).unwrap().messages()[0]
            .status
            .clone()
    };
    assert_eq!(
        status(&ops),
        Some(crate::chat_store::ChatMessageStatus::Pending)
    );
    // The request was dropped before it could store an outcome.
    drop(send);
    assert_eq!(
        status(&ops),
        Some(crate::chat_store::ChatMessageStatus::Interrupted)
    );

    let Admission::Completed(thread) = ops
        .admit(&store, &id, "lost", "hello", cancelled.clone())
        .unwrap()
    else {
        panic!("an interrupted request must not run again")
    };
    assert_eq!(
        thread.messages()[0].status,
        Some(crate::chat_store::ChatMessageStatus::Interrupted)
    );
    assert!(matches!(
        ops.admit(&store, &id, "next", "hello", cancelled),
        Ok(Admission::Started(_))
    ));
}
