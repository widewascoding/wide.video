//! Append-only JSONL history journal.
//!
//! The journal is the durable record of every committed change (apply, undo,
//! redo). Entries are only ever appended, one JSON object per line, so the
//! history can be audited, replayed, or handed to an AI reviewer. The materialised
//! `.kdenlive` file is always derived from `base.kdenlive` + this journal.

use crate::control::Origin;
use crate::error::HostError;
use widevideo_core::{Applied, Operation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Apply,
    Undo,
    Redo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// 1-based position in the journal.
    pub seq: u64,
    pub kind: EntryKind,
    /// Unix timestamp in seconds.
    pub timestamp: u64,
    pub base_revision: u64,
    pub applied_revision: u64,
    pub label: String,
    pub actor: String,
    pub operations: Vec<Operation>,
    pub inverse_ops: Vec<Operation>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    /// Caller-chosen retry key for `kind == Apply` entries; `None` for
    /// undo/redo steps and for applies made without a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// Stable provenance id for this journal entry (`tx-000001`). Empty on
    /// journals written before provenance was recorded.
    #[serde(default)]
    pub transaction_id: String,
    /// Whether the step was made by a human or an AI actor.
    #[serde(default)]
    pub origin: Origin,
    /// Approval that authorised an AI transaction, when one was required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
}

impl JournalEntry {
    pub(crate) fn from_applied(
        seq: u64,
        kind: EntryKind,
        base_revision: u64,
        applied: &Applied,
        metadata: BTreeMap<String, String>,
    ) -> Self {
        Self {
            seq,
            kind,
            timestamp: now_unix(),
            base_revision,
            applied_revision: applied.revision,
            label: applied.label.clone(),
            actor: applied.actor.clone(),
            operations: applied.operations.clone(),
            inverse_ops: applied.inverse_ops.clone(),
            metadata,
            idempotency_key: None,
            transaction_id: format!("tx-{seq:06}"),
            origin: Origin::Human,
            approval_id: None,
            approved_by: None,
        }
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Result of scanning a journal, tolerating a crash-torn final line.
#[derive(Debug, Clone)]
pub struct JournalScan {
    pub entries: Vec<JournalEntry>,
    /// Bytes of an unterminated, unparseable trailing fragment. A crash in the
    /// middle of `append_entry` can leave such a fragment; it was never a
    /// complete committed entry. Zero when the file ends cleanly.
    pub torn_tail_bytes: usize,
    /// Byte offset just past the last complete line (the truncation point).
    pub valid_bytes: usize,
}

/// Scan a journal. Blank lines are ignored; a malformed *terminated* line or a
/// bad entry in the middle of the file is corruption and reported with its
/// line number. Only an unterminated final fragment is treated as a torn tail.
pub fn scan_entries(path: &Path) -> Result<JournalScan, HostError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(JournalScan {
                entries: Vec::new(),
                torn_tail_bytes: 0,
                valid_bytes: 0,
            })
        }
        Err(err) => return Err(HostError::io(format!("failed to read {}", path.display()), err)),
    };
    let mut entries = Vec::new();
    let mut offset = 0usize;
    let mut valid_bytes = 0usize;
    let mut line_no = 0usize;
    while offset < bytes.len() {
        let rest = &bytes[offset..];
        let newline = rest.iter().position(|b| *b == b'\n');
        let (line_bytes, next_offset, terminated) = match newline {
            Some(i) => (&rest[..i], offset + i + 1, true),
            None => (rest, bytes.len(), false),
        };
        let line_bytes = match line_bytes.strip_suffix(b"\r") {
            Some(stripped) => stripped,
            None => line_bytes,
        };
        if line_bytes.iter().all(|b| b.is_ascii_whitespace()) {
            if terminated {
                valid_bytes = next_offset;
                offset = next_offset;
                continue;
            }
            // Trailing whitespace without a newline: harmless, treat as torntail-free remainder.
            return Ok(JournalScan {
                entries,
                torn_tail_bytes: 0,
                valid_bytes,
            });
        }
        line_no += 1;
        let parsed = std::str::from_utf8(line_bytes)
            .map_err(|_| ())
            .and_then(|line| serde_json::from_str::<JournalEntry>(line).map_err(|_| ()));
        match parsed {
            Ok(entry) => {
                entries.push(entry);
                valid_bytes = next_offset;
                offset = next_offset;
            }
            Err(_) => {
                if !terminated {
                    // Torn final line from an interrupted append: drop it.
                    return Ok(JournalScan {
                        entries,
                        torn_tail_bytes: bytes.len() - offset,
                        valid_bytes,
                    });
                }
                let line = String::from_utf8_lossy(line_bytes);
                return Err(HostError::Journal(format!(
                    "{} line {line_no}: not a valid journal entry: {}",
                    path.display(),
                    line.chars().take(80).collect::<String>()
                )));
            }
        }
    }
    Ok(JournalScan {
        entries,
        torn_tail_bytes: 0,
        valid_bytes: bytes.len(),
    })
}

/// Read all complete journal entries, ignoring an unterminated torn final line.
pub fn read_entries(path: &Path) -> Result<Vec<JournalEntry>, HostError> {
    Ok(scan_entries(path)?.entries)
}

/// Truncate a torn final line left by an interrupted append. Returns the
/// number of bytes dropped (0 when the journal was already clean). The file is
/// only ever shortened at a line boundary, so every committed entry stays
/// byte-identical.
pub fn truncate_torn_tail(path: &Path) -> Result<usize, HostError> {
    let scan = scan_entries(path)?;
    if scan.torn_tail_bytes == 0 {
        return Ok(0);
    }
    let file = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|err| HostError::io(format!("failed to open {}", path.display()), err))?;
    file.set_len(scan.valid_bytes as u64)
        .map_err(|err| HostError::io(format!("failed to truncate {}", path.display()), err))?;
    file.sync_all()
        .map_err(|err| HostError::io(format!("failed to sync {}", path.display()), err))?;
    Ok(scan.torn_tail_bytes)
}

/// Append one entry as a single JSON line and flush it to disk.
pub fn append_entry(path: &Path, entry: &JournalEntry) -> Result<(), HostError> {
    let mut line = serde_json::to_string(entry)
        .map_err(|err| HostError::Journal(format!("failed to serialise entry: {err}")))?;
    line.push('\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|err| HostError::io(format!("failed to open {}", path.display()), err))?;
    file.write_all(line.as_bytes())
        .map_err(|err| HostError::io(format!("failed to append to {}", path.display()), err))?;
    file.sync_all()
        .map_err(|err| HostError::io(format!("failed to sync {}", path.display()), err))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_is_append_only_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!("widevideo-journal-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("journal.jsonl");

        let make = |seq: u64| JournalEntry {
            seq,
            kind: EntryKind::Apply,
            timestamp: 0,
            base_revision: seq - 1,
            applied_revision: seq,
            label: format!("step {seq}"),
            actor: "test".into(),
            operations: vec![Operation::SetZone { zone: None }],
            inverse_ops: vec![Operation::SetZone { zone: None }],
            metadata: BTreeMap::new(),
            idempotency_key: None,
            transaction_id: format!("tx-{seq:06}"),
            origin: Origin::Human,
            approval_id: None,
            approved_by: None,
        };
        append_entry(&path, &make(1)).unwrap();
        let after_first = fs::read(&path).unwrap();
        append_entry(&path, &make(2)).unwrap();
        let after_second = fs::read(&path).unwrap();
        assert!(after_second.starts_with(&after_first), "earlier bytes must not change");
        assert_eq!(after_second.iter().filter(|b| **b == b'\n').count(), 2);

        let entries = read_entries(&path).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], make(1));
        assert_eq!(entries[1], make(2));
        let _ = fs::remove_dir_all(&dir);
    }
}
