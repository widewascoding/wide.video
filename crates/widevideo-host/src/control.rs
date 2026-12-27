//! Hybrid AI control plane: caller identity, permission modes, approvals and
//! scoped tokens.
//!
//! The control plane sits between transports (CLI, IPC, MCP) and the session
//! journal. It decides whether an edit commits immediately or is queued for a
//! human approval, and records who requested it, who approved it and under
//! which mode.

use crate::error::HostError;
use crate::events::{self, EventFields};
use crate::journal::now_unix;
use crate::session::atomic_write;
use widevideo_core::{Operation, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

pub const CONTROL_FORMAT: &str = "widevideo-control/1";
pub const APPROVALS_FORMAT: &str = "widevideo-approvals/1";
pub const TOKENS_FORMAT: &str = "widevideo-tokens/1";
const CONTROL_FILE: &str = "control.json";
const APPROVALS_FILE: &str = "approvals.json";
const TOKENS_FILE: &str = "tokens.json";

/// Who originated an action. Human actors commit directly; AI actors are
/// subject to the session permission mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    #[default]
    Human,
    Ai,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Human => "human",
            Origin::Ai => "ai",
        }
    }

    /// Heuristic used for transports without an explicit caller identity
    /// (notably the CLI). Actors that look like AI/agent clients are treated as
    /// AI; everything else is human.
    pub fn classify_actor(actor: &str) -> Self {
        let lower = actor.trim().to_ascii_lowercase();
        let looks_ai = lower.starts_with("ai")
            || lower.starts_with("agent")
            || lower.starts_with("mcp")
            || lower.starts_with("bot")
            || lower.starts_with("assistant")
            || lower.starts_with("llm")
            || lower.contains(":agent")
            || lower.contains(":ai");
        if looks_ai {
            Origin::Ai
        } else {
            Origin::Human
        }
    }
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Capability scopes carried by IPC tokens and callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Observe,
    Edit,
    Render,
    Export,
    Admin,
}

impl Scope {
    pub const ALL: [Scope; 5] = [
        Scope::Observe,
        Scope::Edit,
        Scope::Render,
        Scope::Export,
        Scope::Admin,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Observe => "observe",
            Scope::Edit => "edit",
            Scope::Render => "render",
            Scope::Export => "export",
            Scope::Admin => "admin",
        }
    }

    pub fn parse(text: &str) -> Option<Scope> {
        match text.trim().to_ascii_lowercase().as_str() {
            "observe" => Some(Scope::Observe),
            "edit" => Some(Scope::Edit),
            "render" => Some(Scope::Render),
            "export" => Some(Scope::Export),
            "admin" => Some(Scope::Admin),
            _ => None,
        }
    }
}

/// Identity and capabilities of the client making a host call.
#[derive(Debug, Clone)]
pub struct Caller {
    pub actor: String,
    pub origin: Origin,
    pub scopes: Vec<Scope>,
}

impl Caller {
    /// The local owner (in-process CLI/desktop, discovery-token IPC): human
    /// and allowed to do everything.
    pub fn owner() -> Self {
        Self {
            actor: "owner".into(),
            origin: Origin::Human,
            scopes: Scope::ALL.to_vec(),
        }
    }

    /// The MCP adapter is an AI client: it may observe, edit, render and export
    /// inside the session, but it cannot approve its own requests or change
    /// tokens/mode.
    pub fn mcp() -> Self {
        Self {
            actor: "mcp".into(),
            origin: Origin::Ai,
            scopes: vec![
                Scope::Observe,
                Scope::Edit,
                Scope::Render,
                Scope::Export,
            ],
        }
    }

    pub fn has(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    pub fn require(&self, scope: Scope) -> Result<(), String> {
        if self.has(scope) {
            Ok(())
        } else {
            Err(format!(
                "caller '{}' lacks the '{}' scope",
                self.actor,
                scope.as_str()
            ))
        }
    }
}

/// Session permission mode for AI callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    /// Every AI transaction is queued for human approval.
    SuggestOnly,
    /// Default: non-destructive AI edits commit directly, destructive ones
    /// (and overwriting an existing export) need approval.
    #[default]
    CoEdit,
    /// AI edits commit directly within the session's audit history.
    Autonomous,
}

impl SessionMode {
    pub const ALL: [SessionMode; 3] = [
        SessionMode::SuggestOnly,
        SessionMode::CoEdit,
        SessionMode::Autonomous,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SessionMode::SuggestOnly => "suggest_only",
            SessionMode::CoEdit => "co_edit",
            SessionMode::Autonomous => "autonomous",
        }
    }

    pub fn parse(text: &str) -> Option<SessionMode> {
        match text.trim().to_ascii_lowercase().as_str() {
            "suggest_only" | "suggest-only" => Some(SessionMode::SuggestOnly),
            "co_edit" | "co-edit" => Some(SessionMode::CoEdit),
            "autonomous" => Some(SessionMode::Autonomous),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ControlFile {
    format: String,
    mode: SessionMode,
    /// Off by default: prompt text/hash metadata on transactions is rejected
    /// unless the user explicitly enables it for this session.
    #[serde(default)]
    prompt_logging: bool,
}

/// Create the control-plane files for a new session (idempotent).
pub fn init_control(dir: &Path) -> Result<(), HostError> {
    let path = dir.join(CONTROL_FILE);
    if !path.exists() {
        let control = ControlFile {
            format: CONTROL_FORMAT.into(),
            mode: SessionMode::default(),
            prompt_logging: false,
        };
        write_json(&path, &control)?;
    }
    let approvals = dir.join(APPROVALS_FILE);
    if !approvals.exists() {
        write_json(
            &approvals,
            &ApprovalsFile {
                format: APPROVALS_FORMAT.into(),
                next_id: 1,
                approvals: Vec::new(),
            },
        )?;
    }
    let tokens = dir.join(TOKENS_FILE);
    if !tokens.exists() {
        write_json(
            &tokens,
            &TokensFile {
                format: TOKENS_FORMAT.into(),
                next_id: 1,
                tokens: Vec::new(),
            },
        )?;
    }
    events::ensure_events(dir)?;
    Ok(())
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), HostError> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|err| HostError::Session(format!("failed to serialise {}: {err}", path.display())))?;
    atomic_write(path, &bytes)
}

// ---------------------------------------------------------------------------
// Permission mode
// ---------------------------------------------------------------------------

fn read_control(dir: &Path) -> Result<ControlFile, HostError> {
    let path = dir.join(CONTROL_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ControlFile {
                format: CONTROL_FORMAT.into(),
                mode: SessionMode::default(),
                prompt_logging: false,
            });
        }
        Err(err) => return Err(HostError::io(format!("failed to read {}", path.display()), err)),
    };
    let control: ControlFile = serde_json::from_str(&text)
        .map_err(|err| HostError::Session(format!("invalid {}: {err}", path.display())))?;
    if control.format != CONTROL_FORMAT {
        return Err(HostError::Session(format!(
            "unsupported control format '{}' in {}",
            control.format,
            path.display()
        )));
    }
    Ok(control)
}

fn write_control(dir: &Path, control: &ControlFile) -> Result<(), HostError> {
    write_json(&dir.join(CONTROL_FILE), control)
}

pub fn read_mode(dir: &Path) -> Result<SessionMode, HostError> {
    Ok(read_control(dir)?.mode)
}

pub fn write_mode(dir: &Path, mode: SessionMode) -> Result<SessionMode, HostError> {
    let mut control = read_control(dir)?;
    let previous = control.mode;
    control.mode = mode;
    write_control(dir, &control)?;
    if previous != mode {
        events::append_event(
            dir,
            "session.mode_changed",
            EventFields {
                actor: Some("owner".into()),
                data: json!({ "previous": previous, "mode": mode }),
                ..Default::default()
            },
        )?;
    }
    Ok(previous)
}

/// Whether prompt text/hash metadata may be stored in the journal.
pub fn read_prompt_logging(dir: &Path) -> Result<bool, HostError> {
    Ok(read_control(dir)?.prompt_logging)
}

/// Enable or disable prompt metadata logging. Returns the previous value.
pub fn write_prompt_logging(dir: &Path, enabled: bool) -> Result<bool, HostError> {
    let mut control = read_control(dir)?;
    let previous = control.prompt_logging;
    control.prompt_logging = enabled;
    write_control(dir, &control)?;
    if previous != enabled {
        events::append_event(
            dir,
            "session.policy_changed",
            EventFields {
                actor: Some("owner".into()),
                data: json!({ "prompt_logging": enabled }),
                ..Default::default()
            },
        )?;
    }
    Ok(previous)
}

/// Metadata keys that carry prompt text or a prompt hash. They are only
/// accepted when prompt logging is enabled for the session.
pub fn prompt_metadata_keys(metadata: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    metadata
        .keys()
        .filter(|key| {
            let lower = key.to_ascii_lowercase();
            lower == "prompt" || lower == "prompt_hash" || lower == "prompt_text"
        })
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// Destructive-operation classification
// ---------------------------------------------------------------------------

/// Return a human-readable reason when a transaction contains an operation
/// that deletes or overwrites project content and therefore needs approval in
/// `co_edit` mode. Trims, moves, splits, additions and property edits are
/// treated as non-destructive (all are reversible through the journal).
pub fn destructive_reason(operations: &[Operation]) -> Option<String> {
    for op in operations {
        let reason = match op {
            Operation::RemoveTrack { track_id } => format!("removes track '{track_id}'"),
            Operation::RemoveClip { track_id, clip_id }
            | Operation::LiftClip { track_id, clip_id }
            | Operation::ExtractClip { track_id, clip_id } => {
                format!("deletes clip '{clip_id}' from track '{track_id}'")
            }
            Operation::OverwriteClip { track_id, clip } => {
                format!("overwrites content on track '{track_id}' with clip '{}'", clip.id)
            }
            Operation::ReplaceClip { track_id, clip } => {
                format!("replaces clip '{}' on track '{track_id}'", clip.id)
            }
            Operation::RemoveEffect {
                track_id,
                clip_id,
                effect_id,
            } => match clip_id {
                Some(clip) => format!("removes effect '{effect_id}' from clip '{clip}' on track '{track_id}'"),
                None => format!("removes effect '{effect_id}' from track '{track_id}'"),
            },
            Operation::RemoveTransition { transition_id } => {
                format!("removes transition '{transition_id}'")
            }
            Operation::RemoveMarker { marker_id } => format!("removes marker '{marker_id}'"),
            Operation::RemoveSource { source_id } => {
                format!("removes bin source '{source_id}'")
            }
            _ => continue,
        };
        return Some(reason);
    }
    None
}

// ---------------------------------------------------------------------------
// Approvals
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Committed,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApprovalAction {
    Transaction { transaction: Transaction },
    Render { method: String, params: Value },
}

impl ApprovalAction {
    pub fn kind(&self) -> &'static str {
        match self {
            ApprovalAction::Transaction { .. } => "transaction",
            ApprovalAction::Render { .. } => "render",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub status: ApprovalStatus,
    pub created_at: u64,
    pub requested_by: String,
    pub base_revision: u64,
    pub reason: String,
    pub action: ApprovalAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_revision: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ApprovalsFile {
    format: String,
    next_id: u64,
    approvals: Vec<ApprovalRequest>,
}

fn read_approvals_file(dir: &Path) -> Result<ApprovalsFile, HostError> {
    let path = dir.join(APPROVALS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ApprovalsFile {
                format: APPROVALS_FORMAT.into(),
                next_id: 1,
                approvals: Vec::new(),
            });
        }
        Err(err) => return Err(HostError::io(format!("failed to read {}", path.display()), err)),
    };
    serde_json::from_str(&text)
        .map_err(|err| HostError::Session(format!("invalid {}: {err}", path.display())))
}

fn write_approvals_file(dir: &Path, file: &ApprovalsFile) -> Result<(), HostError> {
    write_json(&dir.join(APPROVALS_FILE), file)
}

pub fn list_approvals(
    dir: &Path,
    status: Option<ApprovalStatus>,
) -> Result<Vec<ApprovalRequest>, HostError> {
    let file = read_approvals_file(dir)?;
    Ok(file
        .approvals
        .into_iter()
        .filter(|approval| status.map_or(true, |wanted| approval.status == wanted))
        .collect())
}

pub fn pending_approval_count(dir: &Path) -> usize {
    list_approvals(dir, Some(ApprovalStatus::Pending))
        .map(|list| list.len())
        .unwrap_or(0)
}

pub fn get_approval(dir: &Path, id: &str) -> Result<Option<ApprovalRequest>, HostError> {
    let file = read_approvals_file(dir)?;
    Ok(file.approvals.into_iter().find(|approval| approval.id == id))
}

/// Queue an approval request, deduplicating identical pending actions.
/// Returns `(request, created)`.
pub fn request_approval(
    dir: &Path,
    action: ApprovalAction,
    requested_by: &str,
    base_revision: u64,
    reason: &str,
) -> Result<(ApprovalRequest, bool), HostError> {
    let mut file = read_approvals_file(dir)?;
    if let Some(existing) = file
        .approvals
        .iter()
        .find(|approval| approval.status == ApprovalStatus::Pending && approval.action == action)
    {
        return Ok((existing.clone(), false));
    }
    let id = format!("apr-{:04}", file.next_id);
    file.next_id += 1;
    let request = ApprovalRequest {
        id: id.clone(),
        status: ApprovalStatus::Pending,
        created_at: now_unix(),
        requested_by: requested_by.to_string(),
        base_revision,
        reason: reason.to_string(),
        action: action.clone(),
        decided_by: None,
        decided_at: None,
        note: None,
        journal_seq: None,
        result_revision: None,
    };
    file.approvals.push(request.clone());
    write_approvals_file(dir, &file)?;
    let label = match &action {
        ApprovalAction::Transaction { transaction } => Some(transaction.label.clone()),
        ApprovalAction::Render { .. } => None,
    };
    events::append_event(
        dir,
        "approval.requested",
        EventFields {
            revision: Some(base_revision),
            actor: Some(requested_by.to_string()),
            label,
            approval_id: Some(id),
            data: json!({
                "reason": reason,
                "action_kind": action.kind(),
                "base_revision": base_revision,
            }),
            ..Default::default()
        },
    )?;
    Ok((request, true))
}

/// Mark a pending approval as committed. `journal_seq`/`result_revision` are
/// set for transaction approvals; render approvals leave them unset.
pub fn complete_approval(
    dir: &Path,
    id: &str,
    approved_by: &str,
    note: Option<&str>,
    journal_seq: Option<u64>,
    result_revision: Option<u64>,
) -> Result<ApprovalRequest, HostError> {
    let mut file = read_approvals_file(dir)?;
    let approval = file
        .approvals
        .iter_mut()
        .find(|approval| approval.id == id)
        .ok_or_else(|| HostError::Session(format!("approval '{id}' not found")))?;
    if approval.status != ApprovalStatus::Pending {
        return Err(HostError::Session(format!(
            "approval '{id}' is not pending (status: {:?})",
            approval.status
        )));
    }
    approval.status = ApprovalStatus::Committed;
    approval.decided_by = Some(approved_by.to_string());
    approval.decided_at = Some(now_unix());
    approval.note = note.map(str::to_string);
    approval.journal_seq = journal_seq;
    approval.result_revision = result_revision;
    let result = approval.clone();
    write_approvals_file(dir, &file)?;
    events::append_event(
        dir,
        "approval.approved",
        EventFields {
            revision: result_revision,
            actor: Some(approved_by.to_string()),
            approval_id: Some(id.to_string()),
            transaction_id: None,
            label: match &result.action {
                ApprovalAction::Transaction { transaction } => Some(transaction.label.clone()),
                ApprovalAction::Render { .. } => None,
            },
            data: json!({
                "action_kind": result.action.kind(),
                "journal_seq": journal_seq,
                "result_revision": result_revision,
            }),
        },
    )?;
    Ok(result)
}

pub fn reject_approval(
    dir: &Path,
    id: &str,
    rejected_by: &str,
    note: Option<&str>,
) -> Result<ApprovalRequest, HostError> {
    let mut file = read_approvals_file(dir)?;
    let approval = file
        .approvals
        .iter_mut()
        .find(|approval| approval.id == id)
        .ok_or_else(|| HostError::Session(format!("approval '{id}' not found")))?;
    if approval.status != ApprovalStatus::Pending {
        return Err(HostError::Session(format!(
            "approval '{id}' is not pending (status: {:?})",
            approval.status
        )));
    }
    approval.status = ApprovalStatus::Rejected;
    approval.decided_by = Some(rejected_by.to_string());
    approval.decided_at = Some(now_unix());
    approval.note = note.map(str::to_string);
    let result = approval.clone();
    write_approvals_file(dir, &file)?;
    events::append_event(
        dir,
        "approval.rejected",
        EventFields {
            actor: Some(rejected_by.to_string()),
            approval_id: Some(id.to_string()),
            label: match &result.action {
                ApprovalAction::Transaction { transaction } => Some(transaction.label.clone()),
                ApprovalAction::Render { .. } => None,
            },
            data: json!({ "action_kind": result.action.kind() }),
            ..Default::default()
        },
    )?;
    Ok(result)
}

// ---------------------------------------------------------------------------
// Scoped tokens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TokenRecord {
    id: String,
    actor: String,
    origin: Origin,
    scopes: Vec<Scope>,
    token: String,
    created_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct TokensFile {
    format: String,
    next_id: u64,
    tokens: Vec<TokenRecord>,
}

/// Public token metadata (never includes the secret token string).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenInfo {
    pub id: String,
    pub actor: String,
    pub origin: Origin,
    pub scopes: Vec<Scope>,
    pub created_at: u64,
}

impl From<&TokenRecord> for TokenInfo {
    fn from(record: &TokenRecord) -> Self {
        Self {
            id: record.id.clone(),
            actor: record.actor.clone(),
            origin: record.origin,
            scopes: record.scopes.clone(),
            created_at: record.created_at,
        }
    }
}

fn read_tokens_file(dir: &Path) -> Result<TokensFile, HostError> {
    let path = dir.join(TOKENS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TokensFile {
                format: TOKENS_FORMAT.into(),
                next_id: 1,
                tokens: Vec::new(),
            });
        }
        Err(err) => return Err(HostError::io(format!("failed to read {}", path.display()), err)),
    };
    serde_json::from_str(&text)
        .map_err(|err| HostError::Session(format!("invalid {}: {err}", path.display())))
}

fn write_tokens_file(dir: &Path, file: &TokensFile) -> Result<(), HostError> {
    write_json(&dir.join(TOKENS_FILE), file)
}

fn generate_token() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut out = String::new();
    for round in 0u8..4 {
        let state = RandomState::new();
        let mut hasher = state.build_hasher();
        hasher.write_u128(now);
        hasher.write_u32(std::process::id());
        hasher.write_u8(round);
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

/// Create a scoped token. Returns the public metadata and the secret token.
pub fn create_token(
    dir: &Path,
    actor: &str,
    origin: Origin,
    scopes: &[Scope],
) -> Result<(TokenInfo, String), HostError> {
    let actor = actor.trim();
    if actor.is_empty() {
        return Err(HostError::Session("token actor must not be empty".into()));
    }
    if scopes.is_empty() {
        return Err(HostError::Session("a token needs at least one scope".into()));
    }
    let mut unique: Vec<Scope> = Vec::new();
    for scope in scopes {
        if !unique.contains(scope) {
            unique.push(*scope);
        }
    }
    unique.sort();
    let mut file = read_tokens_file(dir)?;
    let id = format!("tok-{:04}", file.next_id);
    file.next_id += 1;
    let token = generate_token();
    let record = TokenRecord {
        id: id.clone(),
        actor: actor.to_string(),
        origin,
        scopes: unique,
        token: token.clone(),
        created_at: now_unix(),
    };
    let info = TokenInfo::from(&record);
    file.tokens.push(record);
    write_tokens_file(dir, &file)?;
    events::append_event(
        dir,
        "token.created",
        EventFields {
            actor: Some("owner".into()),
            data: json!({ "token_id": id, "token_actor": info.actor, "scopes": info.scopes }),
            ..Default::default()
        },
    )?;
    Ok((info, token))
}

pub fn list_tokens(dir: &Path) -> Result<Vec<TokenInfo>, HostError> {
    Ok(read_tokens_file(dir)?
        .tokens
        .iter()
        .map(TokenInfo::from)
        .collect())
}

pub fn revoke_token(dir: &Path, id: &str) -> Result<TokenInfo, HostError> {
    let mut file = read_tokens_file(dir)?;
    let index = file
        .tokens
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| HostError::Session(format!("token '{id}' not found")))?;
    let removed = file.tokens.remove(index);
    write_tokens_file(dir, &file)?;
    events::append_event(
        dir,
        "token.revoked",
        EventFields {
            actor: Some("owner".into()),
            data: json!({ "token_id": id, "token_actor": removed.actor }),
            ..Default::default()
        },
    )?;
    Ok(TokenInfo::from(&removed))
}

/// Resolve a presented token to a caller. The server's own discovery token is
/// handled by the IPC layer; this looks in the scoped-token registry.
pub fn caller_for_token(dir: &Path, token: &str) -> Result<Option<Caller>, HostError> {
    let file = read_tokens_file(dir)?;
    Ok(file
        .tokens
        .into_iter()
        .find(|record| record.token == token)
        .map(|record| Caller {
            actor: record.actor,
            origin: record.origin,
            scopes: record.scopes,
        }))
}

/// Resolve a user-supplied output path and, for AI callers, require it to stay
/// inside the session directory (the granted export area for this slice).
pub fn resolve_output_path(
    session_dir: &Path,
    out: &str,
    origin: Origin,
) -> Result<PathBuf, HostError> {
    let raw = PathBuf::from(out);
    let resolved = if raw.is_relative() {
        session_dir.join(raw)
    } else {
        raw
    };
    if origin == Origin::Ai && !path_is_within(session_dir, &resolved) {
        return Err(HostError::Session(format!(
            "access denied: AI clients may only write inside the session directory ({})",
            session_dir.display()
        )));
    }
    Ok(resolved)
}

/// Lexical containment check after resolving the session directory as far as
/// it exists. Parent-directory components are collapsed so `..` cannot escape.
pub fn path_is_within(base: &Path, candidate: &Path) -> bool {
    let base = canonicalize_lenient(&normalize_path(base));
    let candidate = canonicalize_lenient(&normalize_path(candidate));
    #[cfg(windows)]
    {
        let base = base.to_string_lossy().replace('/', "\\").to_lowercase();
        let candidate = candidate.to_string_lossy().replace('/', "\\").to_lowercase();
        candidate == base || candidate.starts_with(&format!("{base}\\"))
    }
    #[cfg(not(windows))]
    {
        candidate == base || candidate.starts_with(&base)
    }
}

/// Canonicalise `path` by canonicalising its deepest existing ancestor and
/// re-appending the remaining components. This expands Windows short names
/// and resolves symlinks for paths that do not exist yet.
fn canonicalize_lenient(path: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cursor = path.to_path_buf();
    loop {
        if let Ok(canonical) = fs::canonicalize(&cursor) {
            let mut out = canonical;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return normalize_path(&out);
        }
        match cursor.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                if !cursor.pop() {
                    return path.to_path_buf();
                }
            }
            None => return path.to_path_buf(),
        }
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::Source;

    #[test]
    fn actor_classification_and_destructive_ops() {
        for actor in ["agent", "agent:claude", "mcp", "AI reviewer", "assistant", "bot-1"] {
            assert_eq!(Origin::classify_actor(actor), Origin::Ai, "{actor}");
        }
        for actor in ["human", "human:reviewer", "shell", "cli", "owner", "editor"] {
            assert_eq!(Origin::classify_actor(actor), Origin::Human, "{actor}");
        }
        let remove = Operation::RemoveMarker {
            marker_id: "m1".into(),
        };
        assert!(destructive_reason(std::slice::from_ref(&remove)).is_some());
        let zone = Operation::SetZone { zone: None };
        assert!(destructive_reason(std::slice::from_ref(&zone)).is_none());
        let remove_source = Operation::RemoveSource {
            source_id: "s1".into(),
        };
        assert!(destructive_reason(std::slice::from_ref(&remove_source))
            .unwrap()
            .contains("removes bin source 's1'"));
        let add_source = Operation::AddSource {
            source: Source {
                id: "s1".into(),
                service: "avformat".into(),
                resource: "clip.mp4".into(),
                length: None,
                caption: None,
                hash: None,
                extra: Default::default(),
                title: None,
            },
        };
        assert!(destructive_reason(std::slice::from_ref(&add_source)).is_none());
    }

    #[test]
    fn scoped_tokens_roundtrip_and_path_containment() {
        let dir = std::env::temp_dir().join(format!("widevideo-control-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        init_control(&dir).unwrap();

        let (info, token) = create_token(
            &dir,
            "agent:editor",
            Origin::Ai,
            &[Scope::Observe, Scope::Edit, Scope::Observe],
        )
        .unwrap();
        assert_eq!(info.id, "tok-0001");
        assert_eq!(info.scopes, vec![Scope::Observe, Scope::Edit]);
        let caller = caller_for_token(&dir, &token).unwrap().unwrap();
        assert_eq!(caller.actor, "agent:editor");
        assert_eq!(caller.origin, Origin::Ai);
        assert!(caller.has(Scope::Edit) && !caller.has(Scope::Admin));
        assert!(caller_for_token(&dir, "nope").unwrap().is_none());
        assert_eq!(list_tokens(&dir).unwrap().len(), 1);

        let revoked = revoke_token(&dir, "tok-0001").unwrap();
        assert_eq!(revoked.id, "tok-0001");
        assert!(caller_for_token(&dir, &token).unwrap().is_none());

        let inside = resolve_output_path(&dir, "out.mp4", Origin::Ai).unwrap();
        assert!(path_is_within(&dir, &inside));
        let escape = resolve_output_path(&dir, "../escape.mp4", Origin::Ai);
        assert!(escape.is_err());
        // Humans may export anywhere.
        assert!(resolve_output_path(&dir, "../escape.mp4", Origin::Human).is_ok());

        let _ = fs::remove_dir_all(&dir);
    }
}
