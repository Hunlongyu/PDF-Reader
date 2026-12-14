//! Optional chat history shares the active NSH profile with settings and bookmarks.
use super::{Revision, Turn, storage_mode};
use nsh_core::storage::{QUOTA, Storage};
use std::fmt::Write;

const PREFIX: &str = "reader.pro.history.v1.";
const FAILED: &str = "pro.history.failed";
const FULL: &str = "pro.history.full";
const MAX_TURNS: usize = 32;
const DOCUMENT: usize = 768 * 1024;
const HISTORY: usize = 3 * 1024 * 1024;
const RESERVE: usize = 512 * 1024;

// Always use the revision opened by the PDF worker. A new file could already
// occupy the same path when the last token of an answer arrives.
fn key(revision: Revision) -> String {
    let mut key = String::from(PREFIX);
    for byte in revision {
        write!(key, "{byte:02x}").unwrap();
    }
    key
}

fn is_entry(key: &str) -> bool {
    key.strip_prefix(PREFIX)
        .is_some_and(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn decode(raw: &str) -> Result<Vec<Turn>, &'static str> {
    if raw.len() > DOCUMENT {
        return Err(FULL);
    }
    let turns: Vec<Turn> = serde_json::from_str(raw).map_err(|_| FAILED)?;
    if turns.len() > MAX_TURNS {
        return Err(FAILED);
    }
    Ok(turns)
}

fn read(key: &str) -> Result<Vec<Turn>, &'static str> {
    Storage::get_item(key).map_or_else(|| Ok(Vec::new()), |raw| decode(&raw))
}

pub(super) fn load(revision: Revision) -> Result<Vec<Turn>, &'static str> {
    read(&key(revision))
}

// Only append to previously saved turns. A user enabling history halfway
// through a conversation must not persist earlier, private messages.
fn encode(previous: &[Turn], turn: &Turn) -> Result<String, &'static str> {
    let mut parts = Vec::new();
    let mut bytes = 2; // Array brackets.
    for item in std::iter::once(turn)
        .chain(previous.iter().rev())
        .take(MAX_TURNS)
    {
        let json = serde_json::to_string(item).map_err(|_| FAILED)?;
        bytes += json.len() + usize::from(!parts.is_empty());
        if bytes > DOCUMENT {
            break;
        }
        parts.push(json);
    }
    if parts.is_empty() {
        return Err(FULL);
    }
    parts.reverse();
    Ok(format!("[{}]", parts.join(",")))
}

// NSH counts UTF-8 bytes of all keys and values. Leave room for non-chat
// updates and never evict a different document to save a new answer.
fn fits(key: &str, bytes: usize, existing: impl Iterator<Item = (String, usize)>) -> bool {
    let mut total = key.len() + bytes;
    let mut history = total;
    for (other, size) in existing {
        if other == key {
            continue;
        }
        total += other.len() + size;
        if is_entry(&other) {
            history += other.len() + size;
        }
    }
    total <= QUOTA - RESERVE && history <= HISTORY
}

pub(super) fn append(revision: Revision, turn: &Turn) -> Result<(), &'static str> {
    let key = key(revision);
    let value = encode(&read(&key)?, turn)?;
    let entries = Storage::get_all_keys()
        .into_iter()
        .filter_map(|k| Storage::get_item(&k).map(|v| (k, v.len())));
    if !fits(&key, value.len(), entries) {
        return Err(FULL);
    }
    if !storage_mode::can_save() {
        return Err(FAILED);
    }
    Storage::set_item(key, value).map_err(|e| if e.bytes > QUOTA { FULL } else { FAILED })
}

fn remove(keys: impl Iterator<Item = String>) -> Result<(), &'static str> {
    if !storage_mode::can_save() {
        return Err(FAILED);
    }
    for key in keys {
        Storage::remove_item(&key);
    }
    Ok(())
}

fn saved_keys() -> impl Iterator<Item = String> {
    Storage::get_all_keys().into_iter().filter(|k| is_entry(k))
}

pub(super) fn clear(revision: Revision) -> Result<(), &'static str> {
    let key = key(revision);
    if Storage::get_item(&key).is_none() {
        return Ok(());
    }
    remove(std::iter::once(key))
}

pub(super) fn clear_all() -> Result<(), &'static str> {
    remove(saved_keys())
}

pub(super) fn has_saved() -> bool {
    saved_keys().next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(answer: String) -> Turn {
        Turn {
            question: "解读此页".into(),
            excerpt: None,
            answer,
            model: "test".into(),
            account: "session-only".into(),
        }
    }

    #[test]
    fn keys_separate_revisions_without_accepting_unrelated_settings() {
        let id = key([1; 32]);
        assert!(is_entry(&id));
        assert_ne!(key([2; 32]), id);
        assert!(!is_entry("reader.pro.instances"));
        assert!(!is_entry(PREFIX));
    }

    #[test]
    fn restore_keeps_complete_recent_turns_and_forgets_service_identity() {
        let previous: Vec<_> = (0..MAX_TURNS).map(|n| turn(n.to_string())).collect();
        let raw = encode(&previous, &turn("下一行\n\"引号\"".into())).unwrap();
        assert!(!raw.contains("session-only"));
        let turns = decode(&raw).unwrap();
        assert_eq!(turns.len(), MAX_TURNS);
        assert_eq!(turns[0].answer, "1");
        assert_eq!(turns.last().unwrap().answer, "下一行\n\"引号\"");
        assert!(turns.iter().all(|t| t.account.is_empty()));
        assert!(super::super::history(&turns, "session-only").is_empty());
        assert!(decode("{").is_err());
    }

    #[test]
    fn quota_preserves_other_documents_and_reserves_space_for_settings() {
        let a = format!("{PREFIX}{}", "a".repeat(64));
        let b = format!("{PREFIX}{}", "b".repeat(64));
        assert!(!is_entry("reader.pro.bookmarks.v1"));
        assert!(!is_entry(&format!("{PREFIX}enabled")));
        assert!(fits(&a, DOCUMENT, std::iter::once((a.clone(), DOCUMENT))));
        assert!(!fits(
            &a,
            DOCUMENT,
            std::iter::once((b, HISTORY - DOCUMENT))
        ));
        assert!(!fits(
            &a,
            10,
            std::iter::once(("x".into(), QUOTA - RESERVE))
        ));
        let big = turn("x".repeat(DOCUMENT / 2));
        let raw = encode(std::slice::from_ref(&big), &big).unwrap();
        assert_eq!(decode(&raw).unwrap().len(), 1);
        assert_eq!(encode(&[], &turn("x".repeat(DOCUMENT))), Err(FULL));
    }
}
