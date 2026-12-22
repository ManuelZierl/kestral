use super::*;
use crate::tests::{
    build_test_host, failing_kernel, install_counted_provider, install_holder, startup_test_dir,
    FailAt, FailingStore, INJECTED_FAILURE,
};
use app_host_kernel::primitives::grant::GrantCondition;
use serde_json::json;
use std::sync::atomic::Ordering;

#[test]
fn recording_failure_says_whether_audio_reached_the_provider() {
    for (fail_at, dispatched) in [(FailAt::Authorization, false), (FailAt::Finalization, true)] {
        let path = startup_test_dir("dictation-recording-failure");
        let host = build_test_host(path.clone()).unwrap();
        let store = FailingStore::new(fail_at);
        let (provider, calls) = {
            let mut kernel = host.kernel.lock().unwrap();
            *kernel = failing_kernel(&store);
            let (capability, calls) =
                install_counted_provider(&mut kernel, CAPABILITY, json!({"text": "hello"}));
            install_holder(
                &mut kernel,
                &chat_app_id(),
                vec![],
                &capability,
                Some(GrantCondition::RequiresApproval),
            );
            (capability.provider, calls)
        };
        let recording = serde_json::from_value(json!({
            "audio_base64": STANDARD.encode(b"audio"),
            "mime_type": "audio/webm",
            "language": "auto"
        }))
        .unwrap();

        let error = transcribe(host.clone(), provider, "request-1".into(), recording).unwrap_err();

        assert!(error.contains(INJECTED_FAILURE), "{error}");
        assert_eq!(error.contains("may have executed"), dispatched, "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(dispatched));
        assert!(host.dictation.lock().unwrap().is_none());
        assert!(host.kernel.try_lock().is_ok());
        drop(host);
        let _ = std::fs::remove_dir_all(path);
    }
}
