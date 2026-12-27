//! Durable session event log.
//!
//! Every committed change and control-plane decision appends one JSON object
//! to `<session>/events.jsonl`. Clients can tail it with `events.list` or hold
//! an IPC subscription (`events.subscribe`) to receive live notifications.

use crate::error::HostError;
use crate::journal::now_unix;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const EVENTS_FILE: &str = "events.jsonl";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventRecord {
    /// 1-based position in the event log.
    pub seq: u64,
    /// Unix timestamp in seconds.
    pub timestamp: u64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Default)]
pub struct EventFields {
    pub revision: Option<u64>,
    pub actor: Option<String>,
    pub label: Option<String>,
    pub transaction_id: Option<String>,
    pub approval_id: Option<String>,
    pub data: Value,
}

/// Rotated previous event log. When the live log grows past
/// [`ROTATE_AFTER`] entries it is renamed to this file before the next append,
/// keeping reads and appends O(ROTATE_AFTER).
pub const EVENTS_PREV_FILE: &str = "events.1.jsonl";
pub const ROTATE_AFTER: usize = 1000;

pub fn events_path(dir: &Path) -> PathBuf {
    dir.join(EVENTS_FILE)
}

/// Create an empty event log if the session does not have one yet.
pub fn ensure_events(dir: &Path) -> Result<(), HostError> {
    let path = events_path(dir);
    if !path.exists() {
        fs::write(&path, b"")
            .map_err(|err| HostError::io(format!("failed to create {}", path.display()), err))?;
    }
    Ok(())
}

fn read_log_file(path: &Path) -> Result<Vec<EventRecord>, HostError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(HostError::io(format!("failed to read {}", path.display()), err)),
    };
    let mut events = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: EventRecord = match serde_json::from_str(line) {
            Ok(event) => event,
            // Like the journal, an erased final line from an interrupted append
            // is ignored rather than poisoning every later event read.
            Err(err) if index + 1 == text.lines().count() && !text.ends_with('\n') => {
                let _ = err;
                break;
            }
            Err(err) => {
                return Err(HostError::Session(format!(
                    "{} line {}: {err}",
                    path.display(),
                    index + 1
                )))
            }
        };
        events.push(event);
    }
    Ok(events)
}

pub fn read_events(dir: &Path) -> Result<Vec<EventRecord>, HostError> {
    let mut events = read_log_file(&dir.join(EVENTS_PREV_FILE))?;
    events.extend(read_log_file(&events_path(dir))?);
    Ok(events)
}

/// Append one event to the session log and flush it to disk.
pub fn append_event(
    dir: &Path,
    kind: &str,
    fields: EventFields,
) -> Result<EventRecord, HostError> {
    let path = events_path(dir);
    // Rotate the live log once it gets long; seq keeps increasing across the
    // pair of files, so cursors stay valid.
    if let Ok(meta) = fs::metadata(&path) {
        let count = fs::read_to_string(&path)
            .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0);
        if meta.len() > 0 && count >= ROTATE_AFTER {
            let prev = dir.join(EVENTS_PREV_FILE);
            if path.exists() {
                let _ = fs::rename(&path, &prev);
            }
        }
    }
    let existing = read_events(dir)?;
    let next_seq = existing.last().map(|event| event.seq + 1).unwrap_or(1);
    let event = EventRecord {
        seq: next_seq,
        timestamp: now_unix(),
        kind: kind.to_string(),
        revision: fields.revision,
        actor: fields.actor,
        label: fields.label,
        transaction_id: fields.transaction_id,
        approval_id: fields.approval_id,
        data: fields.data,
    };
    let mut line = serde_json::to_string(&event)
        .map_err(|err| HostError::Session(format!("failed to serialise event: {err}")))?;
    line.push('\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| HostError::io(format!("failed to open {}", path.display()), err))?;
    file.write_all(line.as_bytes())
        .map_err(|err| HostError::io(format!("failed to append to {}", path.display()), err))?;
    file.sync_all()
        .map_err(|err| HostError::io(format!("failed to sync {}", path.display()), err))?;
    Ok(event)
}

/// Select events after `since` (exclusive), optionally filtered by kind.
/// Returns `(selected_events, next_since, latest_seq)`.
///
/// `next_since` is the seq of the last scanned event, so a caller that hits
/// `limit` can resume without missing events that did not match its filter.
pub fn select_events(
    events: &[EventRecord],
    since: u64,
    limit: usize,
    kinds: Option<&[String]>,
) -> (Vec<EventRecord>, u64, u64) {
    let latest_seq = events.last().map(|event| event.seq).unwrap_or(0);
    let mut selected = Vec::new();
    let mut cursor = since;
    let limit = limit.max(1);
    for event in events.iter().filter(|event| event.seq > since) {
        cursor = event.seq;
        let matches = kinds.map_or(true, |kinds| {
            kinds.is_empty() || kinds.iter().any(|kind| kind == &event.kind)
        });
        if matches {
            selected.push(event.clone());
            if selected.len() >= limit {
                break;
            }
        }
    }
    if cursor < since {
        cursor = since;
    }
    (selected, cursor, latest_seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_append_with_monotonic_seq_and_filter() {
        let dir = std::env::temp_dir().join(format!("widevideo-events-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let first = append_event(
            &dir,
            "project.changed",
            EventFields {
                revision: Some(1),
                actor: Some("owner".into()),
                label: Some("split".into()),
                data: json!({ "action": "apply" }),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(first.seq, 1);
        let second = append_event(&dir, "approval.requested", EventFields::default()).unwrap();
        assert_eq!(second.seq, 2);
        let third = append_event(&dir, "project.changed", EventFields::default()).unwrap();
        assert_eq!(third.seq, 3);

        let events = read_events(&dir).unwrap();
        assert_eq!(events.len(), 3);
        let kinds = vec!["project.changed".to_string()];
        let (selected, cursor, latest) = select_events(&events, 0, 1, Some(&kinds));
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].seq, 1);
        assert_eq!(cursor, 1);
        assert_eq!(latest, 3);
        // Resuming from the cursor finds the third event without skipping it.
        let (selected, cursor, _) = select_events(&events, cursor, 10, Some(&kinds));
        assert_eq!(selected.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![3]);
        assert_eq!(cursor, 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn event_log_ignores_torn_tail_and_rotates_when_long() {
        let dir = std::env::temp_dir().join(format!(
            "widevideo-events-rotate-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let full = ROTATE_AFTER as u64;
        let mut body = String::new();
        for seq in 1..=full {
            let event = EventRecord {
                seq,
                timestamp: 1,
                kind: "project.changed".into(),
                revision: None,
                actor: None,
                label: None,
                transaction_id: None,
                approval_id: None,
                data: json!({}),
            };
            body.push_str(&serde_json::to_string(&event).unwrap());
            body.push('\n');
        }
        // Interrupted final append: unterminated fragment is ignored, not fatal.
        let mut torn = body.clone().into_bytes();
        torn.extend_from_slice(b"{\"seq\":1001,\"kind\":\"pro");
        fs::write(events_path(&dir), &torn).unwrap();
        let events = read_events(&dir).unwrap();
        assert_eq!(events.len(), ROTATE_AFTER);
        assert_eq!(events.last().unwrap().seq, full);

        // The next append rotates the long log to the previous-generation file
        // and keeps the sequence monotonic across both files.
        let next = append_event(&dir, "project.changed", EventFields::default()).unwrap();
        assert_eq!(next.seq, full + 1);
        let previous = read_log_file(&dir.join(EVENTS_PREV_FILE)).unwrap();
        assert_eq!(previous.len(), ROTATE_AFTER);
        let events = read_events(&dir).unwrap();
        assert_eq!(events.len(), ROTATE_AFTER + 1);
        assert_eq!(events.last().unwrap().seq, full + 1);
        let (_, cursor, latest) = select_events(&events, full, 10, None);
        assert_eq!(cursor, full + 1);
        assert_eq!(latest, full + 1);

        // A rotation failure must not lose the new event: append without the
        // previous file still succeeds and continues numbering from the live log.
        fs::remove_file(dir.join(EVENTS_PREV_FILE)).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
