use super::*;

/// `sizes` are tokens without the fixed part of a message.
fn earlier(sizes: &[usize], pinned: &[&str], summary_through: Option<&str>) -> Earlier {
    let turns = sizes
        .iter()
        .enumerate()
        .map(|(index, size)| HistoryTurn {
            index,
            message: LlmChatMessage::user("abcd".repeat(*size)),
        })
        .collect();
    let summary = summary_through.map(|id| ChatHistorySummary {
        text: "abcd".repeat(100),
        through_message_id: id.into(),
        messages: 0,
        model: "m".into(),
        run_id: "r".into(),
        created_at: String::new(),
    });
    let pinned: Vec<String> = pinned.iter().map(|id| id.to_string()).collect();
    Earlier::new(turns, &pinned, summary.as_ref(), |id| id.parse().ok())
}

#[test]
fn everything_goes_along_while_it_fits() {
    let earlier = earlier(&[95; 10], &["0"], Some("4"));
    let fitted = earlier.fit(1_000);
    assert_eq!((fitted.first, fitted.left_out), (0, 0));
    let messages = earlier.messages(&fitted, 1_000);
    assert_eq!(messages.len(), 10);
    assert!(!messages[0].content.contains("Note from the host"));
}

#[test]
fn the_newest_messages_fill_the_room_and_a_note_says_so() {
    let earlier = earlier(&[95; 20], &[], None);
    let fitted = earlier.fit(1_000);
    assert_eq!((fitted.first, fitted.left_out), (12, 12));
    let messages = earlier.messages(&fitted, 1_000);
    assert_eq!(messages.len(), 9);
    assert!(messages[0].content.contains("not included word for word"));
    assert!(messages.iter().map(message_tokens).sum::<usize>() <= 1_000);
}

#[test]
fn pinned_messages_stay_but_cannot_crowd_out_the_newest() {
    let short = earlier(&[95; 20], &["0", "15"], None);
    let fitted = short.fit(1_000);
    // The newer pinned message is sent anyway.
    assert_eq!(fitted.pinned, [0]);
    assert_eq!(fitted.left_out, fitted.first - 1);
    assert!(short.messages(&fitted, 1_000)[0]
        .content
        .contains("User: abcd"));

    let many = earlier(&[95; 20], &["0", "1", "2", "3", "4", "5"], None).fit(1_000);
    assert_eq!(many.pinned, [4, 5]);
    assert!(many.first < 15);
}

#[test]
fn a_summary_stands_for_what_it_covers_only() {
    let covered = earlier(&[95; 20], &[], Some("14")).fit(1_000);
    assert_eq!((covered.first, covered.left_out), (12, 0));
    let behind = earlier(&[95; 20], &[], Some("5"));
    let fitted = behind.fit(1_000);
    assert_eq!((fitted.first, fitted.left_out), (12, 6));
    // The next part leaves room, so that not every message extends it.
    assert_eq!(behind.next_for_summary(1_000, 10_000), Some(6..18));
    assert_eq!(behind.next_for_summary(1_000, 250), Some(6..8));
    assert_eq!(behind.next_for_summary(1_000, 10), Some(6..7));
    assert_eq!(behind.next_for_summary(10_000, 250), None);
    // One whose last message is gone covers nothing.
    let lost = earlier(&[95; 20], &[], Some("gone"));
    assert_eq!(lost.fit(1_000).left_out, 12);
}

#[test]
fn one_oversized_message_is_shortened() {
    let earlier = earlier(&[5_000], &[], None);
    let fitted = earlier.fit(1_000);
    assert_eq!((fitted.first, fitted.left_out), (0, 0));
    let messages = earlier.messages(&fitted, 1_000);
    assert!(messages[0].content.ends_with(CUT_MARK));
    assert!((950..=1_010).contains(&message_tokens(&messages[0])));
    assert!(Earlier::new(vec![], &[], None, |_| None)
        .messages(&Earlier::new(vec![], &[], None, |_| None).fit(0), 0)
        .is_empty());
}

#[test]
fn the_beginning_of_a_request_stays_the_same_for_several_messages() {
    let starts: Vec<usize> = (100..116)
        .map(|count| earlier(&vec![40; count], &[], None).fit(1_000).first)
        .collect();
    let mut different = starts.clone();
    different.dedup();
    assert!(different.len() <= 5, "{starts:?}");
}
