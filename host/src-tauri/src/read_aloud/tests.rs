use std::sync::atomic::Ordering;

use app_host_kernel::primitives::grant::GrantCondition;
use serde_json::{json, Value};

use super::*;
use crate::chat_app::chat_app_id;
use crate::tests::{build_test_host, install_counted_provider, install_holder, startup_test_dir};

fn part(text: &str) -> SpeechPart {
    SpeechPart {
        text: text.into(),
        sample: text.into(),
    }
}

/// What Chat gets from a provider that answers with `answer`, and how often it
/// was asked.
fn hear(label: &str, granted: bool, text: &str, answer: Value) -> (Result<String, String>, usize) {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    let (provider, calls) = {
        let mut kernel = host.kernel.lock().unwrap();
        let (capability, calls) = install_counted_provider(&mut kernel, CAPABILITY, answer);
        install_holder(
            &mut kernel,
            &chat_app_id(),
            vec![],
            &capability,
            granted.then_some(GrantCondition::Silent),
        );
        (capability.provider, calls)
    };
    let audio = synthesize(&host.read_aloud, provider, "part-1".into(), part(text));
    assert!(host.read_aloud.active().is_empty());
    let _ = std::fs::remove_dir_all(path);
    (
        audio.map(|audio| audio.mime_type),
        calls.load(Ordering::SeqCst),
    )
}

#[test]
fn a_granted_provider_turns_text_into_audio() {
    let audio = json!({"mime_type": "audio/wav", "audio_base64": "UklGRg=="});
    assert_eq!(
        hear("aloud-ok", true, "Hello", audio.clone()),
        (Ok("audio/wav".into()), 1)
    );
    let refused = hear("aloud-refused", false, "Hello", audio.clone());
    assert_eq!(
        refused,
        (Err("Reading aloud was refused or cancelled".into()), 0)
    );
    for text in ["  ", &"x".repeat(MAX_TEXT_CHARS + 1)] {
        let (result, calls) = hear("aloud-invalid", true, text, audio.clone());
        assert_eq!((result.is_err(), calls), (true, 0));
    }
}

#[test]
fn only_audio_reaches_the_player() {
    for answer in [
        json!({"mime_type": "text/html", "audio_base64": "PGI+"}),
        json!({"mime_type": "audio/wav", "audio_base64": "not base64"}),
        json!({"mime_type": "audio/wav", "audio_base64": ""}),
        json!({"text": "hello"}),
    ] {
        let (result, _) = hear("aloud-unusable", true, "Hello", answer);
        assert_eq!(result.unwrap_err(), "No usable audio returned");
    }
}
