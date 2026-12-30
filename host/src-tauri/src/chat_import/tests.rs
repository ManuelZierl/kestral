use std::path::PathBuf;

use serde_json::{json, Value};

use super::*;
use crate::tests::{build_test_host, startup_test_dir};
use crate::Host;

struct Setup {
    path: PathBuf,
    host: Arc<Host>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn setup(label: &str) -> Setup {
    let path = startup_test_dir(label);
    let host = build_test_host(path.clone()).unwrap();
    Setup { path, host }
}

impl Setup {
    fn import(&self, import_id: &str, chats: &Value) -> Result<ChatImportResult, String> {
        self.send(import_id, chats)?;
        self.finish(import_id, None)
    }

    /// Sends the text in parts of a few characters.
    fn send(&self, import_id: &str, chats: &Value) -> Result<(), String> {
        let text: Vec<char> = chats.to_string().chars().collect();
        for (index, part) in text.chunks(100).enumerate() {
            self.part(import_id, index, &part.iter().collect::<String>())?;
        }
        Ok(())
    }

    fn part(&self, import_id: &str, index: usize, text: &str) -> Result<(), String> {
        self.host.chat.chat_imports.append(
            ChatImportPart {
                import_id: import_id.into(),
                index,
                text: text.into(),
            },
            Instant::now(),
        )
    }

    fn finish(&self, import_id: &str, identity: Option<&str>) -> Result<ChatImportResult, String> {
        tauri::async_runtime::block_on(finish(
            &self.host.chat,
            ChatImportRequest {
                import_id: import_id.into(),
                source: ChatImportSource::Chatgpt,
                file_name: "export.zip".into(),
                identity_id: identity.map(str::to_string),
            },
        ))
    }

    fn undo(&self, import_id: &str) -> ChatImportUndone {
        tauri::async_runtime::block_on(undo(&self.host.chat, import_id.into())).unwrap()
    }

    fn threads(&self) -> Vec<ChatThread> {
        self.host.chat.store().unwrap().threads().to_vec()
    }
}

fn chat(id: &str, texts: &[&str]) -> Value {
    let messages: Vec<Value> = texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            json!({
                "source_id": format!("{id}-{index}"),
                "role": if index % 2 == 0 { "user" } else { "assistant" },
                "created_at": format!("2024-03-04T10:0{index}:00Z"),
                "text": text,
                "attachments": if index == 0 { vec!["plan.pdf"] } else { vec![] },
            })
        })
        .collect();
    json!({
        "source_id": id,
        "title": format!("Über {id}"),
        "created_at": "2024-03-04T10:00:00Z",
        "updated_at": "2024-03-05T10:00:00Z",
        "omitted": { "other_versions": 2, "tool_steps": 1, "other": 0 },
        "messages": messages,
    })
}

#[test]
fn imported_chats_are_ordinary_threads_that_survive_a_restart() {
    let setup = setup("chat-import");
    let result = setup.import(
        "i1",
        &json!([chat("a", &["Frage 😀", "Antwort"]), chat("b", &["Hi"])]),
    );
    assert_eq!(
        result.unwrap(),
        ChatImportResult {
            added: 2,
            already_there: 0
        }
    );
    let reopened = ChatStore::new(setup.host.paths.chat_store_path().into()).unwrap();
    let thread = &reopened.threads()[0];
    assert_eq!(thread.title, "Über a");
    assert_eq!(thread.updated_at, "2024-03-05T10:00:00+00:00");
    let origin = thread.imported.as_ref().unwrap();
    assert_eq!((origin.source_id.as_str(), origin.message_count), ("a", 2));
    assert_eq!(origin.omitted.other_versions, 2);
    let messages = thread.messages();
    assert_eq!(messages[0].text, "Frage 😀");
    assert_eq!(messages[1].created_at, "2024-03-04T10:01:00+00:00");
    assert!(messages.iter().all(|message| message.run_id.is_none()));

    // The model gets the words, and learns that the file is missing.
    let history = chat_app::conversation_history(&messages, &[]);
    assert_eq!(
        history[0].message.content,
        "Frage 😀\n\n[Files that are no longer available: plan.pdf]"
    );
    assert_eq!(history[1].message.content, "Antwort");
}

#[test]
fn the_same_chat_is_added_once_and_a_changed_one_beside_it() {
    let setup = setup("chat-import-twice");
    setup
        .import("i1", &json!([chat("a", &["One", "Two"])]))
        .unwrap();
    // Also when the export repeats a chat.
    let again = json!([
        chat("a", &["One", "Two"]),
        chat("b", &["New"]),
        chat("b", &["New"])
    ]);
    assert_eq!(
        setup.import("i2", &again).unwrap(),
        ChatImportResult {
            added: 1,
            already_there: 2
        }
    );
    setup
        .import("i3", &json!([chat("a", &["One", "Two", "Three"])]))
        .unwrap();
    assert_eq!(setup.threads().len(), 3);
    let imports = list(&setup.host.chat.store().unwrap());
    assert_eq!(imports.len(), 3);
    assert_eq!(imports[0].import_id, "i3");
    assert_eq!(imports[0].chats[0].message_count, 3);
}

#[test]
fn undoing_an_import_keeps_continued_chats_and_everything_else() {
    let setup = setup("chat-import-undo");
    let own = {
        let mut store = setup.host.chat.store().unwrap();
        let own = store.create_thread().unwrap().id;
        store
            .append_user_message(&own, "Mine".into(), "r0".into())
            .unwrap();
        own
    };
    setup
        .import("i1", &json!([chat("a", &["A"]), chat("b", &["B"])]))
        .unwrap();
    setup.import("i2", &json!([chat("c", &["C"])])).unwrap();
    let continued = setup.threads()[1].id.clone();
    setup
        .host
        .chat
        .store()
        .unwrap()
        .append_user_message(&continued, "More".into(), "r1".into())
        .unwrap();
    assert_eq!(
        setup.undo("i1"),
        ChatImportUndone {
            deleted: 1,
            kept: 1
        }
    );
    let left: Vec<_> = setup
        .threads()
        .into_iter()
        .map(|thread| thread.id)
        .collect();
    assert_eq!(left.len(), 3);
    assert_eq!(left[..2], [own, continued]);
    assert!(list(&setup.host.chat.store().unwrap())
        .iter()
        .any(|import| import.import_id == "i1" && import.chats[0].continued));
}

#[test]
fn a_repeated_part_and_a_repeated_finish_change_nothing() {
    let setup = setup("chat-import-retry");
    let text = json!([chat("a", &["One"])]).to_string();
    let (first, second) = text.split_at(50);
    setup.part("i1", 0, first).unwrap();
    setup.part("i1", 0, first).unwrap();
    setup.part("i1", 1, second).unwrap();
    setup.part("i1", 1, second).unwrap();
    let result = setup.finish("i1", None).unwrap();
    assert_eq!(setup.finish("i1", None).unwrap(), result);
    assert_eq!(setup.threads().len(), 1);

    setup.part("i2", 0, first).unwrap();
    assert_eq!(setup.part("i2", 2, second).unwrap_err(), INTERRUPTED);
    assert_eq!(setup.finish("i2", None).unwrap_err(), INTERRUPTED);
}

#[test]
fn a_wrong_chat_refuses_the_whole_import() {
    let setup = setup("chat-import-wrong");
    let with = |key: &str, value: Value| {
        let mut wrong = chat("b", &["B"]);
        wrong[key] = value;
        json!([chat("a", &["A"]), wrong])
    };
    let mut system = with("title", json!("System"));
    system[1]["messages"][0]["role"] = json!("system");
    for wrong in [
        with("messages", json!([])),
        with("title", json!(" ")),
        with("created_at", json!("yesterday")),
        with("identity_id", json!("identity.work")),
        system,
    ] {
        assert!(setup.import("i1", &wrong).is_err(), "{wrong}");
    }
    assert!(setup.threads().is_empty());
    setup.send("i2", &json!([chat("a", &["A"])])).unwrap();
    assert!(setup.finish("i2", Some("identity.missing")).is_err());
}
