use super::*;
use serde_json::json;

fn input(value: serde_json::Value) -> JsonObject {
    value.as_object().expect("object input").clone()
}

fn capability(provider: &str, name: &str) -> CapabilityRef {
    CapabilityRef {
        provider: app_host_kernel::ids::AppId::new(provider),
        capability: app_host_kernel::ids::CapabilityName::new(name),
    }
}

#[test]
fn a_file_write_is_stated_with_its_target_and_text() {
    let directory =
        std::env::temp_dir().join(format!("host-approval-facts-{}", uuid::Uuid::new_v4()));
    let folder = directory.join("notes");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("today.md"), "old").unwrap();
    let mut registry = FileResourceRegistryService::new(directory.join("resources.json")).unwrap();
    let resource = registry.register_resource(&folder).unwrap();
    let files = Arc::new(Mutex::new(registry));
    let sources = ApprovalSources::default();
    sources.attach(files);
    let write = |relative_path: &str| {
        sources
            .describe(
                &capability("com.ma-zierl.host.file-broker", "file.create-or-replace"),
                &input(json!({
                    "resource_id": resource.resource.resource_id.as_str(),
                    "relative_path": relative_path,
                    "content_base64": STANDARD.encode("new text"),
                })),
            )
            .file_write
            .expect("a brokered write is described")
    };

    let replaced = write("today.md");
    assert_eq!(
        replaced.resource_name.as_ref(),
        Some(&resource.resource.display_name)
    );
    assert_eq!(replaced.replaces_existing, Some(true));
    assert_eq!(replaced.text.as_deref(), Some("new text"));
    assert_eq!(write("tomorrow.md").replaces_existing, Some(false));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_file_read_is_stated_with_its_name_and_whole_size() {
    let directory =
        std::env::temp_dir().join(format!("host-approval-facts-{}", uuid::Uuid::new_v4()));
    let folder = directory.join("papers");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("report.pdf"), vec![0u8; 3000]).unwrap();
    let mut registry = FileResourceRegistryService::new(directory.join("resources.json")).unwrap();
    let resource = registry.register_resource(&folder).unwrap().resource;
    let sources = ApprovalSources::default();
    sources.attach(Arc::new(Mutex::new(registry)));
    let read = |value| {
        sources
            .describe(
                &capability("com.ma-zierl.host.file-broker", "file.read"),
                &input(value),
            )
            .file_read
    };

    assert_eq!(
        read(
            json!({"resource_id": resource.resource_id, "relative_path": "report.pdf", "limit_bytes": 5000})
        ),
        Some(FileReadFacts {
            resource_name: "papers".into(),
            relative_path: "report.pdf".into(),
            total_bytes: Some(3000),
            limit_bytes: 5000,
        })
    );
    let unknown = read(json!({"resource_id": resource.resource_id, "relative_path": "none.pdf"}));
    assert_eq!(unknown.unwrap().total_bytes, None);
    assert_eq!(read(json!({"resource_id": "made-up"})), None);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn binary_input_is_stated_by_type_and_size() {
    let facts = ApprovalSources::default().describe(
        &capability("com.example.voice", "speech.transcribe"),
        &input(json!({"audio_base64": STANDARD.encode([0u8; 900]), "mime_type": "audio/webm"})),
    );

    assert_eq!(
        facts.binary,
        vec![BinaryFacts {
            field: "audio_base64".into(),
            media_type: Some("audio/webm".into()),
            bytes: 900,
        }]
    );
    let text = ApprovalSources::default().describe(
        &capability("com.example.notes", "note.create"),
        &input(json!({"body": "Meeting"})),
    );
    assert_eq!(text, ApprovalFacts::default());
}

#[test]
fn a_model_request_is_summarised_instead_of_its_instructions() {
    let facts = ApprovalSources::default().describe(
        &capability("com.example.engine", "agent.run"),
        &input(json!({
            "profile": "llm-provider/local",
            "system_prompt": "x".repeat(900),
            "messages": [
                {"role": "user", "content": "Earlier"},
                {"role": "assistant", "content": "Reply"},
                {"role": "user", "content": "What is due today?"},
            ],
        })),
    );

    assert_eq!(
        facts.model_request,
        Some(ModelRequestFacts {
            message: Some("What is due today?".into()),
            message_truncated: false,
            earlier_messages: 2,
            instruction_chars: 900,
            other_fields: vec!["profile".into()],
        })
    );
}

#[test]
fn a_write_whose_target_cannot_be_looked_up_is_still_described_as_one() {
    let facts = ApprovalSources::default().describe(
        &capability("com.ma-zierl.host.file-broker", "file.create-or-replace"),
        &input(json!({
            "resource_id": "resource-gone",
            "relative_path": "today.md",
            "content_base64": STANDARD.encode("new text"),
        })),
    );

    let write = facts.file_write.expect("still a file write");
    assert_eq!((write.resource_name, write.replaces_existing), (None, None));
    assert_eq!(write.text.as_deref(), Some("new text"));
}

#[test]
fn a_size_summary_leaves_the_other_fields_readable() {
    let audio = STANDARD.encode([0u8; 9_000]);
    let facts = ApprovalSources::default().describe(
        &capability("com.example.documents", "document.import"),
        &input(json!({"files": [{"data_base64": audio, "name": "salaries.pdf"}], "bank": "work"})),
    );

    assert_eq!(facts.binary.len(), 1);
    let outline = facts.outline.expect("binary input has an outline");
    assert!(!outline.truncated);
    assert!(outline.text.contains("(9000 bytes of binary data)"));
    assert!(outline.text.contains("salaries.pdf") && outline.text.contains("work"));
    assert!(!outline.text.contains("AAAA"));
}
