use super::*;
use crate::chat_app::install_chat_app;
use crate::tests::{
    build_test_host, failing_kernel, install_counted_provider, install_holder, startup_test_dir,
    FailAt, FailingStore, INJECTED_FAILURE,
};
use crate::Host;
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, HandlerFailure};
use app_host_kernel::manifest::{seal, AppManifest, GrantRequest};
use app_host_kernel::primitives::capability::{CapabilityDeclaration, CapabilityEffect};
use app_host_kernel::primitives::grant::{GrantCondition, GrantDuration, GrantScope};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Mutex};
use std::thread;

const PROVIDER: &str = "com.example.speech";

fn recording() -> Recording {
    Recording {
        audio_base64: "YWJj".into(),
        mime_type: "audio/webm".into(),
        language: "auto".into(),
    }
}

fn provider_manifest() -> AppManifest {
    AppManifest {
        app_id: AppId::new(PROVIDER),
        version: "1.0.0".into(),
        display_name: "Speech fixture".into(),
        description: "Transcription test provider".into(),
        capabilities: vec![CapabilityDeclaration {
            output_data_class: None,
            projection: false,
            name: CapabilityName::new(CAPABILITY),
            description: "Transcribe a recording.".into(),
            input_schema: json!({"type": "object"}).as_object().cloned().unwrap(),
            effect: CapabilityEffect::ExternalWrite,
            output_schema: None,
        }],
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
        grant_requests: vec![],
        event_subscriptions: vec![],
    }
}

/// A host with Chat and a speech provider whose handler is `handler`.
/// `grant` decides whether Chat holds the exact transcription grant.
fn host_with_provider(
    label: &str,
    grant: bool,
    handler: impl Fn() -> Result<Value, HandlerFailure> + Send + Sync + 'static,
) -> Arc<Host> {
    let host = build_test_host(startup_test_dir(label)).unwrap();
    let mut kernel = host.kernel.lock().unwrap();
    let handler: CapabilityHandler = Box::new(move |_, _| {
        handler().map(|result| CapabilityOutcome {
            result,
            artifacts: vec![],
        })
    });
    let prepared = kernel
        .prepare_install(
            seal(provider_manifest()),
            BTreeMap::from([(CapabilityName::new(CAPABILITY), handler)]),
        )
        .unwrap();
    kernel.commit_install(prepared.await_approval()).unwrap();
    install_chat_app(&mut kernel).unwrap();
    if grant {
        kernel
            .issue_grant(
                &chat_app_id(),
                &GrantRequest {
                    scope: GrantScope::ExactCapability {
                        provider: AppId::new(PROVIDER),
                        capability: CapabilityName::new(CAPABILITY),
                    },
                    data_scope: DataScope::None,
                    condition: GrantCondition::Silent,
                    reason: "test".into(),
                    duration: GrantDuration::NonExpiring,
                },
            )
            .unwrap();
    }
    drop(kernel);
    host
}

fn transcribe_with(
    host: &Arc<Host>,
    request_id: &str,
    recording: Recording,
) -> Result<String, String> {
    transcribe(
        host.dictation.clone(),
        AppId::new(PROVIDER),
        request_id.into(),
        recording,
    )
}

#[test]
fn validation_bounds_format_size_encoding_and_language() {
    assert!(recording().validate().is_ok());
    for mime_type in ["audio/mp4", "audio/ogg"] {
        let valid = Recording {
            mime_type: mime_type.into(),
            ..recording()
        };
        assert!(valid.validate().is_ok(), "{mime_type}");
    }
    let largest = Recording {
        audio_base64: "AAAA".repeat(240_000),
        ..recording()
    };
    assert!(largest.validate().is_ok());

    let invalid = [
        Recording {
            mime_type: "audio/wav".into(),
            ..recording()
        },
        Recording {
            audio_base64: String::new(),
            ..recording()
        },
        Recording {
            audio_base64: "AAAA".repeat(240_001),
            ..recording()
        },
        Recording {
            audio_base64: "not base64!".into(),
            ..recording()
        },
        Recording {
            language: "EN".into(),
            ..recording()
        },
        Recording {
            language: "eng".into(),
            ..recording()
        },
        Recording {
            language: String::new(),
            ..recording()
        },
    ];
    for recording in invalid {
        assert_eq!(
            recording.validate().unwrap_err(),
            "Invalid recording, language or size (maximum 720 KB)"
        );
    }
}

#[test]
fn invalid_recordings_and_request_ids_never_reach_the_provider() {
    let host = host_with_provider("dictation-invalid", true, || {
        panic!("provider must not be invoked")
    });
    let oversized = Recording {
        audio_base64: "AAAA".repeat(240_001),
        ..recording()
    };
    assert!(transcribe_with(&host, "clip", oversized).is_err());
    for request_id in [String::new(), "x".repeat(129)] {
        assert_eq!(
            transcribe_with(&host, &request_id, recording()).unwrap_err(),
            "Invalid dictation request ID"
        );
    }
    assert!(host.dictation.active.lock().unwrap().is_none());
}

#[test]
fn completed_transcript_is_trimmed_and_releases_the_active_slot() {
    let host = host_with_provider("dictation-completed", true, || {
        Ok(json!({"text": "  hello world \n"}))
    });
    assert_eq!(
        transcribe_with(&host, "clip", recording()).unwrap(),
        "hello world"
    );
    assert!(host.dictation.active.lock().unwrap().is_none());
    assert_eq!(
        transcribe_with(&host, "next", recording()).unwrap(),
        "hello world"
    );
}

#[test]
fn unusable_transcripts_are_errors() {
    for (label, result) in [
        ("dictation-blank", json!({"text": "   "})),
        ("dictation-missing", json!({"words": "hello"})),
        ("dictation-long", json!({"text": "a".repeat(32_001)})),
    ] {
        let host = host_with_provider(label, true, move || Ok(result.clone()));
        assert_eq!(
            transcribe_with(&host, "clip", recording()).unwrap_err(),
            "No usable transcript returned"
        );
    }
}

#[test]
fn a_second_transcription_is_refused_while_one_is_active() {
    let host = host_with_provider("dictation-single", true, || {
        panic!("provider must not be invoked")
    });
    let run = {
        let mut kernel = host.kernel.lock().unwrap();
        kernel
            .start_run(
                Initiator::App {
                    app_id: chat_app_id(),
                    reason: "test".into(),
                },
                "occupy",
            )
            .unwrap()
    };
    *host.dictation.active.lock().unwrap() = Some(("first".into(), run.clone()));
    assert_eq!(
        transcribe_with(&host, "second", recording()).unwrap_err(),
        "Another transcription is already running"
    );
    assert_eq!(
        host.dictation.active.lock().unwrap().as_ref(),
        Some(&("first".to_string(), run))
    );
}

#[test]
fn missing_grant_maps_to_a_refusal() {
    let host = host_with_provider("dictation-refused", false, || {
        panic!("provider must not be invoked")
    });
    assert_eq!(
        transcribe_with(&host, "clip", recording()).unwrap_err(),
        "Transcription was refused or cancelled"
    );
    assert!(host.dictation.active.lock().unwrap().is_none());
}

#[test]
fn provider_failure_is_returned_and_releases_the_active_slot() {
    let host = host_with_provider("dictation-failed", true, || {
        Err(HandlerFailure("speech server unavailable".into()))
    });
    let error = transcribe_with(&host, "clip", recording()).unwrap_err();
    assert!(error.contains("speech server unavailable"), "{error}");
    assert!(host.dictation.active.lock().unwrap().is_none());
}

#[test]
fn cancel_stops_only_the_matching_request() {
    let (started, wait_started) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let gate = Mutex::new((started, wait_release));
    let host = host_with_provider("dictation-cancel", true, move || {
        let gate = gate.lock().unwrap();
        gate.0.send(()).unwrap();
        gate.1.recv().unwrap();
        Ok(json!({"text": "done"}))
    });
    let run_cancelling = |request_id: &'static str| {
        let worker = {
            let host = host.clone();
            thread::spawn(move || transcribe_with(&host, "clip", recording()))
        };
        wait_started.recv().unwrap();
        let run = host
            .dictation
            .active
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .1
            .clone();
        cancel(
            &host.dictation,
            &mut host.kernel.lock().unwrap(),
            request_id,
        )
        .unwrap();
        release.send(()).unwrap();
        let result = worker.join().unwrap();
        assert!(host.dictation.active.lock().unwrap().is_none());
        let terminal = host
            .kernel
            .lock()
            .unwrap()
            .run_view(&run)
            .unwrap()
            .terminal_state;
        (result, terminal)
    };

    assert_eq!(
        run_cancelling("stale"),
        (Ok("done".into()), Some(RunTerminalState::Completed))
    );
    assert_eq!(
        run_cancelling("clip"),
        (
            Err("Transcription was refused or cancelled".into()),
            Some(RunTerminalState::Cancelled)
        )
    );
}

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

        let error = transcribe(
            host.dictation.clone(),
            provider,
            "request-1".into(),
            recording,
        )
        .unwrap_err();

        assert!(error.contains(INJECTED_FAILURE), "{error}");
        assert_eq!(error.contains("may have executed"), dispatched, "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(dispatched));
        assert!(host.dictation.active.lock().unwrap().is_none());
        assert!(host.kernel.try_lock().is_ok());
        drop(host);
        let _ = std::fs::remove_dir_all(path);
    }
}
