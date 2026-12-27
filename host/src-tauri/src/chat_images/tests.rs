use super::*;
use crate::chat_store::ChatStore;
use crate::held_files::FilePart;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nscreenshot";
const JPEG: &[u8] = b"\xff\xd8\xffphoto";

fn directory(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("chat-images-{label}-{}", uuid::Uuid::new_v4()))
}

fn upload(uploads: &ImageUploads, request: &str, index: usize, bytes: &[u8]) -> ChatImageRef {
    let status = uploads
        .append(
            &(request.into(), index),
            &FilePart {
                offset_bytes: 0,
                total_bytes: bytes.len(),
                content_base64: STANDARD.encode(bytes),
            },
        )
        .unwrap();
    ChatImageRef {
        sha256: status.sha256.unwrap(),
        name: format!("image {index}"),
    }
}

/// A chat store with one chat, in a directory of its own.
fn chat(label: &str) -> (PathBuf, ChatStore, String) {
    let path = directory(label).join("chat-threads.json");
    let mut store = ChatStore::new(path.clone()).unwrap();
    let thread = store.create_thread().unwrap().id;
    (path, store, thread)
}

fn send(store: &mut ChatStore, thread: &str, request: &str, bytes: &[u8]) -> String {
    let uploads = image_uploads();
    let image = upload(&uploads, request, 0, bytes);
    let images = store
        .image_files()
        .resolve(&uploads, request, std::slice::from_ref(&image))
        .unwrap();
    store
        .append_user_message(thread, "Look".into(), request.into(), &images)
        .unwrap();
    image.sha256
}

#[test]
fn a_sent_image_survives_a_restart_and_can_be_sent_again_without_an_upload() {
    let (path, mut store, thread) = chat("restart");
    let sha256 = send(&mut store, &thread, "request-1", PNG);
    drop(store);

    let store = ChatStore::new(path.clone()).unwrap();
    let message = store.get_thread(&thread).unwrap().messages().remove(0);
    assert_eq!(
        message.images,
        [ChatImage {
            sha256: sha256.clone(),
            media_type: ChatImageType::Png,
            name: "image 0".into(),
        }]
    );
    let again = ChatImageRef {
        sha256: sha256.clone(),
        name: "image 0".into(),
    };
    let images = store
        .image_files()
        .resolve(&image_uploads(), "request-2", std::slice::from_ref(&again))
        .unwrap();
    assert_eq!(*images[0].bytes, PNG);
    let shown = serde_json::to_value(store.image_files().content(&sha256).unwrap()).unwrap();
    assert_eq!(shown["media_type"], "image/png");
    assert_eq!(shown["content_base64"], STANDARD.encode(PNG));

    // The same request with another image is another message.
    assert!(store
        .request_state(&thread, "request-1", "Look", &[again])
        .is_ok());
    assert!(store
        .request_state(&thread, "request-1", "Look", &[])
        .is_err());
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn an_image_goes_with_the_last_chat_that_shows_it() {
    let (path, mut store, first) = chat("delete");
    let second = store.create_thread().unwrap().id;
    let shared = send(&mut store, &first, "request-1", PNG);
    send(&mut store, &second, "request-2", PNG);
    let own = send(&mut store, &first, "request-3", JPEG);

    store.delete_thread(&first).unwrap();
    assert!(store.image_files().content(&shared).is_ok());
    assert!(store.image_files().content(&own).is_err());
    store.delete_thread(&second).unwrap();
    assert!(store.image_files().content(&shared).is_err());
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn images_stay_while_the_stored_chats_are_missing() {
    let (path, mut store, thread) = chat("missing");
    let sha256 = send(&mut store, &thread, "request-1", PNG);
    drop(store);
    let aside = path.with_extension("aside");
    std::fs::rename(&path, &aside).unwrap();
    assert!(ChatStore::new(path.clone())
        .unwrap()
        .list_threads()
        .is_empty());
    std::fs::rename(&aside, &path).unwrap();

    let store = ChatStore::new(path).unwrap();
    assert!(store.image_files().content(&sha256).is_ok());
}

#[test]
fn a_chat_without_images_is_stored_as_before() {
    let (path, mut store, thread) = chat("plain");
    store
        .append_user_message(&thread, "Hello".into(), "request-1".into(), &[])
        .unwrap();
    assert!(!std::fs::read_to_string(&path).unwrap().contains("images"));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn only_intact_images_under_their_own_name_are_accepted() {
    let files = ChatImageFiles::new(directory("refused"));
    let resolve = |bytes: &[u8]| {
        let uploads = image_uploads();
        let image = upload(&uploads, "request", 0, bytes);
        let result = files.resolve(&uploads, "request", &[image]);
        // Nothing waits in memory after the send, whatever became of it.
        assert!(uploads.find(&sha256(bytes), |_| true).is_none());
        result
    };
    assert!(resolve(JPEG).is_ok());
    let error = resolve(b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap_err();
    assert!(error.contains("Only PNG and JPEG"), "{error}");

    let not_uploaded = ChatImageRef {
        sha256: "../chat-threads.json".into(),
        name: "image".into(),
    };
    let error = files
        .resolve(&image_uploads(), "request", &[not_uploaded])
        .unwrap_err();
    assert!(error.contains("SHA-256"), "{error}");

    let image = resolve(PNG).unwrap().remove(0);
    files.store(&image).unwrap();
    std::fs::write(files.path(&image.image.sha256).unwrap(), b"changed").unwrap();
    assert!(files.load(&image.image).unwrap_err().contains("damaged"));
    std::fs::remove_dir_all(&files.0).unwrap();
}

#[test]
fn an_upload_serves_only_its_own_send_and_a_message_holds_four_images() {
    let files = ChatImageFiles::new(directory("limits"));
    let uploads = image_uploads();
    let image = upload(&uploads, "one", 0, PNG);
    assert!(files
        .resolve(&uploads, "two", std::slice::from_ref(&image))
        .is_err());
    let five = (0..5)
        .map(|index| upload(&uploads, "one", index, PNG))
        .collect::<Vec<_>>();
    assert!(files
        .resolve(&uploads, "one", &five)
        .unwrap_err()
        .contains("at most 4 images"));
    let too_large = FilePart {
        offset_bytes: 0,
        total_bytes: MAX_IMAGE_BYTES + 1,
        content_base64: STANDARD.encode(PNG),
    };
    assert!(uploads.append(&("one".into(), 0), &too_large).is_err());
}
