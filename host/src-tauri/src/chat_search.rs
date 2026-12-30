//! Finds messages by their words. Every search reads the open profile's stored
//! threads, so there is no index that could keep deleted text or miss a change.
use std::cmp::Reverse;

use chrono::{DateTime, Utc};
use icu_normalizer::DecomposingNormalizerBorrowed;
use serde::{Deserialize, Serialize};

use crate::chat_store::{ChatMessage, ChatMessageRole, ChatThread};

const PAGE: usize = 20;
const MAX_QUERY_CHARS: usize = 200;
const SNIPPET_CHARS: usize = 160;
const CHARS_BEFORE_MATCH: usize = 40;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSearch {
    /// Every word has to occur in the message. Quotation marks keep words together.
    pub query: String,
    pub from: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub identity: ChatSearchIdentity,
    /// Where the previous page ended.
    pub after: Option<ChatSearchPosition>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ChatSearchIdentity {
    Any,
    /// Chats that act as Chat itself.
    None,
    Only {
        identity_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSearchPosition {
    pub created_at: String,
    pub message_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatSearchMatch {
    pub thread_id: String,
    pub role: ChatMessageRole,
    pub position: ChatSearchPosition,
    pub snippet: Vec<ChatSnippetPart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatSnippetPart {
    pub text: String,
    pub matched: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatSearchPage {
    /// Newest first.
    pub matches: Vec<ChatSearchMatch>,
    pub next: Option<ChatSearchPosition>,
}

pub fn search(threads: &[ChatThread], search: &ChatSearch) -> Result<ChatSearchPage, String> {
    if search.query.chars().count() > MAX_QUERY_CHARS {
        return Err(format!(
            "Search for at most {MAX_QUERY_CHARS} characters at a time."
        ));
    }
    let words = words(&search.query);
    if words.is_empty() {
        return Ok(ChatSearchPage {
            matches: Vec::new(),
            next: None,
        });
    }
    let mut messages: Vec<(&ChatThread, &ChatMessage)> = threads
        .iter()
        .filter(|thread| match &search.identity {
            ChatSearchIdentity::Any => true,
            ChatSearchIdentity::None => thread.identity_id.is_none(),
            ChatSearchIdentity::Only { identity_id } => {
                thread.identity_id.as_ref() == Some(identity_id)
            }
        })
        .flat_map(|thread| {
            thread
                .stored_messages()
                .iter()
                .map(move |message| (thread, message))
        })
        .filter(|(_, message)| {
            matches!(
                message.role,
                ChatMessageRole::User | ChatMessageRole::Assistant
            ) && is_within(message, search)
                && search
                    .after
                    .as_ref()
                    .is_none_or(|after| place(message) < (&after.created_at, &after.message_id))
        })
        .collect();
    messages.sort_unstable_by_key(|(_, message)| Reverse(place(message)));

    let mut matches: Vec<ChatSearchMatch> = messages
        .into_iter()
        .filter(|(_, message)| {
            let folded = fold(&message.text);
            words.iter().all(|word| folded.contains(word))
        })
        .take(PAGE + 1)
        .map(|(thread, message)| ChatSearchMatch {
            thread_id: thread.id.clone(),
            role: message.role.clone(),
            position: ChatSearchPosition {
                created_at: message.created_at.clone(),
                message_id: message.message_id.clone(),
            },
            snippet: snippet(&message.text, &words),
        })
        .collect();
    let more = matches.len() > PAGE;
    matches.truncate(PAGE);
    let next = matches
        .last()
        .filter(|_| more)
        .map(|last| last.position.clone());
    Ok(ChatSearchPage { matches, next })
}

fn place(message: &ChatMessage) -> (&String, &String) {
    (&message.created_at, &message.message_id)
}

fn is_within(message: &ChatMessage, search: &ChatSearch) -> bool {
    if search.from.is_none() && search.until.is_none() {
        return true;
    }
    DateTime::parse_from_rfc3339(&message.created_at).is_ok_and(|at| {
        search.from.is_none_or(|from| at >= from) && search.until.is_none_or(|until| at < until)
    })
}

fn words(query: &str) -> Vec<String> {
    let folded = fold(query);
    let mut words: Vec<String> = folded
        .split('"')
        .enumerate()
        .flat_map(|(index, part)| -> Vec<&str> {
            if index % 2 == 1 {
                vec![part.trim()]
            } else {
                part.split_whitespace().collect()
            }
        })
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect();
    words.sort_unstable_by_key(|word| Reverse(word.len()));
    words.dedup();
    words
}

/// Text as it is compared: without case, accents and typographic variants, so
/// `strasse` finds `Straße` and `uber` finds `Über`.
fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase().replace(['\n', '\t', '\r'], " ");
    }
    let mut folded = String::with_capacity(text.len());
    for character in text.chars() {
        fold_character(character, &mut folded);
    }
    folded
}

fn fold_character(character: char, folded: &mut String) {
    if character.is_ascii() {
        folded.push(if character.is_ascii_whitespace() {
            ' '
        } else {
            character.to_ascii_lowercase()
        });
        return;
    }
    const COMPATIBLE: DecomposingNormalizerBorrowed = DecomposingNormalizerBorrowed::new_nfkd();
    for part in COMPATIBLE.normalize_iter(std::iter::once(character)) {
        match part {
            '\u{300}'..='\u{36f}' | '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{fe0f}' => {}
            'ß' | 'ẞ' => folded.push_str("ss"),
            'ς' => folded.push('σ'),
            '„' | '“' | '”' | '«' | '»' => folded.push('"'),
            '‘' | '’' => folded.push('\''),
            part if part.is_whitespace() => folded.push(' '),
            part => folded.extend(part.to_lowercase()),
        }
    }
}

/// The surroundings of the longest word, with every word found there marked.
fn snippet(text: &str, words: &[String]) -> Vec<ChatSnippetPart> {
    // For each byte of the compared text, the character it came from.
    let characters: Vec<char> = text.chars().collect();
    let mut folded = String::with_capacity(text.len());
    let mut origins = Vec::with_capacity(text.len());
    for (index, character) in characters.iter().enumerate() {
        fold_character(*character, &mut folded);
        origins.resize(folded.len(), index);
    }
    let Some(first) = words.first().and_then(|word| folded.find(word)) else {
        return Vec::new();
    };
    let first = origins[first];
    let mut start = first.saturating_sub(CHARS_BEFORE_MATCH);
    if start > 0 {
        start = (start..first)
            .find(|index| characters[*index].is_whitespace())
            .map_or(start, |space| space + 1);
    }
    let end = (start + SNIPPET_CHARS).min(characters.len());
    let mut marked = vec![false; characters.len()];
    for word in words {
        for (at, _) in folded.match_indices(word.as_str()) {
            marked[origins[at]..=origins[at + word.len() - 1]].fill(true);
        }
    }
    // Marks that are written after their letter belong to it.
    for index in 1..characters.len() {
        if matches!(characters[index], '\u{300}'..='\u{36f}') {
            marked[index] = marked[index - 1];
        }
    }
    let mut parts: Vec<ChatSnippetPart> = Vec::new();
    let mut push = |character: char, matched: bool| match parts.last_mut() {
        Some(part) if part.matched == matched => part.text.push(character),
        _ => parts.push(ChatSnippetPart {
            text: character.into(),
            matched,
        }),
    };
    if start > 0 {
        push('…', false);
    }
    for index in start..end {
        push(characters[index], marked[index]);
    }
    if end < characters.len() {
        push('…', false);
    }
    parts
}

#[cfg(test)]
mod tests;
