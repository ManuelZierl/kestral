use super::*;
use crate::chat_store::{ChatMessageRole, ChatMessageStatus};

/// A PNG header; nothing here decodes pixels.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0]);
    bytes
}

fn part(offset_bytes: usize, total_bytes: usize, content: &[u8]) -> ChatImagePart {
    ChatImagePart {
        name: "photo.png".into(),
        offset_bytes,
        total_bytes,
        content_base64: STANDARD.encode(content),
    }
}

fn attachment(name: &str, byte_length: u64) -> ChatAttachment {
    ChatAttachment::Image {
        sha256: crate::stored_files::sha256(name.as_bytes()),
        name: name.into(),
        mime_type: "image/png".into(),
        byte_length,
        width: 1,
        height: 1,
    }
}

fn message(attachments: Vec<ChatAttachment>) -> ChatMessage {
    ChatMessage {
        message_id: "message".into(),
        role: ChatMessageRole::User,
        text: "look".into(),
        reasoning: None,
        run_id: None,
        artifact_ids: vec![],
        attachments,
        imported: None,
        status: Some(ChatMessageStatus::Completed),
        created_at: "2026-08-02T10:00:00Z".into(),
        client_request_id: None,
        completed_at: None,
    }
}

#[test]
fn an_image_is_complete_only_when_all_parts_arrived_in_order() {
    let uploads = ImageUploads::default();
    let now = Instant::now();
    let append = |thread: &str, part: &ChatImagePart, now| uploads.append(thread, "up", part, now);

    assert_eq!(append("t", &part(0, 6, b"abc"), now).unwrap(), (3, None));
    assert_eq!(
        append("t", &part(3, 6, b"def"), now).unwrap(),
        (6, Some(b"abcdef".to_vec()))
    );
    // Finished uploads are forgotten.
    assert!(append("t", &part(3, 6, b"def"), now).is_err());

    // A gap, too much data, another chat and a pause of ten minutes all end it.
    for (thread, second, later) in [
        ("t", part(4, 6, b"ef"), now),
        ("t", part(3, 6, b"defg"), now),
        ("other", part(3, 6, b"def"), now),
        ("t", part(3, 6, b"def"), now + KEPT_FOR),
    ] {
        append("t", &part(0, 6, b"abc"), now).unwrap();
        assert!(append(thread, &second, later).is_err());
        uploads.discard("up");
    }

    append("t", &part(0, 6, b"abc"), now).unwrap();
    uploads.discard("up");
    assert!(append("t", &part(3, 6, b"def"), now).is_err());
}

#[test]
fn uploads_are_bounded() {
    let uploads = ImageUploads::default();
    let now = Instant::now();
    let too_large = part(0, MAX_IMAGE_BYTES + 1, b"a");
    assert!(uploads
        .append("t", "up", &too_large, now)
        .unwrap_err()
        .contains("too large"));
    let large_part = part(0, MAX_PART_BYTES + 1, &vec![0; MAX_PART_BYTES + 1]);
    assert!(uploads.append("t", "up", &large_part, now).is_err());
    assert!(uploads.append("t", "up", &part(0, 0, b""), now).is_err());
    for index in 0..MAX_UPLOADS {
        uploads
            .append("t", &format!("up-{index}"), &part(0, 6, b"abc"), now)
            .unwrap();
    }
    assert!(uploads.append("t", "more", &part(0, 6, b"a"), now).is_err());
}

#[test]
fn an_image_is_described_by_its_content() {
    assert_eq!(inspect(&png(40, 30)).unwrap(), ("image/png", 40, 30));
    let gif = b"GIF89a\x02\0\x03\0\0\0\0";
    assert_eq!(inspect(gif).unwrap(), ("image/gif", 2, 3));
    for other in [
        &b"<svg xmlns='http://www.w3.org/2000/svg'/>"[..],
        b"%PDF-1.7",
        b"BM000000000000000000000000000000",
        b"",
    ] {
        assert!(inspect(other).unwrap_err().contains("accepts PNG"));
    }
    assert!(inspect(&png(9_000, 10))
        .unwrap_err()
        .contains("8000 pixels"));
    assert!(inspect(&png(0, 10)).unwrap_err().contains("damaged"));
    assert!(inspect(&png(1, 1)[..10]).is_err());
}

#[test]
fn a_draft_holds_each_image_once_and_has_limits() {
    let mut draft = vec![];
    add_to_draft(&mut draft, attachment("a", 1)).unwrap();
    add_to_draft(&mut draft, attachment("a", 1)).unwrap();
    assert_eq!(draft.len(), 1);
    assert!(add_to_draft(&mut draft.clone(), attachment("b", MAX_REQUEST_IMAGE_BYTES)).is_err());
    for index in 1..MAX_MESSAGE_IMAGES {
        add_to_draft(&mut draft, attachment(&index.to_string(), 1)).unwrap();
    }
    assert!(add_to_draft(&mut draft, attachment("one more", 1)).is_err());
}

#[test]
fn the_newest_images_stay_in_the_request() {
    let half = MAX_REQUEST_IMAGE_BYTES / 2;
    let transcript = [
        message(vec![attachment("old", 1)]),
        message(vec![attachment("big", half + 1)]),
        message(vec![]),
        message(vec![attachment("a", 1), attachment("b", 1)]),
    ];
    assert_eq!(within_budget(&transcript, &[]), [1, 1, 0, 2]);
    // The new message comes first. What no longer fits, and everything older,
    // is announced to the model instead.
    let current = [attachment("current", half)];
    assert_eq!(within_budget(&transcript, &current), [0, 0, 0, 2]);

    let history = crate::chat_app::conversation_history(&transcript, &current);
    assert!(history[1].message.images.is_empty());
    assert!(history[1].message.content.contains("no longer sent: big"));
    assert_eq!(history[3].message.images.len(), 2);
    assert!(history[3].message.images[0].data.starts_with(REFERENCE));
}

#[test]
fn a_request_reads_only_its_own_images() {
    let root = std::env::temp_dir().join(format!("chat-images-{}", uuid::Uuid::new_v4()));
    let files = StoredFiles::new(&root);
    let keep = |bytes: &[u8]| files.keep(bytes, |sha256| Ok(sha256.to_string())).unwrap();
    let (own, foreign) = (keep(b"own"), keep(b"foreign"));
    let with = |sha256: &str| {
        vec![LlmChatMessage {
            images: vec![ChatImage {
                mime_type: "image/png".into(),
                data: format!("{REFERENCE}{sha256}"),
            }],
            ..LlmChatMessage::user("look")
        }]
    };
    let source = ImageSource::new(files.clone(), &with(&own));

    let mut request = with(&own);
    source.resolve(&mut request).unwrap();
    assert_eq!(request[0].images[0].data, STANDARD.encode(b"own"));
    // An agent engine cannot name an image of another chat.
    assert!(source.resolve(&mut with(&foreign)).is_err());
    assert!(require_no_references(&with(&own)).is_err());
    assert!(require_no_references(&request).is_ok());

    files.collect(|| Ok(BTreeSet::new())).unwrap();
    let mut request = with(&own);
    source.resolve(&mut request).unwrap();
    assert!(request[0].images.is_empty());
    assert!(request[0].content.contains("no longer stored"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn image_failures_of_an_agent_engine_are_explained() {
    assert!(agent_failure("agent worker cannot read images")
        .unwrap()
        .contains("agent engine"));
    let model = "agent failed: LLM request failed: provider_images_unsupported: model x";
    assert_eq!(agent_failure(model), Some(MODEL_WITHOUT_IMAGES_SENTENCE));
    assert_eq!(agent_failure("LLM request failed: provider_auth: x"), None);
}
