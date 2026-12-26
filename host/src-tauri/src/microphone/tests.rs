use super::*;

fn shell() -> Url {
    Url::parse("tauri://localhost").unwrap()
}

#[test]
fn one_press_admits_exactly_one_request() {
    let gate = MicrophoneGate::default();
    let now = Instant::now();
    assert!(!gate.admit(&shell(), "tauri://localhost/", now));
    gate.arm(now);
    assert!(gate.admit(&shell(), "tauri://localhost/", now));
    assert!(!gate.admit(&shell(), "tauri://localhost/", now));
}

#[test]
fn an_unused_press_expires() {
    let gate = MicrophoneGate::default();
    let now = Instant::now();
    gate.arm(now);
    assert!(!gate.admit(&shell(), "tauri://localhost/", now + ARMED_FOR));
}

#[test]
fn only_the_shell_origin_is_admitted_and_others_do_not_spend_the_press() {
    let gate = MicrophoneGate::default();
    let now = Instant::now();
    gate.arm(now);
    for other in [
        "",
        "null",
        "about:srcdoc",
        "http://127.0.0.1:4311/surface",
        "http://localhost/",
        "tauri://other/",
    ] {
        assert!(!gate.admit(&shell(), other, now), "{other}");
    }
    assert!(gate.admit(&shell(), "tauri://localhost/index.html", now));

    let dev = Url::parse("http://localhost:1420").unwrap();
    gate.arm(now);
    assert!(!gate.admit(&dev, "http://localhost:1421/", now));
    assert!(gate.admit(&dev, "http://localhost:1420/", now));
}
