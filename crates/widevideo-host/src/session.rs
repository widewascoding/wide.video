//! Edit sessions: a project snapshot plus an append-only journal.
//!
//! A session directory contains:
//!
//! - `session.json` — session format marker and creation time.
//! - `base.kdenlive` — the untouched project snapshot the session started from.
//! - `journal.jsonl` — every committed change (apply / undo / redo), append-only.
//! - `working.kdenlive` — the current project, derived deterministically from
//!   `base.kdenlive` + `journal.jsonl`.
//!
//! Every command replays the journal against the base snapshot, applies the new
//! step, then re-materialises `working.kdenlive` through `widevideo-project::sync`.
//! Replaying is what keeps the journal authoritative: the materialised XML can
//! always be rebuilt, and undo/redo work across separate CLI invocations.

use crate::control::{self, ApprovalAction, ApprovalRequest, Origin, SessionMode};
use crate::error::HostError;
use crate::events::{self, EventFields};
use crate::journal::{
    append_entry, now_unix, read_entries, truncate_torn_tail, EntryKind, JournalEntry,
};
use crate::lock;
use widevideo_core::{
    Engine, Frame, Operation, Profile, Project, Proposal, TimeRange, Track, TrackMix,
    Transaction, Transition,
};
use widevideo_project::{import_kdenlive, sync_kdenlive, XmlDocument};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const SESSION_FORMAT: &str = "widevideo-session/1";
pub(crate) const META_FILE: &str = "session.json";
pub(crate) const BASE_FILE: &str = "base.kdenlive";
pub(crate) const JOURNAL_FILE: &str = "journal.jsonl";
pub(crate) const WORKING_FILE: &str = "working.kdenlive";
/// Subdirectory holding rotating save backups (inside the session directory so
/// backups never clutter the user's project folder).
pub const BACKUP_DIR: &str = "backups";
/// Rotating backups kept per saved project name.
pub const MAX_SAVE_BACKUPS: usize = 5;
/// Last autosave of the materialised project and its revision marker.
pub const AUTOSAVE_FILE: &str = "autosave.kdenlive";
pub const AUTOSAVE_META_FILE: &str = "autosave.json";
/// Subdirectory holding named project snapshots (immutable .kdenlive copies).
pub const SNAPSHOT_DIR: &str = "snapshots";
/// Default desktop autosave interval.
pub const DEFAULT_AUTOSAVE_SECONDS: u64 = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionMeta {
    format: String,
    created_at: u64,
    base_project: String,
    /// Directory of the original project file, used to resolve relative media
    /// resources (the session copy only holds `base.kdenlive`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_dir: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Session {
    dir: PathBuf,
}

/// Result of replaying the base snapshot and journal.
#[derive(Debug)]
pub struct SessionState {
    pub engine: Engine,
    pub base_doc: XmlDocument,
    pub entries: Vec<JournalEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionStatus {
    pub session: String,
    pub project: String,
    pub project_id: String,
    pub name: String,
    pub revision: u64,
    pub undo_depth: usize,
    pub redo_depth: usize,
    /// Label of the transaction that would be undone next, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_label: Option<String>,
    /// Label of the transaction that would be redone next, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redo_label: Option<String>,
    pub journal_entries: usize,
    pub profile: Profile,
    pub duration_frames: i64,
    pub zone: Option<TimeRange>,
    pub tracks: Vec<Track>,
    /// Project bin (media sources available for `add_clip`).
    pub sources: Vec<widevideo_core::Source>,
    /// User timeline transitions (Kdenlive compositions between tracks).
    #[serde(default)]
    pub transitions: Vec<Transition>,
    /// Audio mixer settings keyed by audio track id (only non-default entries).
    #[serde(default)]
    pub track_mix: BTreeMap<String, TrackMix>,
    /// Timeline markers (Kdenlive stores these in `sequenceproperties.guides`).
    pub markers: Vec<widevideo_core::Marker>,
    pub marker_categories: Vec<widevideo_core::MarkerCategory>,
    /// Control-plane permission mode for AI callers.
    pub mode: SessionMode,
    pub pending_approvals: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitResult {
    pub entry: JournalEntry,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub duration_frames: i64,
    /// True when the call matched an earlier apply's idempotency key and
    /// returned the recorded entry without changing the session.
    #[serde(default)]
    pub idempotent_replay: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveResult {
    pub output: String,
    pub revision: u64,
    pub journal_entries: usize,
    pub bytes: u64,
    /// Rotating backup written from the previous output file, when one existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

/// Revision marker for the session autosave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutosaveMeta {
    pub revision: u64,
    pub journal_entries: usize,
    pub timestamp: u64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutosaveResult {
    pub written: bool,
    pub revision: u64,
    pub journal_entries: usize,
    pub timestamp: u64,
    pub path: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_revision: Option<u64>,
}

/// Lightweight view of durability state for `session.status` callers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingRecovery {
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autosave: Option<AutosaveMeta>,
    pub autosave_current: bool,
    pub torn_journal_bytes: usize,
    pub stale_temp_files: Vec<String>,
    pub working_stale: bool,
    pub note: String,
}

/// A named snapshot of the project saved under `<session>/snapshots/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub note: String,
    pub revision: u64,
    pub created_at: u64,
    pub bytes: u64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotMeta {
    id: String,
    name: String,
    #[serde(default)]
    note: String,
    revision: u64,
    created_at: u64,
}

/// Outcome of `Session::recover`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoverResult {
    pub recovered: bool,
    pub detail: String,
    pub revision: u64,
    pub journal_entries: usize,
    pub torn_journal_bytes: usize,
    pub stale_temp_files: Vec<String>,
    pub working_rewritten: bool,
    pub working_was_stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autosave_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autosave_archived: Option<String>,
}

/// Result of `apply_controlled`: either the transaction committed or it was
/// queued for a human approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ApplyOutcome {
    Committed {
        #[serde(flatten)]
        commit: CommitResult,
    },
    PendingApproval {
        approval: ApprovalRequest,
    },
}

impl ApplyOutcome {
    pub fn commit(&self) -> Option<&CommitResult> {
        match self {
            ApplyOutcome::Committed { commit } => Some(commit),
            ApplyOutcome::PendingApproval { .. } => None,
        }
    }
}

/// Result of approving a pending request: the updated approval plus whatever
/// executing its action produced (a commit for edits, a render result for
/// overwrite approvals).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalOutcome {
    pub approval: ApprovalRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<serde_json::Value>,
}

impl Session {
    /// Start a new session from a `.kdenlive` project. The destination
    /// directory must not already contain a session.
    pub fn init(project: &Path, dir: &Path) -> Result<Self, HostError> {
        if dir.join(META_FILE).exists() || dir.join(JOURNAL_FILE).exists() {
            return Err(HostError::Session(format!(
                "a session already exists at {}",
                dir.display()
            )));
        }
        let bytes = fs::read(project)
            .map_err(|err| HostError::io(format!("failed to read {}", project.display()), err))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| HostError::Session(format!("{} is not valid UTF-8 XML", project.display())))?;
        let xml = text.trim_start_matches('\u{feff}');
        let base_name = project
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project.kdenlive".into());
        let source_dir = project
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
            .or_else(|| std::env::current_dir().ok())
            .map(|p| p.display().to_string());
        Self::init_from_xml(xml, &base_name, source_dir, dir)
    }

    /// Start a new session from project XML that has no originating file on
    /// disk (for example a project built from a template). `base_name` is the
    /// recorded name of the base snapshot, `source_dir` the directory relative
    /// media resources resolve against when known.
    pub fn init_from_xml(
        xml: &str,
        base_name: &str,
        source_dir: Option<String>,
        dir: &Path,
    ) -> Result<Self, HostError> {
        if dir.join(META_FILE).exists() || dir.join(JOURNAL_FILE).exists() {
            return Err(HostError::Session(format!(
                "a session already exists at {}",
                dir.display()
            )));
        }
        let xml = xml.trim_start_matches('\u{feff}');
        // Fail now rather than creating an unusable session.
        import_kdenlive(xml)?;
        let bytes = xml.as_bytes();
        fs::create_dir_all(dir)
            .map_err(|err| HostError::io(format!("failed to create {}", dir.display()), err))?;
        let meta = SessionMeta {
            format: SESSION_FORMAT.into(),
            created_at: now_unix(),
            base_project: base_name.to_string(),
            source_dir,
        };
        atomic_write(
            &dir.join(META_FILE),
            serde_json::to_vec_pretty(&meta)
                .map_err(|err| HostError::Session(format!("failed to serialise session meta: {err}")))?
                .as_slice(),
        )?;
        atomic_write(&dir.join(BASE_FILE), bytes)?;
        atomic_write(&dir.join(JOURNAL_FILE), b"")?;
        atomic_write(&dir.join(WORKING_FILE), bytes)?;
        control::init_control(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    /// Open an existing session directory.
    pub fn open(dir: &Path) -> Result<Self, HostError> {
        let meta_path = dir.join(META_FILE);
        let text = fs::read_to_string(&meta_path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HostError::Session(format!("no session found at {}", dir.display()))
            } else {
                HostError::io(format!("failed to read {}", meta_path.display()), err)
            }
        })?;
        let meta: SessionMeta = serde_json::from_str(&text)
            .map_err(|err| HostError::Session(format!("invalid {}: {err}", meta_path.display())))?;
        if meta.format != SESSION_FORMAT {
            return Err(HostError::Session(format!(
                "unsupported session format '{}' (expected {SESSION_FORMAT})",
                meta.format
            )));
        }
        if !dir.join(BASE_FILE).exists() {
            return Err(HostError::Session(format!(
                "session {} is missing {BASE_FILE}",
                dir.display()
            )));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Directory of the project file the session was created from, when known.
    pub fn source_dir(&self) -> Option<PathBuf> {
        let text = fs::read_to_string(self.dir.join(META_FILE)).ok()?;
        let meta: SessionMeta = serde_json::from_str(&text).ok()?;
        meta.source_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    }

    pub fn working_path(&self) -> PathBuf {
        self.dir.join(WORKING_FILE)
    }

    pub fn base_path(&self) -> PathBuf {
        self.dir.join(BASE_FILE)
    }

    pub fn journal_path(&self) -> PathBuf {
        self.dir.join(JOURNAL_FILE)
    }

    /// Replay the base snapshot and the full journal. Fails if the journal is
    /// inconsistent with the base project (for example if `base.kdenlive` was
    /// replaced or a line was edited).
    pub fn state(&self) -> Result<SessionState, HostError> {
        let base_text = fs::read_to_string(self.base_path())
            .map_err(|err| HostError::io(format!("failed to read {}", self.base_path().display()), err))?;
        let base_xml = base_text.trim_start_matches('\u{feff}');
        let imported = import_kdenlive(base_xml)?;
        let base_doc = XmlDocument::parse(base_xml)?;
        let mut engine = Engine::new(imported.project)?;

        let entries = read_entries(&self.journal_path())?;
        let mut seen_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (index, entry) in entries.iter().enumerate() {
            let expected_seq = index as u64 + 1;
            if entry.seq != expected_seq {
                return Err(HostError::Journal(format!(
                    "entry at line {expected_seq} has seq {}, expected {expected_seq}",
                    entry.seq
                )));
            }
            if let Some(key) = &entry.idempotency_key {
                if entry.kind != EntryKind::Apply {
                    return Err(HostError::Journal(format!(
                        "entry {} is a {:?} step but carries idempotency key '{key}'",
                        entry.seq, entry.kind
                    )));
                }
                if !seen_keys.insert(key.clone()) {
                    return Err(HostError::Journal(format!(
                        "entry {} reuses idempotency key '{key}'",
                        entry.seq
                    )));
                }
            }
            let before = engine.revision();
            if entry.base_revision != before {
                return Err(HostError::Journal(format!(
                    "entry {} expects base revision {}, replayed project is at {before}",
                    entry.seq, entry.base_revision
                )));
            }
            let replay_err = |err: widevideo_core::EngineError| {
                HostError::Journal(format!(
                    "entry {} ({}) failed to replay: {err}",
                    entry.seq, entry.label
                ))
            };
            let applied = match entry.kind {
                EntryKind::Apply => engine
                    .apply(Transaction {
                        label: entry.label.clone(),
                        actor: entry.actor.clone(),
                        base_revision: None,
                        operations: entry.operations.clone(),
                        metadata: entry.metadata.clone(),
                        idempotency_key: None,
                    })
                    .map_err(replay_err)?,
                EntryKind::Undo => engine.undo(entry.actor.clone()).map_err(replay_err)?,
                EntryKind::Redo => engine.redo(entry.actor.clone()).map_err(replay_err)?,
            };
            if applied.revision != entry.applied_revision
                || applied.operations != entry.operations
                || applied.inverse_ops != entry.inverse_ops
                || applied.label != entry.label
            {
                return Err(HostError::Journal(format!(
                    "entry {} does not match its replay (recorded revision {}, replayed {})",
                    entry.seq, entry.applied_revision, applied.revision
                )));
            }
        }
        Ok(SessionState {
            engine,
            base_doc,
            entries,
        })
    }

    pub fn status(&self) -> Result<SessionStatus, HostError> {
        let state = self.state()?;
        let project = state.engine.project();
        Ok(SessionStatus {
            session: self.dir.display().to_string(),
            project: self.base_path().display().to_string(),
            project_id: project.id.clone(),
            name: project.name.clone(),
            revision: project.revision,
            undo_depth: state.engine.undo_stack().len(),
            redo_depth: state.engine.redo_stack().len(),
            undo_label: state.engine.undo_stack().last().map(|record| record.label.clone()),
            redo_label: state.engine.redo_stack().last().map(|record| record.label.clone()),
            journal_entries: state.entries.len(),
            profile: project.profile.clone(),
            duration_frames: project_duration(project).get(),
            zone: project.zone,
            tracks: project.sequence.tracks.clone(),
            sources: project.bin.clone(),
            transitions: project.sequence.transitions.clone(),
            track_mix: project.track_mix.clone(),
            markers: project.markers.clone(),
            marker_categories: project.marker_categories.clone(),
            mode: control::read_mode(&self.dir)?,
            pending_approvals: control::pending_approval_count(&self.dir),
        })
    }

    /// Current control-plane mode.
    pub fn mode(&self) -> Result<SessionMode, HostError> {
        control::read_mode(&self.dir)
    }

    pub fn history(&self) -> Result<Vec<JournalEntry>, HostError> {
        read_entries(&self.journal_path())
    }

    /// Dry run: validate a transaction against the replayed project without
    /// appending to the journal or touching `working.kdenlive`.
    pub fn propose(&self, tx: &Transaction) -> Result<Proposal, HostError> {
        let state = self.state()?;
        Ok(state.engine.propose(tx))
    }

    /// Materialize the project XML that `tx` would produce, in memory only:
    /// nothing is journaled, saved or written to `working.kdenlive`. Used by
    /// preview rendering for hover previews and live slider drags.
    pub fn preview_project_xml(&self, tx: &Transaction) -> Result<String, HostError> {
        let state = self.state()?;
        let mut engine = state.engine;
        engine
            .apply(tx.clone())
            .map_err(|err| HostError::Session(format!("invalid preview transaction: {err}")))?;
        materialize(&state.base_doc, engine.project())
    }

    /// Apply a transaction atomically: all operations or none (trusted
    /// in-process/human path, recorded with `origin: human`).
    ///
    /// If the transaction carries an `idempotency_key` that was already
    /// committed by an earlier `apply`, the recorded entry is returned with
    /// `idempotent_replay: true` and nothing is appended or rewritten. Reusing
    /// a key for a different payload is rejected.
    pub fn apply(&self, tx: Transaction) -> Result<CommitResult, HostError> {
        self.apply_impl(tx, Origin::Human, None, None)
    }

    /// Apply a transaction through the hybrid control plane.
    ///
    /// Human origins commit directly. AI origins must pass `base_revision`,
    /// and depending on the session mode the edit either commits (recorded
    /// with `origin: ai`) or is queued as a pending approval:
    ///
    /// - `suggest_only`: every AI edit is queued.
    /// - `co_edit`: destructive edits are queued; everything else commits.
    /// - `autonomous`: every valid AI edit commits and is attributable in the
    ///   journal and event log.
    pub fn apply_controlled(
        &self,
        tx: Transaction,
        origin: Origin,
    ) -> Result<ApplyOutcome, HostError> {
        if origin == Origin::Human {
            return Ok(ApplyOutcome::Committed {
                commit: self.apply_impl(tx, Origin::Human, None, None)?,
            });
        }
        if tx.base_revision.is_none() {
            return Err(HostError::Session(
                "AI edits must include base_revision".into(),
            ));
        }
        if tx.actor.trim().is_empty() || tx.label.trim().is_empty() {
            return Err(HostError::Session(
                "transaction actor and label must not be empty".into(),
            ));
        }
        let state = self.state()?;
        // A retry of an already-committed transaction returns the recorded
        // commit before policy is re-evaluated.
        if let Some(replay) = replay_idempotent(&state, &tx)? {
            return Ok(ApplyOutcome::Committed { commit: replay });
        }
        let proposal = state.engine.propose(&tx);
        if !proposal.valid {
            return Err(HostError::Session(format!(
                "invalid transaction: {}",
                proposal
                    .error
                    .unwrap_or_else(|| "transaction was rejected".into())
            )));
        }
        let current = state.engine.revision();
        let mode = control::read_mode(&self.dir)?;
        let reason = match mode {
            SessionMode::SuggestOnly => {
                Some("suggest-only mode: every AI edit needs human approval".to_string())
            }
            SessionMode::CoEdit => control::destructive_reason(&tx.operations)
                .map(|reason| format!("destructive edit needs approval: {reason}")),
            SessionMode::Autonomous => None,
        };
        if let Some(reason) = reason {
            let requested_by = tx.actor.clone();
            let (approval, _created) = control::request_approval(
                &self.dir,
                ApprovalAction::Transaction { transaction: tx },
                &requested_by,
                current,
                &reason,
            )?;
            return Ok(ApplyOutcome::PendingApproval { approval });
        }
        Ok(ApplyOutcome::Committed {
            commit: self.apply_impl(tx, Origin::Ai, None, None)?,
        })
    }

    /// Commit an AI transaction that a human approved. The journal entry keeps
    /// `origin: ai` and records the approval id and approver.
    pub fn apply_approved(
        &self,
        tx: Transaction,
        approval_id: &str,
        approved_by: &str,
    ) -> Result<CommitResult, HostError> {
        self.apply_impl(
            tx,
            Origin::Ai,
            Some(approval_id.to_string()),
            Some(approved_by.to_string()),
        )
    }

    fn apply_impl(
        &self,
        tx: Transaction,
        origin: Origin,
        approval_id: Option<String>,
        approved_by: Option<String>,
    ) -> Result<CommitResult, HostError> {
        let prompt_keys = control::prompt_metadata_keys(&tx.metadata);
        if !prompt_keys.is_empty() && !control::read_prompt_logging(&self.dir)? {
            return Err(HostError::Session(format!(
                "prompt metadata ({}) is disabled for this session; enable it with session.policy {{\"prompt_logging\": true}}",
                prompt_keys.join(", ")
            )));
        }
        let _lock = lock::lock_operation(&self.dir)?;
        let state = self.state()?;
        if let Some(replay) = replay_idempotent(&state, &tx)? {
            return Ok(replay);
        }
        let mut engine = state.engine;
        let before = engine.revision();
        let seq = state.entries.len() as u64 + 1;
        let applied = engine.apply(tx.clone())?;
        let mut entry =
            JournalEntry::from_applied(seq, EntryKind::Apply, before, &applied, tx.metadata);
        entry.idempotency_key = tx
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .map(str::to_string);
        entry.transaction_id = format!("tx-{seq:06}");
        entry.origin = origin;
        entry.approval_id = approval_id;
        entry.approved_by = approved_by;
        let xml = materialize(&state.base_doc, engine.project())?;
        // Journal first: if we crash before the working file is rewritten, the
        // next open replays the journal and regenerates it.
        append_entry(&self.journal_path(), &entry)?;
        atomic_write(&self.working_path(), xml.as_bytes())?;
        record_project_event(&self.dir, &entry, "apply");
        Ok(CommitResult {
            entry,
            undo_depth: engine.undo_stack().len(),
            redo_depth: engine.redo_stack().len(),
            duration_frames: project_duration(engine.project()).get(),
            idempotent_replay: false,
        })
    }

    /// Undo the most recent undoable step, appending an `undo` entry.
    pub fn undo(&self, actor: &str) -> Result<CommitResult, HostError> {
        self.step(EntryKind::Undo, actor, Origin::Human)
    }

    /// Redo the most recently undone step, appending a `redo` entry.
    pub fn redo(&self, actor: &str) -> Result<CommitResult, HostError> {
        self.step(EntryKind::Redo, actor, Origin::Human)
    }

    /// Undo through the control plane. AI callers cannot undo in `suggest_only`
    /// mode; in the other modes undo/redo are attributed to the AI origin.
    pub fn undo_controlled(&self, actor: &str, origin: Origin) -> Result<CommitResult, HostError> {
        self.guard_ai_history(origin)?;
        self.step(EntryKind::Undo, actor, origin)
    }

    pub fn redo_controlled(&self, actor: &str, origin: Origin) -> Result<CommitResult, HostError> {
        self.guard_ai_history(origin)?;
        self.step(EntryKind::Redo, actor, origin)
    }

    fn guard_ai_history(&self, origin: Origin) -> Result<(), HostError> {
        if origin == Origin::Ai && control::read_mode(&self.dir)? == SessionMode::SuggestOnly {
            return Err(HostError::Session(
                "suggest-only mode: AI clients cannot undo/redo; propose edits for approval instead"
                    .into(),
            ));
        }
        Ok(())
    }

    fn step(
        &self,
        kind: EntryKind,
        actor: &str,
        origin: Origin,
    ) -> Result<CommitResult, HostError> {
        let _lock = lock::lock_operation(&self.dir)?;
        let state = self.state()?;
        let mut engine = state.engine;
        let before = engine.revision();
        let seq = state.entries.len() as u64 + 1;
        let applied = match kind {
            EntryKind::Undo => engine.undo(actor)?,
            EntryKind::Redo => engine.redo(actor)?,
            EntryKind::Apply => unreachable!("apply is not a replay step"),
        };
        let mut entry = JournalEntry::from_applied(seq, kind, before, &applied, BTreeMap::new());
        entry.transaction_id = format!("tx-{seq:06}");
        entry.origin = origin;
        let xml = materialize(&state.base_doc, engine.project())?;
        append_entry(&self.journal_path(), &entry)?;
        atomic_write(&self.working_path(), xml.as_bytes())?;
        record_project_event(
            &self.dir,
            &entry,
            match kind {
                EntryKind::Undo => "undo",
                EntryKind::Redo => "redo",
                EntryKind::Apply => "apply",
            },
        );
        Ok(CommitResult {
            entry,
            undo_depth: engine.undo_stack().len(),
            redo_depth: engine.redo_stack().len(),
            duration_frames: project_duration(engine.project()).get(),
            idempotent_replay: false,
        })
    }

    /// Save a rendered approval's commit metadata and mark it committed.
    #[allow(clippy::too_many_arguments)]
    pub fn complete_render_approval(
        &self,
        approval_id: &str,
        approved_by: &str,
        note: Option<&str>,
        render: serde_json::Value,
    ) -> Result<ApprovalOutcome, HostError> {
        let approval =
            control::complete_approval(&self.dir, approval_id, approved_by, note, None, None)?;
        Ok(ApprovalOutcome {
            approval,
            commit: None,
            render: Some(render),
        })
    }

    /// Re-materialise the current project and atomically write it to `output`.
    /// If a file already exists at `output`, its previous bytes are first kept
    /// as a rotating backup under `<session>/backups/` (newest = highest
    /// generation; at most [`MAX_SAVE_BACKUPS`] are retained).
    pub fn save(&self, output: &Path) -> Result<SaveResult, HostError> {
        let _lock = lock::lock_operation(&self.dir)?;
        let state = self.state()?;
        let xml = materialize(&state.base_doc, state.engine.project())?;
        let backup = match fs::read(output) {
            Ok(previous) => {
                // Keep the pre-save contents as a backup even if the new bytes
                // are identical, so a hand-edited or older file is never lost.
                Some(self.write_save_backup(output, &previous)?)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => {
                return Err(HostError::io(
                    format!("failed to read {}", output.display()),
                    err,
                ))
            }
        };
        atomic_write(output, xml.as_bytes())?;
        let _ = fs::remove_file(self.dir.join(AUTOSAVE_FILE));
        let _ = fs::remove_file(self.dir.join(AUTOSAVE_META_FILE));
        Ok(SaveResult {
            output: output.display().to_string(),
            revision: state.engine.revision(),
            journal_entries: state.entries.len(),
            bytes: xml.len() as u64,
            backup,
        })
    }

    /// Copy the previous contents of `output` into the session backup folder
    /// as the next generation (`<stem>.backup-NNNN.kdenlive`), pruning the
    /// oldest generations beyond [`MAX_SAVE_BACKUPS`].
    fn write_save_backup(&self, output: &Path, previous: &[u8]) -> Result<String, HostError> {
        let dir = self.dir.join(BACKUP_DIR);
        fs::create_dir_all(&dir)
            .map_err(|err| HostError::io(format!("failed to create {}", dir.display()), err))?;
        let stem = output
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "project".into());
        let existing = list_save_backups(&dir, &stem);
        let next = existing
            .iter()
            .filter_map(|(_, generation, _)| *generation)
            .max()
            .unwrap_or(0)
            + 1;
        let name = format!("{stem}.backup-{next:04}.kdenlive");
        let path = dir.join(&name);
        atomic_write(&path, previous)?;
        // Prune oldest beyond the limit.
        let mut all = list_save_backups(&dir, &stem);
        all.sort_by_key(|(_, generation, _)| generation.unwrap_or(0));
        while all.len() > MAX_SAVE_BACKUPS {
            let (oldest, _, _) = all.remove(0);
            let _ = fs::remove_file(oldest);
        }
        Ok(path.display().to_string())
    }

    /// Write an autosave snapshot of the current materialised project when it
    /// differs from the previous autosave. It is a crash-safety copy only: the
    /// journal remains authoritative and `recover` never rewinds to it.
    pub fn autosave(&self) -> Result<AutosaveResult, HostError> {
        let _lock = lock::lock_operation(&self.dir)?;
        let state = self.state()?;
        let revision = state.engine.revision();
        let entries = state.entries.len();
        let meta_path = self.dir.join(AUTOSAVE_META_FILE);
        let saved_path = self.dir.join(AUTOSAVE_FILE);
        let previous = read_autosave_meta(&self.dir)?;
        let xml = materialize(&state.base_doc, state.engine.project())?;
        let unchanged = previous
            .as_ref()
            .is_some_and(|m| m.revision == revision && m.journal_entries == entries)
            && fs::read_to_string(&saved_path).map(|t| t == xml).unwrap_or(false);
        if unchanged {
            let meta = previous.unwrap();
            return Ok(AutosaveResult {
                written: false,
                revision,
                journal_entries: entries,
                timestamp: meta.timestamp,
                path: saved_path.display().to_string(),
                bytes: xml.len() as u64,
                previous_revision: Some(revision),
            });
        }
        atomic_write(&saved_path, xml.as_bytes())?;
        let timestamp = now_unix();
        let meta = AutosaveMeta {
            revision,
            journal_entries: entries,
            timestamp,
            name: state.engine.project().name.clone(),
        };
        atomic_write(
            &meta_path,
            serde_json::to_vec_pretty(&meta)
                .map_err(|err| HostError::Session(format!("failed to serialise autosave meta: {err}")))?
                .as_slice(),
        )?;
        let _ = events::append_event(
            &self.dir,
            "session.autosaved",
            EventFields {
                revision: Some(revision),
                actor: Some("autosave".into()),
                label: Some("autosave".into()),
                transaction_id: None,
                approval_id: None,
                data: json!({ "journal_entries": entries }),
            },
        );
        Ok(AutosaveResult {
            written: true,
            revision,
            journal_entries: entries,
            timestamp,
            path: saved_path.display().to_string(),
            bytes: xml.len() as u64,
            previous_revision: previous.map(|m| m.revision),
        })
    }

    /// Inspect what `recover` would repair without changing anything.
    pub fn pending_recovery(&self) -> Result<PendingRecovery, HostError> {
        let torn = crate::journal::scan_entries(&self.journal_path())?;
        let stale_temp_files = list_stale_temp_files(&self.dir)?;
        let state = self.state()?;
        // A fresh session keeps the base project bytes verbatim in
        // working.kdenlive until the first edit, while a recovered untouched
        // session may already hold the re-materialised form; both are current.
        let materialized = materialize(&state.base_doc, state.engine.project())?;
        let working_stale = match fs::read_to_string(self.working_path()) {
            Err(_) => true,
            Ok(text) if text == materialized => false,
            Ok(text) if state.entries.is_empty() => {
                fs::read_to_string(self.base_path()).map(|base| text != base).unwrap_or(true)
            }
            Ok(_) => true,
        };
        let autosave = read_autosave_meta(&self.dir)?;
        let has_file = self.dir.join(AUTOSAVE_FILE).exists();
        let autosave_current = autosave.as_ref().is_some_and(|m| {
            m.revision == state.engine.revision()
                && m.journal_entries == state.entries.len()
                && has_file
        });
        let pending_autosave = autosave.is_some() || has_file;
        let pending = torn.torn_tail_bytes > 0
            || working_stale
            || !stale_temp_files.is_empty()
            || pending_autosave;
        let note = if !pending {
            "session is clean; working.kdenlive matches the replay of base + journal".into()
        } else {
            let mut parts = Vec::new();
            if torn.torn_tail_bytes > 0 {
                parts.push(format!(
                    "journal has {} torn trailing byte(s) from an interrupted append",
                    torn.torn_tail_bytes
                ));
            }
            if working_stale {
                parts.push("working.kdenlive is missing or out of date with the journal".into());
            }
            if !stale_temp_files.is_empty() {
                parts.push(format!(
                    "{} stale temp file(s) from an interrupted write",
                    stale_temp_files.len()
                ));
            }
            if pending_autosave {
                match &autosave {
                    Some(meta) if autosave_current => parts.push(format!(
                        "autosave at revision {} matches the current project (leftover; can be cleared)",
                        meta.revision
                    )),
                    Some(meta) => parts.push(format!(
                        "autosave at revision {} is behind the replayed revision {} (the journal is newer)",
                        meta.revision,
                        state.engine.revision()
                    )),
                    None => parts.push("autosave data is present without its revision marker".into()),
                }
            }
            parts.join("; ")
        };
        Ok(PendingRecovery {
            pending,
            autosave,
            autosave_current,
            torn_journal_bytes: torn.torn_tail_bytes,
            stale_temp_files,
            working_stale,
            note,
        })
    }

    /// Repair a session after an unclean shutdown, under the session lock:
    ///
    /// 1. Drop a torn trailing journal line (never a committed entry) so replay
    ///    can proceed.
    /// 2. Remove stale `*.tmp-*` files left by interrupted atomic writes.
    /// 3. Verify the journal replays against `base.kdenlive`; fail loudly if it
    ///    does not.
    /// 4. Regenerate `working.kdenlive` if it is missing or matches neither the
    ///    replayed project nor the recorded save.
    /// 5. Archive any leftover autosave (the replayed journal is authoritative,
    ///    so recovery never rewinds to an older autosave).
    pub fn recover(&self) -> Result<RecoverResult, HostError> {
        let _lock = lock::lock_operation(&self.dir)?;
        let torn_journal_bytes = truncate_torn_tail(&self.journal_path())
            .map_err(|err| HostError::Session(format!("cannot recover: {err}")))?;
        let mut stale_temp_files = Vec::new();
        for name in list_stale_temp_files(&self.dir)? {
            if fs::remove_file(self.dir.join(&name)).is_ok() {
                stale_temp_files.push(name);
            }
        }
        let state = self
            .state()
            .map_err(|err| HostError::Session(format!("cannot recover: {err}")))?;
        let revision = state.engine.revision();
        let journal_entries = state.entries.len();
        let xml = materialize(&state.base_doc, state.engine.project())?;
        let working_was_stale = match fs::read_to_string(self.working_path()) {
            Ok(text) => text != xml,
            Err(_) => true,
        };
        let working_rewritten = if working_was_stale {
            atomic_write(&self.working_path(), xml.as_bytes())?;
            true
        } else {
            false
        };

        let autosave_meta = read_autosave_meta(&self.dir)?;
        let autosave_file = self.dir.join(AUTOSAVE_FILE);
        let mut autosave_revision = None;
        let mut autosave_archived = None;
        if autosave_file.exists() || autosave_meta.is_some() {
            if autosave_file.exists() {
                let dir = self.dir.join(BACKUP_DIR);
                fs::create_dir_all(&dir).map_err(|err| {
                    HostError::io(format!("failed to create {}", dir.display()), err)
                })?;
                let label = autosave_meta
                    .as_ref()
                    .map(|m| format!("rev-{}", m.revision))
                    .unwrap_or_else(|| "unknown".into());
                let mut target = dir.join(format!("autosave-{label}.kdenlive"));
                let mut suffix = 2;
                while target.exists() {
                    target = dir.join(format!("autosave-{label}-{suffix}.kdenlive"));
                    suffix += 1;
                }
                if fs::rename(&autosave_file, &target).is_ok() {
                    autosave_archived = Some(target.display().to_string());
                } else {
                    let _ = fs::remove_file(&autosave_file);
                }
            }
            autosave_revision = autosave_meta.as_ref().map(|m| m.revision);
            let _ = fs::remove_file(self.dir.join(AUTOSAVE_META_FILE));
        }

        let recovered = torn_journal_bytes > 0
            || working_rewritten
            || !stale_temp_files.is_empty()
            || autosave_archived.is_some()
            || autosave_revision.is_some();
        let mut parts = Vec::new();
        if torn_journal_bytes > 0 {
            parts.push(format!(
                "dropped {torn_journal_bytes} torn trailing journal byte(s)"
            ));
        }
        if !stale_temp_files.is_empty() {
            parts.push(format!(
                "removed {} stale temp file(s)",
                stale_temp_files.len()
            ));
        }
        if working_rewritten {
            parts.push("re-materialised working.kdenlive from base + journal".into());
        }
        if let Some(rev) = autosave_revision {
            parts.push(format!(
                "archived leftover autosave from revision {rev} (journal is authoritative at revision {revision})"
            ));
        }
        let detail = if parts.is_empty() {
            "session was already clean; nothing to recover".into()
        } else {
            parts.join("; ")
        };
        if recovered {
            let _ = events::append_event(
                &self.dir,
                "session.recovered",
                EventFields {
                    revision: Some(revision),
                    actor: Some("recovery".into()),
                    label: Some("recover".into()),
                    transaction_id: None,
                    approval_id: None,
                    data: json!({
                        "torn_journal_bytes": torn_journal_bytes,
                        "working_rewritten": working_rewritten,
                        "stale_temp_files": stale_temp_files.len(),
                        "autosave_revision": autosave_revision,
                    }),
                },
            );
        }
        Ok(RecoverResult {
            recovered,
            detail,
            revision,
            journal_entries,
            torn_journal_bytes,
            stale_temp_files,
            working_rewritten,
            working_was_stale,
            autosave_revision,
            autosave_archived,
        })
    }
}

impl Session {
    /// Materialise the current project into an immutable render snapshot in
    /// the session directory (`render-snapshot-r<revision>-<stamp>-<pid>.kdenlive`).
    ///
    /// The snapshot is written once and never rewritten, so a queued render
    /// job can encode exactly the revision it was enqueued against even after
    /// later edits, undo/redo, recovery or a process restart. It sits next to
    /// `working.kdenlive` so relative media references resolve the same way
    /// they did when queued jobs rendered the working copy.
    ///
    /// Returns `(revision, file_name)`, the file name being relative to the
    /// session directory.
    pub fn create_render_snapshot(&self) -> Result<(u64, String), HostError> {
        let _lock = lock::lock_operation(&self.dir)?;
        let state = self.state()?;
        let revision = state.engine.revision();
        let xml = materialize(&state.base_doc, state.engine.project())?;
        let stamp = now_unix();
        let pid = std::process::id();
        let mut name = format!("render-snapshot-r{revision:06}-{stamp}-{pid}.kdenlive");
        let mut n = 2;
        while self.dir.join(&name).exists() {
            name = format!("render-snapshot-r{revision:06}-{stamp}-{pid}-{n}.kdenlive");
            n += 1;
        }
        atomic_write(&self.dir.join(&name), xml.as_bytes())?;
        Ok((revision, name))
    }

    /// Save the current materialised project as a named snapshot under
    /// `<session>/snapshots/`. Snapshots are immutable `.kdenlive` copies: they
    /// survive later edits, saves and recovery.
    pub fn create_snapshot(&self, name: &str, note: &str) -> Result<SnapshotInfo, HostError> {
        let _lock = lock::lock_operation(&self.dir)?;
        let name = name.trim();
        if name.is_empty() {
            return Err(HostError::Session("snapshot name must not be empty".into()));
        }
        let note = note.trim();
        let state = self.state()?;
        let revision = state.engine.revision();
        let xml = materialize(&state.base_doc, state.engine.project())?;
        let dir = self.dir.join(SNAPSHOT_DIR);
        fs::create_dir_all(&dir)
            .map_err(|err| HostError::io(format!("failed to create {}", dir.display()), err))?;
        let stamp = now_unix();
        let slug: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect();
        let slug = slug.trim_matches('-').to_string();
        let slug = if slug.is_empty() { "snapshot".to_string() } else { slug };
        let mut id = format!("{stamp}-{slug}");
        let mut n = 2;
        while dir.join(format!("{id}.kdenlive")).exists() {
            id = format!("{stamp}-{slug}-{n}");
            n += 1;
        }
        let path = dir.join(format!("{id}.kdenlive"));
        atomic_write(&path, xml.as_bytes())?;
        let meta = SnapshotMeta {
            id: id.clone(),
            name: name.to_string(),
            note: note.to_string(),
            revision,
            created_at: stamp,
        };
        atomic_write(
            &dir.join(format!("{id}.json")),
            serde_json::to_vec_pretty(&meta)
                .map_err(|err| HostError::Session(format!("failed to serialise snapshot meta: {err}")))?
                .as_slice(),
        )?;
        let _ = events::append_event(
            &self.dir,
            "session.snapshot",
            EventFields {
                revision: Some(revision),
                actor: Some("snapshot".into()),
                label: Some(format!("snapshot {name}")),
                transaction_id: None,
                approval_id: None,
                data: json!({ "snapshot_id": id, "bytes": xml.len() as u64 }),
            },
        );
        Ok(SnapshotInfo {
            id,
            name: name.to_string(),
            note: note.to_string(),
            revision,
            created_at: stamp,
            bytes: xml.len() as u64,
            path: path.display().to_string(),
        })
    }

    /// List saved snapshots, newest first.
    pub fn list_snapshots(&self) -> Result<Vec<SnapshotInfo>, HostError> {
        let dir = self.dir.join(SNAPSHOT_DIR);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(HostError::io(format!("failed to read {}", dir.display()), err)),
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("kdenlive") {
                continue;
            }
            let id = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let meta: Option<SnapshotMeta> = fs::read_to_string(dir.join(format!("{id}.json")))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok());
            let bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let (name, note, revision, created_at) = match meta {
                Some(m) => (m.name, m.note, m.revision, m.created_at),
                None => (id.clone(), String::new(), 0, 0),
            };
            out.push(SnapshotInfo {
                id,
                name,
                note,
                revision,
                created_at,
                bytes,
                path: path.display().to_string(),
            });
        }
        out.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(out)
    }

    /// Restore a snapshot as a new session directory. The current session is
    /// never mutated; the new session keeps the original `source_dir` so
    /// relative media references still resolve.
    pub fn restore_snapshot(&self, id: &str, out_dir: &Path) -> Result<Session, HostError> {
        let snapshots = self.list_snapshots()?;
        let snap = snapshots
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| HostError::Session(format!("snapshot '{id}' not found")))?;
        self.restore_from_project_file(Path::new(&snap.path), out_dir)
    }

    /// Reopen an archived backup from `backups/` (a rotating save backup or an
    /// autosave archived by recovery) as a new session directory with an empty
    /// journal that keeps the project revision recorded in the backup XML.
    /// The current session is never mutated; the new session keeps the
    /// original `source_dir` so relative media references still resolve.
    pub fn restore_backup(&self, name: &str, out_dir: &Path) -> Result<Session, HostError> {
        let plain = !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains('/')
            && !name.contains('\\')
            && !name.contains(':');
        if !plain {
            return Err(HostError::Session(format!(
                "invalid backup name '{name}' (expected a plain file name)"
            )));
        }
        let backup_path = self.dir.join(BACKUP_DIR).join(name);
        if !backup_path.is_file() {
            return Err(HostError::Session(format!(
                "backup '{name}' not found in {}",
                self.dir.join(BACKUP_DIR).display()
            )));
        }
        self.restore_from_project_file(&backup_path, out_dir)
    }

    /// Start a new session from an immutable project file (snapshot or
    /// archived backup), carrying over `source_dir` from this session.
    fn restore_from_project_file(
        &self,
        project_path: &Path,
        out_dir: &Path,
    ) -> Result<Session, HostError> {
        let restored = Session::init(project_path, out_dir)?;
        if let Some(source_dir) = self.source_dir() {
            let meta_path = out_dir.join(META_FILE);
            if let Ok(text) = fs::read_to_string(&meta_path) {
                if let Ok(mut meta) = serde_json::from_str::<SessionMeta>(&text) {
                    meta.source_dir = Some(source_dir.display().to_string());
                    atomic_write(
                        &meta_path,
                        serde_json::to_vec_pretty(&meta)
                            .map_err(|err| {
                                HostError::Session(format!(
                                    "failed to serialise restored session meta: {err}"
                                ))
                            })?
                            .as_slice(),
                    )?;
                }
            }
        }
        Ok(restored)
    }

    /// Files currently kept in the session's backup folder (rotating save
    /// backups and archived autosaves), sorted by name.
    pub fn list_backups(&self) -> Result<Vec<String>, HostError> {
        let dir = self.dir.join(BACKUP_DIR);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(HostError::io(format!("failed to read {}", dir.display()), err)),
        };
        let mut out: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.path().is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        Ok(out)
    }
}

/// List `(path, generation, is_ours)` for save backups of `stem` in `dir`.
/// Recognises both `<stem>.backup-NNNN.kdenlive` and files whose name starts
/// with `<stem>.backup-`.
fn list_save_backups(dir: &Path, stem: &str) -> Vec<(PathBuf, Option<u32>, bool)> {
    let prefix = format!("{stem}.backup-");
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) {
            continue;
        }
        let generation = name[prefix.len()..]
            .split('.')
            .next()
            .and_then(|digits| digits.parse::<u32>().ok());
        out.push((entry.path(), generation, true));
    }
    out
}

fn read_autosave_meta(dir: &Path) -> Result<Option<AutosaveMeta>, HostError> {
    let path = dir.join(AUTOSAVE_META_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let meta: AutosaveMeta = serde_json::from_str(&text).map_err(|err| {
                HostError::Session(format!("invalid {}: {err}", path.display()))
            })?;
            Ok(Some(meta))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(HostError::io(
            format!("failed to read {}", path.display()),
            err,
        )),
    }
}

/// Names of temporary files (`*.tmp-<pid>`) in `dir` from interrupted atomic
/// writes.
fn list_stale_temp_files(dir: &Path) -> Result<Vec<String>, HostError> {
    let mut out = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(err) => return Err(HostError::io(format!("failed to read {}", dir.display()), err)),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".tmp-") && entry.path().is_file() {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

/// Return the recorded commit when `tx` retries an idempotency key already in
/// the journal. A blank key is rejected and a different payload under the same
/// key is an error, matching the direct apply path.
fn replay_idempotent(
    state: &SessionState,
    tx: &Transaction,
) -> Result<Option<CommitResult>, HostError> {
    let Some(key) = tx.idempotency_key.as_deref().map(str::trim) else {
        return Ok(None);
    };
    if key.is_empty() {
        return Err(HostError::Session(
            "idempotency_key must not be empty".into(),
        ));
    }
    let Some(existing) = state
        .entries
        .iter()
        .find(|e| e.kind == EntryKind::Apply && e.idempotency_key.as_deref() == Some(key))
    else {
        return Ok(None);
    };
    let same_payload = existing.label == tx.label
        && existing.actor == tx.actor
        && existing.operations == tx.operations
        && existing.metadata == tx.metadata;
    if !same_payload {
        return Err(HostError::Session(format!(
            "idempotency key '{key}' was already used by journal entry {} for a different transaction",
            existing.seq
        )));
    }
    Ok(Some(CommitResult {
        entry: existing.clone(),
        undo_depth: state.engine.undo_stack().len(),
        redo_depth: state.engine.redo_stack().len(),
        duration_frames: project_duration(state.engine.project()).get(),
        idempotent_replay: true,
    }))
}

/// Append a `project.changed` event for a committed journal entry. Event-log
/// failures are reported on stderr but never fail an already-durable commit.
fn record_project_event(dir: &Path, entry: &JournalEntry, action: &str) {
    let fields = EventFields {
        revision: Some(entry.applied_revision),
        actor: Some(entry.actor.clone()),
        label: Some(entry.label.clone()),
        transaction_id: Some(entry.transaction_id.clone()),
        approval_id: entry.approval_id.clone(),
        data: json!({
            "action": action,
            "kind": entry.kind,
            "seq": entry.seq,
            "base_revision": entry.base_revision,
            "origin": entry.origin,
            "approved_by": entry.approved_by,
        }),
    };
    if let Err(err) = events::append_event(dir, "project.changed", fields) {
        eprintln!("warning: failed to append project.changed event: {err}");
    }
}

fn project_duration(project: &Project) -> Frame {
    let mut end = Frame::ZERO;
    for track in &project.sequence.tracks {
        for clip in &track.clips {
            let c_end = clip.end();
            if c_end > end {
                end = c_end;
            }
        }
    }
    end
}

/// Build the `.kdenlive` XML for `project` on top of the base document, and
/// prove it re-imports to the same typed model before anyone writes it out.
pub(crate) fn materialize(base_doc: &XmlDocument, project: &Project) -> Result<String, HostError> {
    let mut doc = base_doc.clone();
    sync_kdenlive(&mut doc, project)?;
    let xml = doc.serialize();
    let reimported = import_kdenlive(&xml)?;
    if !same_model(project, &reimported.project) {
        return Err(HostError::Session(format!(
            "materialised XML does not re-import to the same model ({})",
            describe_diff(project, &reimported.project)
        )));
    }
    Ok(xml)
}

/// Compare two projects for round-trip identity. The MLT producer id stored in
/// a bin source's `extra` (`widevideo:producer`) is a document binding assigned
/// on import (and by sync for newly added sources), not model state, so it is
/// ignored on both sides.
fn same_model(expected: &Project, actual: &Project) -> bool {
    fn strip(project: &Project) -> Project {
        let mut project = project.clone();
        for source in &mut project.bin {
            source.extra.remove("widevideo:producer");
        }
        project
    }
    expected == actual || strip(expected) == strip(actual)
}

fn describe_diff(expected: &Project, actual: &Project) -> String {
    let mut parts = Vec::new();
    if expected.revision != actual.revision {
        parts.push(format!(
            "revision {} vs {}",
            expected.revision, actual.revision
        ));
    }
    if expected.id != actual.id {
        parts.push(format!("project id {} vs {}", expected.id, actual.id));
    }
    if expected.sequence.tracks.len() != actual.sequence.tracks.len() {
        parts.push(format!(
            "tracks {} vs {}",
            expected.sequence.tracks.len(),
            actual.sequence.tracks.len()
        ));
    } else {
        for (a, b) in expected.sequence.tracks.iter().zip(&actual.sequence.tracks) {
            if a.id != b.id {
                parts.push(format!("track id {} vs {}", a.id, b.id));
                break;
            }
            if a.clips.len() != b.clips.len() {
                parts.push(format!(
                    "track {} clips {} vs {}",
                    a.id,
                    a.clips.len(),
                    b.clips.len()
                ));
            }
            for (ca, cb) in a.clips.iter().zip(&b.clips) {
                if ca != cb {
                    parts.push(format!(
                        "track {} clip (id {}, start {}, dur {}, in {}, source {:?}/{:?}) vs (id {}, start {}, dur {}, in {}, source {:?}/{:?})",
                        a.id,
                        ca.id,
                        ca.start.get(),
                        ca.duration.get(),
                        ca.source_in.get(),
                        ca.source_id,
                        ca.resource,
                        cb.id,
                        cb.start.get(),
                        cb.duration.get(),
                        cb.source_in.get(),
                        cb.source_id,
                        cb.resource
                    ));
                    break;
                }
            }
        }
    }
    if expected.bin != actual.bin {
        parts.push(format!(
            "bin {} vs {} sources",
            expected.bin.len(),
            actual.bin.len()
        ));
        for (a, b) in expected.bin.iter().zip(&actual.bin) {
            if a != b {
                parts.push(format!(
                    "source (id {}, service {}, resource {}, length {:?}, caption {:?}, hash {:?}, extra {:?}) vs (id {}, service {}, resource {}, length {:?}, caption {:?}, hash {:?}, extra {:?})",
                    a.id, a.service, a.resource, a.length, a.caption, a.hash, a.extra,
                    b.id, b.service, b.resource, b.length, b.caption, b.hash, b.extra
                ));
                break;
            }
        }
    }
    if parts.is_empty() {
        "field mismatch outside the timeline summary".into()
    } else {
        parts.join("; ")
    }
}

/// Write `bytes` via a temporary file in the same directory, then rename over
/// the destination, so readers never observe a partial file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), HostError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| HostError::io(format!("failed to create {}", parent.display()), err))?;
        }
    }
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp_name);
    {
        use std::io::Write;
        let mut file = fs::File::create(&tmp)
            .map_err(|err| HostError::io(format!("failed to create {}", tmp.display()), err))?;
        file.write_all(bytes)
            .map_err(|err| HostError::io(format!("failed to write {}", tmp.display()), err))?;
        file.sync_all()
            .map_err(|err| HostError::io(format!("failed to sync {}", tmp.display()), err))?;
    }
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        HostError::io(format!("failed to replace {}", path.display()), err)
    })
}

/// Convenience for callers that only need one operation.
pub fn single_op(label: &str, op: Operation) -> Transaction {
    Transaction::new(label, "cli", vec![op])
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::{Clip, TrackKind};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn corpus(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join(name)
    }

    fn fresh_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "widevideo-session-test-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn init_av(tag: &str) -> (PathBuf, Session) {
        let dir = fresh_dir(tag);
        let session = Session::init(&corpus("av.kdenlive"), &dir).unwrap();
        (dir, session)
    }

    #[test]
    fn split_undo_redo_across_reopen() {
        let (dir, session) = init_av("flow");
        let status = session.status().unwrap();
        assert_eq!(status.revision, 0);
        assert_eq!(status.tracks.len(), 4);
        assert_eq!(status.duration_frames, 500);
        let clip = status.tracks[2].clips[0].clone();
        assert_eq!(clip.duration, Frame(500));

        let split = Transaction::new(
            "split video at 100",
            "test",
            vec![Operation::SplitClip {
                track_id: "v1".into(),
                clip_id: clip.id.clone(),
                at: Frame(100),
                new_clip_id: "clip-right".into(),
            }],
        );
        let proposed = session.propose(&split).unwrap();
        assert!(proposed.valid, "{:?}", proposed.error);
        assert_eq!(session.history().unwrap().len(), 0, "propose must not journal");

        let commit = session.apply(split).unwrap();
        assert_eq!(commit.entry.seq, 1);
        assert_eq!(commit.entry.base_revision, 0);
        assert_eq!(commit.entry.applied_revision, 1);
        assert_eq!(commit.undo_depth, 1);
        assert_eq!(commit.duration_frames, 500);
        assert!(commit.entry.inverse_ops.len() >= 2);

        // Journal is append-only.
        let journal_after_first = fs::read(dir.join(JOURNAL_FILE)).unwrap();

        // Reopen from disk; state must match.
        let reopened = Session::open(&dir).unwrap();
        let st = reopened.status().unwrap();
        assert_eq!(st.revision, 1);
        assert_eq!(st.tracks[2].clips.len(), 2);
        assert_eq!(st.tracks[2].clips[0].duration, Frame(100));
        assert_eq!(st.tracks[2].clips[1].id, "clip-right");
        assert_eq!(st.tracks[2].clips[1].start, Frame(100));
        assert_eq!(st.tracks[2].clips[1].duration, Frame(400));
        assert_eq!(st.tracks[2].clips[1].source_in, Frame(100));

        let undone = reopened.undo("test").unwrap();
        assert_eq!(undone.entry.seq, 2);
        assert_eq!(undone.entry.kind, EntryKind::Undo);
        assert_eq!(undone.entry.applied_revision, 2);
        assert_eq!(undone.undo_depth, 0);
        assert_eq!(undone.redo_depth, 1);
        assert_eq!(undone.duration_frames, 500);
        let journal_after_undo = fs::read(dir.join(JOURNAL_FILE)).unwrap();
        assert!(journal_after_undo.starts_with(&journal_after_first));

        let after_undo = Session::open(&dir).unwrap().status().unwrap();
        assert_eq!(after_undo.revision, 2);
        assert_eq!(after_undo.tracks[2].clips.len(), 1);
        assert_eq!(after_undo.tracks[2].clips[0].duration, Frame(500));

        let redone = Session::open(&dir).unwrap().redo("test").unwrap();
        assert_eq!(redone.entry.seq, 3);
        assert_eq!(redone.entry.kind, EntryKind::Redo);
        assert_eq!(redone.undo_depth, 1);
        assert_eq!(redone.redo_depth, 0);
        let after_redo = Session::open(&dir).unwrap().status().unwrap();
        assert_eq!(after_redo.revision, 3);
        assert_eq!(after_redo.tracks[2].clips.len(), 2);
        assert_eq!(after_redo.tracks[2].clips[1].id, "clip-right");

        // History keeps all three entries in order.
        let history = Session::open(&dir).unwrap().history().unwrap();
        assert_eq!(history.len(), 3);
        let kinds: Vec<EntryKind> = history.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, vec![EntryKind::Apply, EntryKind::Undo, EntryKind::Redo]);
        // The redo step re-applies exactly the inverse of the undo step, and
        // its own inverse is the undo step's operations again.
        assert_eq!(history[2].operations, history[1].inverse_ops);
        assert_eq!(history[2].inverse_ops, history[1].operations);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_transaction_is_rejected_without_side_effects() {
        let (dir, session) = init_av("stale");
        let clip = session.status().unwrap().tracks[2].clips[0].clone();
        let tx = |base: u64| {
            let mut tx = Transaction::new(
                "split",
                "test",
                vec![Operation::SplitClip {
                    track_id: "v1".into(),
                    clip_id: clip.id.clone(),
                    at: Frame(50),
                    new_clip_id: format!("r{base}"),
                }],
            );
            tx.base_revision = Some(base);
            tx
        };
        session.apply(tx(0)).unwrap();
        let journal_before = fs::read(dir.join(JOURNAL_FILE)).unwrap();
        let working_before = fs::read(dir.join(WORKING_FILE)).unwrap();

        // Stale base_revision: propose reports invalid, apply errors, nothing changes.
        let proposal = session.propose(&tx(0)).unwrap();
        assert!(!proposal.valid);
        assert!(proposal.error.as_deref().unwrap_or("").contains("revision conflict"));
        let err = session.apply(tx(0)).unwrap_err().to_string();
        assert!(err.contains("revision conflict"), "{err}");

        // Invalid operation (split outside the clip) is rejected too.
        let mut bad = Transaction::new(
            "bad split",
            "test",
            vec![Operation::SplitClip {
                track_id: "v1".into(),
                clip_id: clip.id.clone(),
                at: Frame(5000),
                new_clip_id: "nope".into(),
            }],
        );
        bad.base_revision = Some(1);
        let err = session.apply(bad).unwrap_err().to_string();
        assert!(err.contains("strictly inside"), "{err}");

        assert_eq!(fs::read(dir.join(JOURNAL_FILE)).unwrap(), journal_before);
        assert_eq!(fs::read(dir.join(WORKING_FILE)).unwrap(), working_before);
        let st = session.status().unwrap();
        assert_eq!(st.revision, 1);
        assert_eq!(st.journal_entries, 1);
        assert_eq!(st.duration_frames, 500);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_step_edit_materialises_valid_project() {
        let (dir, session) = init_av("multi");
        let status = session.status().unwrap();
        let a2 = status.tracks[1].clips[0].clone();
        let v1 = status.tracks[2].clips[0].clone();
        let bin_source = {
            // Any bin source works; blipflash is the av fixture's only one.
            let state = session.state().unwrap();
            state.engine.project().bin[0].id.clone()
        };

        session
            .apply(Transaction::new(
                "trim audio",
                "test",
                vec![Operation::TrimClip {
                    track_id: "a2".into(),
                    clip_id: a2.id.clone(),
                    start: Frame(5),
                    duration: Frame(20),
                    source_in: Frame(10),
                }],
            ))
            .unwrap();
        session
            .apply(Transaction::new(
                "split and move",
                "test",
                vec![
                    Operation::SplitClip {
                        track_id: "v1".into(),
                        clip_id: v1.id.clone(),
                        at: Frame(100),
                        new_clip_id: "right".into(),
                    },
                    Operation::MoveClip {
                        from_track: "v1".into(),
                        clip_id: "right".into(),
                        to_track: "v2".into(),
                        start: Frame(0),
                    },
                ],
            ))
            .unwrap();
        session
            .apply(Transaction::new(
                "add title track",
                "test",
                vec![
                    Operation::AddTrack {
                        track: Track {
                            id: "v3".into(),
                            kind: TrackKind::Video,
                            name: "Titles".into(),
                            muted: false,
                            hidden: false,
                            locked: false,
                            height: 50,
                            clips: Vec::new(),
                            effects: Vec::new(),
                        },
                    },
                    Operation::AddClip {
                        track_id: "v3".into(),
                        clip: Clip {
                            id: "title".into(),
                            source_id: Some(bin_source),
                            resource: None,
                            start: Frame(30),
                            duration: Frame(15),
                            source_in: Frame(0),
                            speed: 1.0,
                            effects: Vec::new(),
                            label: None,
                            color: None,
                        },
                    },
                ],
            ))
            .unwrap();

        let st = session.status().unwrap();
        assert_eq!(st.revision, 3);
        assert_eq!(st.journal_entries, 3);
        assert_eq!(st.undo_depth, 3);
        // v1 keeps 100 frames; the 400-frame right half moved to v2 starts at
        // frame 0, so the timeline is 400 frames long.
        assert_eq!(st.duration_frames, 400);
        let ids: Vec<&str> = st.tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "a2", "v1", "v2", "v3"]);
        assert_eq!(st.tracks[1].clips[0].start, Frame(5));
        assert_eq!(st.tracks[1].clips[0].duration, Frame(20));
        assert_eq!(st.tracks[1].clips[0].source_in, Frame(10));
        assert_eq!(st.tracks[2].clips.len(), 1);
        assert_eq!(st.tracks[3].clips.len(), 1);
        assert_eq!(st.tracks[3].clips[0].start, Frame(0));
        assert_eq!(st.tracks[3].clips[0].duration, Frame(400));
        assert_eq!(st.tracks[4].clips.len(), 1);

        // The materialised working file is a normal project: inspect/import it.
        let working = fs::read_to_string(session.working_path()).unwrap();
        let imported = import_kdenlive(&working).unwrap();
        assert_eq!(imported.project, *session.state().unwrap().engine.project());
        assert!(working.contains("name=\"kdenlive:trackname\">Titles</property>"));
        // Unknown original metadata is still intact.
        assert!(working.contains("name=\"set.test_image\""));

        // Saving to another path produces the same bytes.
        let out = dir.join("export").join("cut.kdenlive");
        let saved = session.save(&out).unwrap();
        assert_eq!(saved.revision, 3);
        assert_eq!(saved.journal_entries, 3);
        assert_eq!(fs::read_to_string(&out).unwrap(), working);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_journal_or_replaced_base_is_detected() {
        let (dir, session) = init_av("corrupt");
        let clip = session.status().unwrap().tracks[2].clips[0].clone();
        session
            .apply(Transaction::new(
                "split",
                "test",
                vec![Operation::SplitClip {
                    track_id: "v1".into(),
                    clip_id: clip.id,
                    at: Frame(100),
                    new_clip_id: "right".into(),
                }],
            ))
            .unwrap();

        // Editing a recorded operation breaks replay verification.
        let journal_path = dir.join(JOURNAL_FILE);
        let original = fs::read_to_string(&journal_path).unwrap();
        let tampered = original.replace("\"new_clip_id\":\"right\"", "\"new_clip_id\":\"evil\"");
        assert_ne!(original, tampered);
        fs::write(&journal_path, &tampered).unwrap();
        let err = Session::open(&dir).unwrap().status().unwrap_err().to_string();
        assert!(err.contains("entry 1"), "{err}");

        // Restore the journal; replace the base with a different fixture.
        fs::write(&journal_path, &original).unwrap();
        assert!(Session::open(&dir).unwrap().status().is_ok());
        fs::copy(corpus("clip-ids.kdenlive"), dir.join(BASE_FILE)).unwrap();
        let err = Session::open(&dir).unwrap().status().unwrap_err().to_string();
        assert!(err.contains("entry 1"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_refuses_existing_session_and_non_kdenlive_input() {
        let (dir, _session) = init_av("init");
        let err = Session::init(&corpus("av.kdenlive"), &dir).unwrap_err().to_string();
        assert!(err.contains("already exists"), "{err}");
        let bad = fresh_dir("bad");
        fs::create_dir_all(&bad).unwrap();
        let bad_file = bad.join("not-a-project.kdenlive");
        fs::write(&bad_file, b"<html/>").unwrap();
        let err = Session::init(&bad_file, &bad.join("session"))
            .unwrap_err()
            .to_string();
        assert!(!err.is_empty());
        assert!(!bad.join("session").join(JOURNAL_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&bad);
    }

    #[test]
    fn saved_project_reimports_and_resaves_identically() {
        let (dir, session) = init_av("reimport");
        let tx = Transaction::new(
            "split, trim, move",
            "test",
            vec![
                Operation::SplitClip {
                    track_id: "v1".into(),
                    clip_id: "c2-2".into(),
                    at: Frame(100),
                    new_clip_id: "right".into(),
                },
                Operation::TrimClip {
                    track_id: "a2".into(),
                    clip_id: "c2".into(),
                    start: Frame(5),
                    duration: Frame(20),
                    source_in: Frame(10),
                },
                Operation::MoveClip {
                    from_track: "v1".into(),
                    clip_id: "right".into(),
                    to_track: "v2".into(),
                    start: Frame(0),
                },
            ],
        );
        let commit = session.apply(tx).unwrap();
        assert_eq!(commit.duration_frames, 400);

        let cut = dir.join("cut.kdenlive");
        let saved = session.save(&cut).unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(fs::read(dir.join(WORKING_FILE)).unwrap(), fs::read(&cut).unwrap());

        // A fresh session starts from the saved project (revision persists in
        // the XML) and re-emitting it must be byte-for-byte identical, which
        // proves the codec round trip is lossless for this edit.
        let reimport_dir = fresh_dir("reimport-second");
        let reimported = Session::init(&cut, &reimport_dir).unwrap();
        let status = reimported.status().unwrap();
        assert_eq!(status.revision, 1);
        assert_eq!(status.duration_frames, 400);
        assert_eq!(status.tracks[2].clips.len(), 1);
        assert_eq!(status.tracks[2].clips[0].duration, Frame(100));
        assert_eq!(status.tracks[3].clips.len(), 1);
        assert_eq!(status.tracks[3].clips[0].id, "right");
        assert_eq!(status.tracks[3].clips[0].duration, Frame(400));
        assert_eq!(status.tracks[1].clips[0].start, Frame(5));
        assert_eq!(status.tracks[1].clips[0].source_in, Frame(10));
        let reencoded = reimport_dir.join("reencoded.kdenlive");
        reimported.save(&reencoded).unwrap();
        assert_eq!(fs::read(&cut).unwrap(), fs::read(&reencoded).unwrap());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&reimport_dir);
    }

    #[test]
    fn idempotency_key_makes_retries_safe() {
        let (dir, session) = init_av("idem");
        let tx = Transaction::new(
            "split video at 100",
            "agent",
            vec![Operation::SplitClip {
                track_id: "v1".into(),
                clip_id: "c2-2".into(),
                at: Frame(100),
                new_clip_id: "right".into(),
            }],
        )
        .with_idempotency_key("cut-001");

        let first = session.apply(tx.clone()).unwrap();
        assert!(!first.idempotent_replay);
        assert_eq!(first.entry.seq, 1);
        assert_eq!(first.entry.idempotency_key.as_deref(), Some("cut-001"));
        let journal_after_first = fs::read(session.journal_path()).unwrap();

        // A retry after a "lost" response — even today's programming mistake of
        // re-sending the same base_revision — returns the original commit and
        // changes nothing.
        let retry = session.apply(tx.clone()).unwrap();
        assert!(retry.idempotent_replay);
        assert_eq!(retry.entry, first.entry);
        assert_eq!(retry.undo_depth, 1);
        assert_eq!(retry.duration_frames, first.duration_frames);
        assert_eq!(fs::read(session.journal_path()).unwrap(), journal_after_first);
        assert_eq!(session.status().unwrap().revision, 1);

        // Same key with a different payload is refused, not treated as a retry.
        let mut different = tx.clone();
        different.operations = vec![Operation::SplitClip {
            track_id: "v1".into(),
            clip_id: "c2-2".into(),
            at: Frame(250),
            new_clip_id: "other".into(),
        }];
        let err = session.apply(different).unwrap_err().to_string();
        assert!(err.contains("idempotency key"), "{err}");
        assert_eq!(session.status().unwrap().revision, 1);
        assert_eq!(fs::read(session.journal_path()).unwrap(), journal_after_first);

        // Blank keys are rejected rather than silently ignored.
        let blank = Transaction::new(
            "split video at 200",
            "agent",
            vec![Operation::SplitClip {
                track_id: "v1".into(),
                clip_id: "c2-2".into(),
                at: Frame(200),
                new_clip_id: "blank".into(),
            }],
        )
        .with_idempotency_key("   ");
        assert!(session.apply(blank).is_err());
        assert_eq!(session.status().unwrap().revision, 1);

        // Undo, then replay the original key: the recorded commit is returned
        // (it is the same journal entry) but nothing is re-applied or appended.
        session.undo("human").unwrap();
        let journal_after_undo = fs::read(session.journal_path()).unwrap();
        let mut after_undo = tx.clone();
        after_undo.base_revision = Some(2);
        let replay = session.apply(after_undo).unwrap();
        assert!(replay.idempotent_replay);
        assert_eq!(replay.entry.seq, 1);
        assert_eq!(replay.undo_depth, 0);
        assert_eq!(replay.redo_depth, 1);
        assert_eq!(fs::read(session.journal_path()).unwrap(), journal_after_undo);
        assert_eq!(session.status().unwrap().revision, 2);

        // A fresh key behaves normally and the journal replay still validates
        // keys (unique, apply-only).
        let second = Transaction::new(
            "split video at 200",
            "agent",
            vec![Operation::SplitClip {
                track_id: "v1".into(),
                clip_id: "c2-2".into(),
                at: Frame(200),
                new_clip_id: "second".into(),
            }],
        )
        .with_idempotency_key("cut-002");
        let committed = session.apply(second).unwrap();
        assert!(!committed.idempotent_replay);
        assert_eq!(committed.entry.seq, 3);
        assert_eq!(session.status().unwrap().revision, 3);
        let entries = session.history().unwrap();
        assert_eq!(entries[0].idempotency_key.as_deref(), Some("cut-001"));
        assert_eq!(entries[1].idempotency_key, None);
        assert_eq!(entries[2].idempotency_key.as_deref(), Some("cut-002"));

        // Tampering the journal to duplicate a key is detected on replay.
        let original = fs::read_to_string(session.journal_path()).unwrap();
        let tampered = original.replace(
            "\"idempotency_key\":\"cut-002\"",
            "\"idempotency_key\":\"cut-001\"",
        );
        assert_ne!(original, tampered, "test must actually change the journal");
        fs::write(session.journal_path(), tampered).unwrap();
        let err = session.status().unwrap_err().to_string();
        assert!(err.contains("reuses idempotency key"), "{err}");
        fs::write(session.journal_path(), &original).unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    fn split_tx(clip: &str, at: i64, new_id: &str) -> Transaction {
        Transaction::new(
            "split",
            "test",
            vec![Operation::SplitClip {
                track_id: "v1".into(),
                clip_id: clip.into(),
                at: Frame(at),
                new_clip_id: new_id.into(),
            }],
        )
    }

    #[test]
    fn torn_journal_tail_is_ignored_and_repaired() {
        let (dir, session) = init_av("torn");
        let clip = session.status().unwrap().tracks[2].clips[0].clone();
        session
            .apply(split_tx(&clip.id, 100, "right"))
            .unwrap();
        let clean = fs::read(session.journal_path()).unwrap();

        // Simulate a crash in the middle of a second append: a partial JSON
        // line without a terminating newline.
        let torn = b"{\"seq\":2,\"kind\":\"apply\",\"label\":\"half";
        let mut bytes = clean.clone();
        bytes.extend_from_slice(torn);
        fs::write(session.journal_path(), &bytes).unwrap();

        // The committed entry still replays; the torn tail is only reported.
        let status = session.status().unwrap();
        assert_eq!(status.revision, 1);
        assert_eq!(status.journal_entries, 1);
        let pending = session.pending_recovery().unwrap();
        assert!(pending.pending);
        assert_eq!(pending.torn_journal_bytes, torn.len());
        assert!(!pending.working_stale);

        // A new commit must not append after garbage: it cleans the tail first.
        let recovered = session.recover().unwrap();
        assert!(recovered.recovered, "{recovered:?}");
        assert_eq!(recovered.torn_journal_bytes, torn.len());
        assert_eq!(recovered.journal_entries, 1);
        assert!(!recovered.working_rewritten);
        assert_eq!(fs::read(session.journal_path()).unwrap(), clean);

        let commit = session.apply(split_tx("right", 200, "tail")).unwrap();
        assert_eq!(commit.entry.seq, 2);
        assert_eq!(session.status().unwrap().revision, 2);
        let again = session.recover().unwrap();
        assert!(!again.recovered, "{again:?}");
        assert!(again.detail.contains("already clean"), "{}", again.detail);

        // A malformed *terminated* line in the middle is still corruption.
        let full = fs::read(session.journal_path()).unwrap();
        let first_line_end = full.iter().position(|b| *b == b'\n').unwrap() + 1;
        let mut corrupt = full[..first_line_end].to_vec();
        corrupt.extend_from_slice(b"not a journal entry\n");
        fs::write(session.journal_path(), &corrupt).unwrap();
        let err = session.recover().unwrap_err().to_string();
        assert!(err.contains("cannot recover"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_bounded_rotating_backups() {
        let (dir, session) = init_av("backup");
        let clip = session.status().unwrap().tracks[2].clips[0].clone();
        let out = dir.join("export").join("cut.kdenlive");
        fs::create_dir_all(out.parent().unwrap()).unwrap();

        // First save has nothing to back up.
        let first = session.save(&out).unwrap();
        assert!(first.backup.is_none(), "{first:?}");
        let mut previous_contents = vec![fs::read(&out).unwrap()];

        // Each later save rotates the previous bytes into backups/. Splitting
        // the current right-hand piece at a rising frame always succeeds and
        // changes the materialised XML.
        let mut current = clip.id.clone();
        let mut at = 100i64;
        for step in 1..=7usize {
            let before = fs::read(&out).unwrap();
            let new_id = format!("piece-{step}");
            let commit = session.apply(split_tx(&current, at, &new_id)).unwrap();
            current = new_id;
            at += 20;
            assert_eq!(commit.entry.seq, step as u64);
            let saved = session.save(&out).unwrap();
            let backup = saved.backup.expect("second and later saves rotate a backup");
            assert_eq!(fs::read(&backup).unwrap(), before, "backup holds the pre-save bytes");
            previous_contents.push(before);
        }

        let backup_dir = dir.join(BACKUP_DIR);
        let mut names: Vec<String> = fs::read_dir(&backup_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), MAX_SAVE_BACKUPS, "{names:?}");
        // Oldest generations were pruned; the newest backup is generation 7.
        assert!(names.contains(&"cut.backup-0007.kdenlive".to_string()), "{names:?}");
        assert!(!names.contains(&"cut.backup-0001.kdenlive".to_string()), "{names:?}");
        let newest = fs::read(backup_dir.join("cut.backup-0007.kdenlive")).unwrap();
        assert_eq!(newest, *previous_contents.last().unwrap());
        // Backups never leak into the output directory.
        let siblings: Vec<String> = fs::read_dir(out.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(siblings, vec!["cut.kdenlive".to_string()], "{siblings:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosave_is_idempotent_and_recovery_archives_leftovers() {
        let (dir, session) = init_av("autosave");
        let clip = session.status().unwrap().tracks[2].clips[0].clone();

        let export = dir.join("export").join("check.kdenlive");
        session.save(&export).unwrap();
        let first = session.autosave().unwrap();
        assert!(first.written, "{first:?}");
        assert_eq!(first.revision, 0);
        assert_eq!(first.previous_revision, None);
        // The snapshot is the materialised project at the current revision
        // (not the untouched base bytes that `working.kdenlive` starts as).
        assert_eq!(
            fs::read_to_string(dir.join(AUTOSAVE_FILE)).unwrap(),
            fs::read_to_string(&export).unwrap()
        );
        let events_before_second = fs::read_to_string(dir.join("events.jsonl")).unwrap();
        // Nothing changed: no rewrite, no new timestamp, no new event.
        let again = session.autosave().unwrap();
        assert!(!again.written, "{again:?}");
        assert_eq!(again.timestamp, first.timestamp);
        assert_eq!(
            fs::read_to_string(dir.join("events.jsonl")).unwrap(),
            events_before_second
        );

        // An edit makes the next autosave write the new revision.
        session.apply(split_tx(&clip.id, 100, "right")).unwrap();
        let third = session.autosave().unwrap();
        assert!(third.written);
        assert_eq!(third.revision, 1);
        assert_eq!(third.previous_revision, Some(0));
        let meta: AutosaveMeta =
            serde_json::from_str(&fs::read_to_string(dir.join(AUTOSAVE_META_FILE)).unwrap()).unwrap();
        assert_eq!(meta.revision, 1);
        assert_eq!(meta.journal_entries, 1);

        // The journal is ahead of nothing: autosave matches the replayed rev 1.
        let pending = session.pending_recovery().unwrap();
        assert!(pending.pending);
        assert!(pending.autosave_current);
        assert!(!pending.working_stale);
        assert!(pending.note.contains("autosave at revision 1"), "{}", pending.note);

        // Recover archives the leftover autosave into backups/ and clears it.
        let recovered = session.recover().unwrap();
        assert!(recovered.recovered, "{recovered:?}");
        assert_eq!(recovered.autosave_revision, Some(1));
        let archived = recovered.autosave_archived.expect("autosave archived");
        assert!(Path::new(&archived).exists(), "{archived}");
        assert!(!dir.join(AUTOSAVE_FILE).exists());
        assert!(!dir.join(AUTOSAVE_META_FILE).exists());
        assert_eq!(session.status().unwrap().revision, 1);
        let clean = session.pending_recovery().unwrap();
        assert!(!clean.pending, "{clean:?}");
        assert!(clean.note.contains("clean"), "{}", clean.note);

        // A real save clears any autosave markers too.
        session.autosave().unwrap();
        let out = dir.join("export").join("cut.kdenlive");
        session.save(&out).unwrap();
        assert!(!dir.join(AUTOSAVE_FILE).exists());
        assert!(!dir.join(AUTOSAVE_META_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recover_rewrites_stale_working_copy_and_clears_temp_files() {
        let (dir, session) = init_av("recover");
        let clip = session.status().unwrap().tracks[2].clips[0].clone();
        session.apply(split_tx(&clip.id, 100, "right")).unwrap();
        let expected_working = fs::read_to_string(session.working_path()).unwrap();

        // Simulate: working.kdenlive lost (or stale), a temp file from an
        // interrupted atomic write left behind, and an out-of-date autosave.
        fs::remove_file(session.working_path()).unwrap();
        fs::write(session.working_path(), "stale").unwrap();
        let stale_temp = dir.join("working.kdenlive.tmp-99999");
        fs::write(&stale_temp, b"partial").unwrap();
        fs::write(
            dir.join(AUTOSAVE_META_FILE),
            br#"{"revision":0,"journal_entries":0,"timestamp":1,"name":"old"}"#,
        )
        .unwrap();
        fs::write(dir.join(AUTOSAVE_FILE), b"<old autosave/>").unwrap();

        let pending = session.pending_recovery().unwrap();
        assert!(pending.pending);
        assert!(pending.working_stale);
        assert!(pending.stale_temp_files.contains(&"working.kdenlive.tmp-99999".to_string()));
        assert_eq!(pending.autosave.as_ref().map(|m| m.revision), Some(0));

        let recovered = session.recover().unwrap();
        assert!(recovered.recovered, "{recovered:?}");
        assert!(recovered.working_rewritten);
        assert!(recovered.working_was_stale);
        assert_eq!(recovered.stale_temp_files, vec!["working.kdenlive.tmp-99999".to_string()]);
        assert_eq!(recovered.revision, 1, "recovery follows the journal, never the older autosave");
        assert_eq!(recovered.autosave_revision, Some(0));
        assert!(recovered.detail.contains("working.kdenlive"), "{}", recovered.detail);
        assert!(!stale_temp.exists());
        assert_eq!(fs::read_to_string(session.working_path()).unwrap(), expected_working);
        assert!(recovered.autosave_archived.unwrap().contains("autosave-rev-0"));

        // A recovered session opens and keeps editing normally.
        let status = Session::open(&dir).unwrap().status().unwrap();
        assert_eq!(status.revision, 1);
        assert_eq!(status.tracks[2].clips.len(), 2);
        assert_eq!(session.apply(split_tx("right", 200, "tail")).unwrap().entry.seq, 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
