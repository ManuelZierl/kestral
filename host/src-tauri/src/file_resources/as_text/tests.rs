use app_host_kernel::ids::{AppId, CapabilityName};

use super::*;

fn file(name: &str) -> CapabilityRef {
    CapabilityRef {
        provider: super::super::file_broker_app_id(),
        capability: CapabilityName::new(name),
    }
}

fn read(bytes: &[u8]) -> Value {
    let result = json!({"path": "a", "content_base64": STANDARD.encode(bytes)});
    tool_result(&file("file.read"), result)
}

#[test]
fn a_model_reads_text_files_as_text_and_others_as_bytes() {
    assert_eq!(
        read("Schlüssel 7319\n".as_bytes()),
        json!({"path": "a", "content_text": "Schlüssel 7319\n"})
    );
    // A range can start and end inside a character.
    let part = json!({
        "offset_bytes": 1, "end_of_file": false,
        "content_base64": STANDARD.encode(&"üaü".as_bytes()[1..4])
    });
    assert_eq!(
        tool_result(&file("file.read-range"), part)["content_text"],
        "a"
    );
    for binary in [&b"\x89PNG\r\n"[..], b"a\0b", b"caf\xE9 au lait"] {
        assert_eq!(read(binary)["content_base64"], STANDARD.encode(binary));
    }
    let long = read("ä".repeat(MAX_TEXT_CHARS + 1).as_bytes());
    assert_eq!(
        long["content_text"].as_str().unwrap().chars().count(),
        MAX_TEXT_CHARS
    );
    assert!(long["note"].as_str().unwrap().contains("48000 bytes"));

    let other = CapabilityRef {
        provider: AppId::new("other"),
        capability: CapabilityName::new("file.read"),
    };
    let result = json!({"content_base64": "YQ=="});
    assert_eq!(tool_result(&other, result.clone()), result);
}

#[test]
fn a_model_writes_text_and_the_capability_gets_its_bytes() {
    let capability = file(WRITE);
    let mut schema = super::super::capability_input_schema(WRITE);
    tool_schema(&capability, &mut schema);
    assert_eq!(schema["required"], json!(["resource_id", "content_text"]));
    assert!(schema["properties"].get(BYTES).is_none());

    let mut input = json!({"resource_id": "r", "content_text": "Grüße"});
    let input = input.as_object_mut().unwrap();
    tool_input(&capability, input);
    assert_eq!(
        *input,
        *json!({"resource_id": "r", "content_base64": STANDARD.encode("Grüße")})
            .as_object()
            .unwrap()
    );
}
