use super::*;
use crate::chat_store::ChatStore;

fn store(texts: &[&str]) -> (ChatStore, String) {
    let path = std::env::temp_dir().join(format!("chat-search-{}.json", uuid::Uuid::new_v4()));
    let mut store = ChatStore::new(path).unwrap();
    let thread = store.create_thread().unwrap().id;
    for text in texts {
        add(&mut store, &thread, ChatMessageRole::User, text);
    }
    (store, thread)
}

fn add(store: &mut ChatStore, thread: &str, role: ChatMessageRole, text: &str) {
    store
        .append_message(thread, role, text.into(), None, vec![], None)
        .unwrap();
}

fn query(text: &str) -> ChatSearch {
    ChatSearch {
        query: text.into(),
        from: None,
        until: None,
        identity: ChatSearchIdentity::Any,
        after: None,
    }
}

/// The found messages, with matched words in brackets.
fn found(store: &ChatStore, wanted: &ChatSearch) -> Vec<String> {
    search(store.threads(), wanted)
        .unwrap()
        .matches
        .iter()
        .map(|found| {
            found
                .snippet
                .iter()
                .map(|part| match part.matched {
                    true => format!("[{}]", part.text),
                    false => part.text.clone(),
                })
                .collect()
        })
        .collect()
}

#[test]
fn words_match_without_case_accents_or_german_spelling() {
    let (store, _) = store(&[
        "Die Straße ist über 3 km lang",
        "U\u{308}ber den Wolken",
        "ΟΔΟΣ και ﬁne",
        "日本語の検索",
        "Приве\u{301}т, мир",
    ]);
    for (wanted, expected) in [
        ("strasse", "Die [Straße] ist über 3 km lang"),
        ("STRASSE km", "Die [Straße] ist über 3 [km] lang"),
        ("uber wolken", "[U\u{308}ber] den [Wolken]"),
        ("οδος", "[ΟΔΟΣ] και ﬁne"),
        ("fine", "ΟΔΟΣ και [ﬁne]"),
        ("検索", "日本語の[検索]"),
        ("привет", "[Приве\u{301}т], мир"),
        ("\"ist über\"", "Die Straße [ist über] 3 km lang"),
    ] {
        assert_eq!(found(&store, &query(wanted)), [expected], "{wanted}");
    }
    assert_eq!(found(&store, &query("Über")).len(), 2);
    for nothing in ["", "  ", "\"", "strasse wolken", "\"über ist\""] {
        assert!(found(&store, &query(nothing)).is_empty(), "{nothing}");
    }
    assert!(search(store.threads(), &query(&"a".repeat(201))).is_err());
}

#[test]
fn a_snippet_shows_the_surroundings_of_the_match() {
    let long = format!(
        "{} the needle\nis here {}",
        "before ".repeat(50),
        "after ".repeat(50)
    );
    let (store, _) = store(&[&long]);
    let snippet = &found(&store, &query("needle"))[0];
    assert!(snippet.starts_with("…before "), "{snippet}");
    assert!(snippet.contains("the [needle]\nis here after"), "{snippet}");
    assert!(snippet.ends_with('…'), "{snippet}");
    assert!(snippet.chars().count() < 170);
}

#[test]
fn only_messages_of_people_and_assistants_are_found_and_deleted_chats_are_gone() {
    let (mut store, thread) = store(&["apple one"]);
    add(&mut store, &thread, ChatMessageRole::Assistant, "apple two");
    add(
        &mut store,
        &thread,
        ChatMessageRole::ToolStatus,
        "apple tool",
    );
    add(&mut store, &thread, ChatMessageRole::System, "apple system");
    assert_eq!(
        found(&store, &query("apple")),
        ["[apple] two", "[apple] one"]
    );
    store.delete_thread(&thread).unwrap();
    assert!(found(&store, &query("apple")).is_empty());
}

#[test]
fn a_search_can_be_limited_to_an_identity_and_a_time() {
    let (mut store, first) = store(&["apple of Chat"]);
    let second = store.create_thread().unwrap().id;
    store
        .bind_identity(&second, Some("identity.work".into()))
        .unwrap();
    add(&mut store, &second, ChatMessageRole::User, "apple of work");
    let with = |identity| ChatSearch {
        identity,
        ..query("apple")
    };
    assert_eq!(
        found(&store, &with(ChatSearchIdentity::None)),
        ["[apple] of Chat"]
    );
    let only = |id: &str| {
        with(ChatSearchIdentity::Only {
            identity_id: id.into(),
        })
    };
    assert_eq!(found(&store, &only("identity.work")), ["[apple] of work"]);
    assert!(found(&store, &only("identity.other")).is_empty());

    let sent = store.get_thread(&first).unwrap().messages()[0]
        .created_at
        .parse::<DateTime<Utc>>()
        .unwrap();
    let between = |from, until| ChatSearch {
        from,
        until,
        identity: ChatSearchIdentity::None,
        ..query("apple")
    };
    assert_eq!(found(&store, &between(Some(sent), None)).len(), 1);
    assert!(found(&store, &between(None, Some(sent))).is_empty());
}

#[test]
fn pages_continue_where_the_last_one_ended() {
    let texts: Vec<String> = (0..45).map(|index| format!("apple {index}")).collect();
    let (mut store, thread) = store(&texts.iter().map(String::as_str).collect::<Vec<_>>());
    let mut wanted = query("apple");
    let mut seen = Vec::new();
    loop {
        let page = search(store.threads(), &wanted).unwrap();
        assert!(page.matches.len() <= PAGE);
        seen.extend(page.matches.iter().map(|found| found.position.clone()));
        // A message written meanwhile moves nothing.
        add(&mut store, &thread, ChatMessageRole::User, "apple new");
        match page.next {
            Some(next) => wanted.after = Some(next),
            None => break,
        }
    }
    assert_eq!(seen.len(), 45);
    assert!(seen.is_sorted_by(|left, right| left > right));
}

#[test]
#[ignore = "measures time; run it in a release build"]
fn a_large_history_is_searched_quickly() {
    let text = "Eine längere Antwort über Straßen und Brücken in der Stadt. ".repeat(20);
    let (store, _) = store(&[&text]);
    let mut thread = store.threads()[0].clone();
    let message = thread.stored_messages()[0].clone();
    thread.set_messages_for_test(vec![message; 50_000]);
    let started = std::time::Instant::now();
    search(&[thread], &query("nichtvorhanden")).unwrap();
    println!(
        "{} MB in {:?}",
        text.len() * 50_000 / 1_000_000,
        started.elapsed()
    );
}
