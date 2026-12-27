//! Transport-agnostic JSON-RPC 2.0 dispatcher.
//!
//! The CLI, the loopback IPC server, the MCP stdio adapter and the desktop
//! shell all route through [`Host::call`] so every edit, approval, undo and
//! render goes down one path. Each `Host` carries a [`Caller`] (actor, origin
//! and scopes); the dispatcher enforces method scopes and the session
//! permission mode before anything touches the journal.

use crate::control::{
    self, ApprovalAction, ApprovalStatus, Caller, Origin, Scope, SessionMode,
};
use crate::error::HostError;
use crate::events::{self, EventFields};
use crate::jobs;
use crate::media::{
    analyze_media, extract_audio_levels, extract_audio_peaks, extract_thumbnail, probe_media,
    render_contact_sheet, render_frame_png, render_project, render_project_with_control,
    resolve_tool, AnalyzeOptions, ContactSheetOptions, FrameOptions, RenderControl,
    RenderFormat, RenderOptions, RenderProgress, RenderResult, MAX_PEAK_BUCKETS,
};
use crate::proxies;
use crate::render_xml::render_window_xml;
use crate::scopes;
use crate::session::{ApplyOutcome, ApprovalOutcome, Session};
use widevideo_core::{nearest_snap, snap_points, Frame, Profile, SnapQuery, Transaction};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
}

impl RpcError {
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self {
            code: -32600,
            message: message.into(),
        }
    }
    pub fn method_not_found(method: &str) -> Self {
        Self {
            code: -32601,
            message: format!("method not found: {method}"),
        }
    }
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: message.into(),
        }
    }
    pub fn application(message: impl Into<String>) -> Self {
        Self {
            code: -32000,
            message: message.into(),
        }
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self {
            code: -32003,
            message: message.into(),
        }
    }
}

impl From<HostError> for RpcError {
    fn from(err: HostError) -> Self {
        RpcError::application(err.to_string())
    }
}

pub fn parse_error(message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": null,
        "error": { "code": -32700, "message": message.into() }
    })
}

#[derive(Debug, Clone)]
pub struct Host {
    dir: PathBuf,
    caller: Caller,
}

impl Host {
    /// In-process host with owner (human, all scopes) privileges.
    pub fn new(dir: &Path) -> Result<Self, HostError> {
        Self::with_caller(dir, Caller::owner())
    }

    /// Host acting for a specific caller (IPC token, MCP adapter, tests).
    pub fn with_caller(dir: &Path, caller: Caller) -> Result<Self, HostError> {
        Session::open(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            caller,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn caller(&self) -> &Caller {
        &self.caller
    }

    pub fn session(&self) -> Result<Session, HostError> {
        Session::open(&self.dir)
    }

    /// Dispatch one JSON-RPC method. See `docs/STATUS.md` / README for the
    /// method list.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let params = if params.is_null() { json!({}) } else { params };
        if !params.is_object() {
            return Err(RpcError::invalid_params("params must be a JSON object"));
        }
        if let Some(scopes) = required_scopes(method, &params) {
            for scope in scopes {
                self.caller.require(scope).map_err(RpcError::forbidden)?;
            }
        }
        // Mutating methods take the session lock (re-entrant inside a server or
        // nested call) so a second process cannot interleave a write.
        let _lock = if method_locks_session(method, &params) {
            Some(crate::lock::lock_operation(&self.dir).map_err(RpcError::from)?)
        } else {
            None
        };
        match method {
            "session.status" | "project.inspect" => {
                let status = self.session()?.status()?;
                to_value(status)
            }
            "session.context" => self.session_context(),
            "session.lock" => Ok(to_value(crate::lock::lock_status(&self.dir))?),
            "session.recover" => {
                let result = self.session()?.recover().map_err(|err| {
                    RpcError::application(format!("session.recover failed: {err}"))
                })?;
                to_value(result)
            }
            "session.autosave" => to_value(self.session()?.autosave()?),
            "session.recovery" => self.session_recovery(),
            "snapshot.create" => self.snapshot_create(&params),
            "snapshot.list" => {
                let snapshots = self.session()?.list_snapshots()?;
                Ok(json!({ "snapshots": snapshots }))
            }
            "snapshot.restore" => self.snapshot_restore(&params),
            "backup.restore" => self.backup_restore(&params),
            "project.archive" => self.project_archive(&params),
            "project.restore" => self.project_restore(&params),
            "session.mode" => self.session_mode(&params),
            "session.policy" => self.session_policy(&params),
            "token.create" => self.token_create(&params),
            "token.list" => to_value(json!({ "tokens": control::list_tokens(&self.dir)? })),
            "token.revoke" => self.token_revoke(&params),
            "timeline.inspect" => self.timeline_inspect(&params),
            "snap.query" => {
                let session = self.session()?;
                let state = session.state()?;
                let query = snap_query_from_params(&params)?;
                let points = snap_points(state.engine.project(), &query);
                Ok(json!({
                    "snap_points": to_value(points)?,
                    "nearest": match nearest_snap(state.engine.project(), &query) {
                        Some(point) => to_value(point)?,
                        None => Value::Null,
                    },
                }))
            }
            "history.list" => {
                let entries = self.session()?.history()?;
                to_value(entries)
            }
            "provenance.list" => self.provenance_list(&params),
            "events.list" => self.events_list(&params),
            "events.subscribe" => self.events_subscribe(&params),
            "approval.list" => self.approval_list(&params),
            "approval.approve" => self.approval_approve(&params),
            "approval.reject" => self.approval_reject(&params),
            "edit.propose" => {
                let tx = parse_transaction(&params)?;
                let proposal = self.session()?.propose(&tx)?;
                to_value(proposal)
            }
            "edit.apply" => {
                let tx = parse_transaction(&params)?;
                let outcome = self.session()?.apply_controlled(tx, self.caller.origin)?;
                to_value(outcome)
            }
            "edit.undo" => {
                let actor = actor_param(&params);
                let commit = self.session()?.undo_controlled(&actor, self.caller.origin)?;
                to_value(ApplyOutcome::Committed { commit })
            }
            "edit.redo" => {
                let actor = actor_param(&params);
                let commit = self.session()?.redo_controlled(&actor, self.caller.origin)?;
                to_value(ApplyOutcome::Committed { commit })
            }
            "render.start" => self.render_request("render.start", &params),
            "render.draft" => self.render_request("render.draft", &params),
            "captions.export" => self.captions_export(&params),
            "captions.import" => self.captions_import(&params),
            "edl.export" => self.edl_export(&params),
            "fcpxml.export" => self.fcpxml_export(&params),
            "aaf.export" => self.aaf_export(&params),
            "edl.import" => self.edl_import(&params),
            "fcpxml.import" => self.fcpxml_import(&params),
            "aaf.import" => self.aaf_import(&params),
            "style.analyze" => self.style_analyze(&params),
            "style.templates" => Ok(json!({ "templates": crate::style::builtin_templates() })),
            "project.templates" => Ok(json!({ "templates": crate::project_templates::builtin_project_templates() })),
            "project.template.capture" => self.project_template_capture(&params),
            "style.apply" => self.style_apply(&params),
            "style.recut" => self.style_recut(&params),
            "render.presets" => Ok(json!({ "presets": jobs::presets() })),
            "render.enqueue" => self.render_enqueue(&params),
            "render.duplicate" => self.render_duplicate(&params),
            "render.move" => self.render_move(&params),
            "render.update" => self.render_update(&params),
            "render.queue" => self.render_queue(&params),
            "render.status" => self.render_status(&params),
            "render.run_next" => self.render_run_next(),
            "render.cancel" => self.render_cancel(&params),
            "preview.frame" => self.preview_frame(&params),
            "preview.playback" => self.preview_playback(&params),
            "preview.contact_sheet" => self.preview_contact_sheet(&params),
            "media.probe" => self.media_probe(&params),
            "media.peaks" => self.media_peaks(&params),
            "media.analyze" => self.media_analyze(&params),
            "media.thumbnail" => self.media_thumbnail(&params),
            "media.proxies" => self.media_proxies(),
            "media.proxy" => self.media_proxy(&params),
            "media.proxy.delete" => self.media_proxy_delete(&params),
            "media.scopes" => self.media_scopes(&params),
            "session.save" => self.session_save(&params),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn session_context(&self) -> Result<Value, RpcError> {
        let session = self.session()?;
        Ok(json!({
            "session": self.dir.display().to_string(),
            "actor": self.caller.actor,
            "origin": self.caller.origin,
            "scopes": self.caller.scopes,
            "mode": session.mode()?,
            "modes": SessionMode::ALL,
            "prompt_logging": control::read_prompt_logging(&self.dir)?,
            "pending_approvals": control::pending_approval_count(&self.dir),
            "project_lock": lock_status_json(&self.dir),
        }))
    }

    /// Summary for the shell's recovery prompt: what `session.recover` would
    /// repair, the current revision, archived backups and named snapshots.
    fn session_recovery(&self) -> Result<Value, RpcError> {
        let session = self.session()?;
        let status = session.status()?;
        let pending = session.pending_recovery()?;
        Ok(json!({
            "pending": pending.pending,
            "autosave": pending.autosave,
            "autosave_current": pending.autosave_current,
            "torn_journal_bytes": pending.torn_journal_bytes,
            "stale_temp_files": pending.stale_temp_files,
            "working_stale": pending.working_stale,
            "note": pending.note,
            "revision": status.revision,
            "journal_entries": status.journal_entries,
            "backups": session.list_backups()?,
            "snapshots": session.list_snapshots()?,
            "lock": lock_status_json(&self.dir),
        }))
    }

    fn snapshot_create(&self, params: &Value) -> Result<Value, RpcError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("snapshot.create requires a non-empty 'name'"))?;
        let note = params.get("note").and_then(Value::as_str).unwrap_or("");
        let info = self.session()?.create_snapshot(name, note)?;
        to_value(info)
    }

    fn snapshot_restore(&self, params: &Value) -> Result<Value, RpcError> {
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("snapshot.restore requires a non-empty 'id'"))?;
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("snapshot.restore requires an 'out' directory"))?;
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let restored = self.session()?.restore_snapshot(id, &out_path)?;
        let status = restored.status()?;
        Ok(json!({
            "session": out_path.display().to_string(),
            "id": id,
            "status": status,
        }))
    }

    /// Reopen an archived backup from `backups/` as a new session copy.
    fn backup_restore(&self, params: &Value) -> Result<Value, RpcError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("backup.restore requires a non-empty 'name'"))?;
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("backup.restore requires an 'out' directory"))?;
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let restored = self.session()?.restore_backup(name, &out_path)?;
        let status = restored.status()?;
        Ok(json!({
            "session": out_path.display().to_string(),
            "name": name,
            "status": status,
        }))
    }

    /// Collect the session and its media into one portable `.widearchive`.
    /// Params: `{ "out": string }`. Relative output paths resolve against the
    /// session directory; AI callers may only write inside it.
    fn project_archive(&self, params: &Value) -> Result<Value, RpcError> {
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("project.archive requires an 'out' archive path"))?;
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let result = self.session()?.create_archive(&out_path)?;
        to_value(result)
    }

    /// Restore a portable `.widearchive` as a new session copy. Params:
    /// `{ "path" | "archive": string, "out": string }`. Relative archive paths
    /// resolve against the session directory; AI callers may only read
    /// archives inside it. Returns the restore result plus `{ status }`.
    fn project_restore(&self, params: &Value) -> Result<Value, RpcError> {
        let raw = params
            .get("path")
            .or_else(|| params.get("archive"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                RpcError::invalid_params("project.restore requires a non-empty 'path' archive")
            })?;
        let raw_path = PathBuf::from(raw);
        let archive_path = if raw_path.is_absolute() {
            raw_path
        } else {
            self.dir.join(raw_path)
        };
        if self.caller.origin == Origin::Ai && !control::path_is_within(&self.dir, &archive_path) {
            return Err(RpcError::forbidden(format!(
                "access denied: AI clients may only read archives inside the session directory ({})",
                self.dir.display()
            )));
        }
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("project.restore requires an 'out' directory"))?;
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let (session, result) = crate::archive::restore_archive(&archive_path, &out_path)?;
        let mut value = to_value(result)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("status".into(), to_value(session.status()?)?);
        }
        Ok(value)
    }

    fn session_mode(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        match params.get("mode").and_then(Value::as_str) {
            Some(raw) => {
                let mode = SessionMode::parse(raw)
                    .ok_or_else(|| RpcError::invalid_params(format!("unknown mode '{raw}' (expected suggest_only, co_edit or autonomous)")))?;
                let previous = control::write_mode(&self.dir, mode)?;
                Ok(json!({
                    "mode": mode,
                    "previous": previous,
                    "changed": previous != mode,
                    "modes": SessionMode::ALL,
                    "pending_approvals": control::pending_approval_count(&self.dir),
                }))
            }
            None => Ok(json!({
                "mode": session.mode()?,
                "modes": SessionMode::ALL,
                "pending_approvals": control::pending_approval_count(&self.dir),
            })),
        }
    }

    fn session_policy(&self, params: &Value) -> Result<Value, RpcError> {
        match params.get("prompt_logging") {
            None | Some(Value::Null) => Ok(json!({
                "prompt_logging": control::read_prompt_logging(&self.dir)?,
            })),
            Some(value) => {
                let enabled = value.as_bool().ok_or_else(|| {
                    RpcError::invalid_params("'prompt_logging' must be a boolean")
                })?;
                let previous = control::write_prompt_logging(&self.dir, enabled)?;
                Ok(json!({
                    "prompt_logging": enabled,
                    "previous": previous,
                    "changed": previous != enabled,
                }))
            }
        }
    }

    fn token_create(&self, params: &Value) -> Result<Value, RpcError> {
        let actor = params
            .get("actor")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("token.create requires a non-empty 'actor'"))?;
        let scopes_value = params
            .get("scopes")
            .and_then(Value::as_array)
            .ok_or_else(|| RpcError::invalid_params("token.create requires a 'scopes' array"))?;
        let mut scopes = Vec::new();
        for value in scopes_value {
            let name = value
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("scopes must be strings"))?;
            let scope = Scope::parse(name).ok_or_else(|| {
                RpcError::invalid_params(format!(
                    "unknown scope '{name}' (expected observe, edit, render, export or admin)"
                ))
            })?;
            scopes.push(scope);
        }
        let origin = match params.get("origin").or_else(|| params.get("kind")).and_then(Value::as_str) {
            Some("ai") => Origin::Ai,
            Some("human") => Origin::Human,
            Some(other) => {
                return Err(RpcError::invalid_params(format!(
                    "unknown origin '{other}' (expected ai or human)"
                )))
            }
            None => Origin::classify_actor(actor),
        };
        let (info, token) = control::create_token(&self.dir, actor, origin, &scopes)?;
        let mut value = to_value(info)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("token".into(), Value::String(token));
        }
        Ok(value)
    }

    fn token_revoke(&self, params: &Value) -> Result<Value, RpcError> {
        let id = required_str(params, "id", "token.revoke")?;
        let info = control::revoke_token(&self.dir, &id)?;
        Ok(json!({ "revoked": info }))
    }

    fn approval_list(&self, params: &Value) -> Result<Value, RpcError> {
        let status = match params.get("status").and_then(Value::as_str) {
            Some("pending") => Some(ApprovalStatus::Pending),
            Some("committed") => Some(ApprovalStatus::Committed),
            Some("rejected") => Some(ApprovalStatus::Rejected),
            Some(other) => {
                return Err(RpcError::invalid_params(format!(
                    "unknown approval status '{other}'"
                )))
            }
            None => None,
        };
        let approvals = control::list_approvals(&self.dir, status)?;
        Ok(json!({
            "mode": control::read_mode(&self.dir)?,
            "pending": approvals.iter().filter(|a| a.status == ApprovalStatus::Pending).count(),
            "approvals": approvals,
        }))
    }

    fn approval_approve(&self, params: &Value) -> Result<Value, RpcError> {
        let id = required_str(params, "id", "approval.approve")?;
        let decided_by = match params.get("actor").and_then(Value::as_str).map(str::trim) {
            Some(actor) if !actor.is_empty() => actor.to_string(),
            _ => self.caller.actor.clone(),
        };
        let note = params.get("note").and_then(Value::as_str);
        let approval = control::get_approval(&self.dir, &id)?
            .ok_or_else(|| RpcError::invalid_params(format!("approval '{id}' not found")))?;
        if approval.status != ApprovalStatus::Pending {
            return Err(RpcError::application(format!(
                "approval '{id}' is not pending (status: {:?})",
                approval.status
            )));
        }
        let session = self.session()?;
        match approval.action.clone() {
            ApprovalAction::Transaction { transaction } => {
                let commit = session.apply_approved(transaction, &id, &decided_by)?;
                let finished = control::complete_approval(
                    &self.dir,
                    &id,
                    &decided_by,
                    note,
                    Some(commit.entry.seq),
                    Some(commit.entry.applied_revision),
                )?;
                to_value(ApprovalOutcome {
                    approval: finished,
                    commit: Some(commit),
                    render: None,
                })
            }
            ApprovalAction::Render { method, params } => {
                // Approved renders execute as the owner would: the path was
                // already checked when the request was queued.
                let render = if method == "render.enqueue" {
                    self.execute_enqueue(&session, &params, true)?
                } else if method == "render.update" {
                    let job_id = params
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            RpcError::invalid_params("approval is missing the render job id")
                        })?;
                    self.execute_update(&session, job_id, &params, true)?
                } else {
                    self.execute_render(&session, &method, &params, &decided_by, true)?
                };
                let outcome = session.complete_render_approval(&id, &decided_by, note, render)?;
                to_value(outcome)
            }
        }
    }

    fn approval_reject(&self, params: &Value) -> Result<Value, RpcError> {
        let id = required_str(params, "id", "approval.reject")?;
        let decided_by = match params.get("actor").and_then(Value::as_str).map(str::trim) {
            Some(actor) if !actor.is_empty() => actor.to_string(),
            _ => self.caller.actor.clone(),
        };
        let note = params.get("note").and_then(Value::as_str);
        let approval = control::reject_approval(&self.dir, &id, &decided_by, note)?;
        Ok(json!({ "approval": approval }))
    }

    fn events_list(&self, params: &Value) -> Result<Value, RpcError> {
        let since = match params.get("since") {
            None | Some(Value::Null) => 0,
            Some(value) => {
                let n = int_param(value, "since")?;
                u64::try_from(n)
                    .map_err(|_| RpcError::invalid_params("'since' must be non-negative"))?
            }
        };
        let limit = match params.get("limit") {
            None | Some(Value::Null) => 100usize,
            Some(value) => {
                let n = int_param(value, "limit")?;
                if n < 1 {
                    return Err(RpcError::invalid_params("'limit' must be at least 1"));
                }
                usize::try_from(n).unwrap_or(usize::MAX).min(1000)
            }
        };
        let kinds = string_array_param(params, "kinds")?;
        let all = events::read_events(&self.dir)?;
        let (selected, next_since, latest_seq) =
            events::select_events(&all, since, limit, kinds.as_deref());
        Ok(json!({
            "events": selected,
            "next_since": next_since,
            "latest_seq": latest_seq,
        }))
    }

    fn events_subscribe(&self, params: &Value) -> Result<Value, RpcError> {
        let kinds = string_array_param(params, "kinds")?;
        let all = events::read_events(&self.dir)?;
        let cursor = all.last().map(|event| event.seq).unwrap_or(0);
        Ok(json!({
            "subscribed": true,
            "cursor": cursor,
            "kinds": kinds.unwrap_or_default(),
            "note": "live notifications are delivered on IPC connections as {\"jsonrpc\":\"2.0\",\"method\":\"events.event\",\"params\":<event>}",
        }))
    }

    fn provenance_list(&self, params: &Value) -> Result<Value, RpcError> {
        let entries = self.session()?.history()?;
        let actor = params.get("actor").and_then(Value::as_str);
        let origin = params.get("origin").and_then(Value::as_str);
        let approval_id = params.get("approval_id").and_then(Value::as_str);
        let transaction_id = params.get("transaction_id").and_then(Value::as_str);
        let filtered: Vec<_> = entries
            .into_iter()
            .filter(|entry| {
                actor.map_or(true, |wanted| entry.actor == wanted)
                    && origin.map_or(true, |wanted| entry.origin.as_str() == wanted)
                    && approval_id.map_or(true, |wanted| entry.approval_id.as_deref() == Some(wanted))
                    && transaction_id
                        .map_or(true, |wanted| entry.transaction_id == wanted)
            })
            .collect();
        to_value(filtered)
    }

    /// The status object plus core-computed snap points (clip edges, markers,
    /// zone, optional playhead), with the same shape as `session.status`.
    /// Optional params narrow the query: `playhead`, `track_id`,
    /// `exclude_clip_id`, `near`, `tolerance`. When `near` is given the
    /// response also carries `nearest_snap` (or null). `snap.query` returns
    /// just `{snap_points, nearest}` for the same params.
    fn timeline_inspect(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let query = snap_query_from_params(params)?;
        let status = session.status()?;
        let state = session.state()?;
        let project = state.engine.project();
        let mut value = to_value(status)?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "snap_points".into(),
                to_value(snap_points(project, &query))?,
            );
            if query.near.is_some() {
                object.insert(
                    "nearest_snap".into(),
                    match nearest_snap(project, &query) {
                        Some(point) => to_value(point)?,
                        None => Value::Null,
                    },
                );
            }
        }
        Ok(value)
    }

    /// Materialise the session project to a `.kdenlive` file. Params:
    /// `{ "out": string }` (relative paths resolve against the session dir).
    fn session_save(&self, params: &Value) -> Result<Value, RpcError> {
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("session.save requires a non-empty 'out' path"))?;
        let path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let saved = self.session()?.save(&path)?;
        to_value(saved)
    }

    /// Export native title clips as a SubRip (`.srt`) caption file.
    /// Params: `{ "out"?: string, "track_id"?: string }` (`out` defaults to
    /// `captions.srt` inside the session directory; `track_id` limits export to
    /// one video track, otherwise every title clip on video tracks is written
    /// in timeline order). Returns `{ output, cues, bytes }`.
    fn captions_export(&self, params: &Value) -> Result<Value, RpcError> {
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("captions.srt");
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let track_filter = params
            .get("track_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let session = self.session()?;
        let state = session.state()?;
        let project = state.engine.project();
        if let Some(wanted) = track_filter {
            if !project.sequence.tracks.iter().any(|t| t.id == wanted) {
                return Err(RpcError::invalid_params(format!(
                    "unknown caption track '{wanted}'"
                )));
            }
        }
        let (srt, cues) = crate::captions::export_srt(project, track_filter);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| RpcError::application(format!("failed to create output directory: {err}")))?;
        }
        std::fs::write(&out_path, srt.as_bytes())
            .map_err(|err| RpcError::application(format!("failed to write captions: {err}")))?;
        Ok(json!({
            "output": out_path.display().to_string(),
            "cues": cues,
            "bytes": srt.len(),
        }))
    }

    /// Export the timeline as a CMX3600 EDL cut list.
    /// Params: `{ "out"?: string, "title"?: string }` (`out` defaults to
    /// `timeline.edl` inside the session directory; `title` overrides the
    /// `TITLE:` header, default the project name). Returns `{ output, title,
    /// fps, events, bytes, warnings }`.
    fn edl_export(&self, params: &Value) -> Result<Value, RpcError> {
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("timeline.edl");
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let title_override = params
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let session = self.session()?;
        let state = session.state()?;
        let project = state.engine.project();
        let result = crate::edl::export_edl(project, title_override)
            .map_err(RpcError::invalid_params)?;
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                RpcError::application(format!("failed to create output directory: {err}"))
            })?;
        }
        std::fs::write(&out_path, result.edl.as_bytes())
            .map_err(|err| RpcError::application(format!("failed to write EDL: {err}")))?;
        Ok(json!({
            "output": out_path.display().to_string(),
            "title": result.title,
            "fps": result.fps,
            "events": result.events,
            "bytes": result.edl.len(),
            "warnings": result.warnings,
        }))
    }

    /// Export the timeline as a Final Cut Pro XML (FCPXML 1.10) library
    /// document. Params: `{ "out"?: string, "title"?: string }` (`out`
    /// defaults to `timeline.fcpxml` inside the session directory; `title`
    /// overrides the event/project name, default the project name). Returns
    /// `{ output, title, format, frame_rate, duration_frames, clips, assets,
    /// bytes, warnings }`.
    fn fcpxml_export(&self, params: &Value) -> Result<Value, RpcError> {
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("timeline.fcpxml");
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let title_override = params
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let session = self.session()?;
        let state = session.state()?;
        let project = state.engine.project();
        let result = crate::fcpxml::export_fcpxml(project, title_override)
            .map_err(RpcError::invalid_params)?;
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                RpcError::application(format!("failed to create output directory: {err}"))
            })?;
        }
        std::fs::write(&out_path, result.fcpxml.as_bytes())
            .map_err(|err| RpcError::application(format!("failed to write FCPXML: {err}")))?;
        Ok(json!({
            "output": out_path.display().to_string(),
            "title": result.title,
            "format": result.format,
            "frame_rate": {
                "num": result.frame_rate.num,
                "den": result.frame_rate.den,
            },
            "duration_frames": result.duration_frames,
            "clips": result.clips,
            "assets": result.assets,
            "bytes": result.fcpxml.len(),
            "warnings": result.warnings,
        }))
    }

    /// Export the timeline as an AAF Edit Protocol file. Params: `{ "out"?:
    /// string, "title"?: string }` (`out` defaults to `timeline.aaf` inside the
    /// session directory; `title` overrides the composition/project name,
    /// default the project name). Timeline features the AAF file cannot carry
    /// faithfully (transitions, effects, speed changes, mixing, generator
    /// clips) are refused with an error. Returns `{ output, title, frame_rate,
    /// duration_frames, compositions, masters, clips, tracks, bytes,
    /// warnings }`.
    fn aaf_export(&self, params: &Value) -> Result<Value, RpcError> {
        let out = params
            .get("out")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("timeline.aaf");
        let out_path = control::resolve_output_path(&self.dir, out, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let title_override = params
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let session = self.session()?;
        let state = session.state()?;
        let project = state.engine.project();
        let result = crate::aaf::export_aaf(project, title_override)
            .map_err(RpcError::invalid_params)?;
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                RpcError::application(format!("failed to create output directory: {err}"))
            })?;
        }
        std::fs::write(&out_path, &result.aaf)
            .map_err(|err| RpcError::application(format!("failed to write AAF: {err}")))?;
        Ok(json!({
            "output": out_path.display().to_string(),
            "title": result.title,
            "frame_rate": {
                "num": result.frame_rate.num,
                "den": result.frame_rate.den,
            },
            "duration_frames": result.duration_frames,
            "compositions": result.compositions,
            "masters": result.masters,
            "clips": result.clips,
            "tracks": result.tracks,
            "bytes": result.aaf.len(),
            "warnings": result.warnings,
        }))
    }

    /// Import an AAF composition as one edit transaction. Params: `{ "path":
    /// string, "label"?: string, "base_revision"?: integer,
    /// "idempotency_key"?: string }`. `path` is an AAF file (relative paths
    /// resolve against the session directory; AI callers may only read files
    /// inside it). Relative media URLs resolve against the AAF file's
    /// directory; media files that exist there or at an absolute path are
    /// added to the bin. Clips are matched to bin sources by media path or
    /// file name; unsupported components and clips without media are skipped
    /// with warnings; missing tracks are created; overlaps with existing clips
    /// or between imported clips are refused. Returns the edit outcome plus `{
    /// aaf, title, fps, clips, skipped, sources_created, tracks_created,
    /// warnings }`.
    fn aaf_import(&self, params: &Value) -> Result<Value, RpcError> {
        let raw = params
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("aaf.import requires a non-empty 'path'"))?;
        let raw_path = PathBuf::from(raw);
        let path = if raw_path.is_absolute() {
            raw_path
        } else {
            self.dir.join(raw_path)
        };
        if self.caller.origin == Origin::Ai && !control::path_is_within(&self.dir, &path) {
            return Err(RpcError::forbidden(format!(
                "access denied: AI clients may only read AAF files inside the session directory ({})",
                self.dir.display()
            )));
        }
        let bytes = std::fs::read(&path)
            .map_err(|err| RpcError::invalid_params(format!("cannot read '{}': {err}", path.display())))?;
        let session = self.session()?;
        let state = session.state()?;
        let imported = crate::aaf::import_aaf(state.engine.project(), &bytes, path.parent())
            .map_err(RpcError::invalid_params)?;
        let actor = actor_param(params);
        let label = params
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("import AAF")
            .to_string();
        let base_revision = match params.get("base_revision") {
            Some(value) if !value.is_null() => {
                let rev = int_param(value, "base_revision")?;
                Some(u64::try_from(rev).map_err(|_| {
                    RpcError::invalid_params("'base_revision' must be non-negative")
                })?)
            }
            _ if self.caller.origin == Origin::Ai => Some(state.engine.revision()),
            _ => None,
        };
        let mut tx = Transaction::new(label, actor, imported.operations);
        tx.base_revision = base_revision;
        if let Some(key) = params
            .get("idempotency_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            tx.idempotency_key = Some(key.to_string());
        }
        let outcome = session.apply_controlled(tx, self.caller.origin)?;
        let mut value = to_value(outcome)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("aaf".into(), Value::String(path.display().to_string()));
            object.insert("title".into(), json!(imported.title));
            object.insert("fps".into(), json!(imported.fps));
            object.insert("clips".into(), json!(imported.clips));
            object.insert("skipped".into(), json!(imported.skipped));
            object.insert("sources_created".into(), json!(imported.sources_created));
            object.insert("tracks_created".into(), json!(imported.tracks_created));
            object.insert("warnings".into(), json!(imported.warnings));
        }
        Ok(value)
    }

    /// Import a CMX3600 EDL as one edit transaction. Params: `{ "path":
    /// string, "label"?: string, "base_revision"?: integer,
    /// "idempotency_key"?: string }`. `path` is an EDL file (relative paths
    /// resolve against the session directory; AI callers may only read files
    /// inside it). Relative `* SOURCE FILE:` comments resolve against the
    /// EDL's directory; media files that exist there or at an absolute path
    /// are added to the bin. Events are matched to bin sources by source
    /// file, reel name or clip name; `AX` (generator) events and unmatched
    /// events are skipped with warnings; missing tracks are created; overlaps
    /// with existing clips or between events are refused. Returns the edit
    /// outcome plus `{ edl, title, fps, events, skipped, sources_created,
    /// tracks_created, warnings }`.
    fn edl_import(&self, params: &Value) -> Result<Value, RpcError> {
        let raw = params
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("edl.import requires a non-empty 'path'"))?;
        let raw_path = PathBuf::from(raw);
        let path = if raw_path.is_absolute() {
            raw_path
        } else {
            self.dir.join(raw_path)
        };
        if self.caller.origin == Origin::Ai && !control::path_is_within(&self.dir, &path) {
            return Err(RpcError::forbidden(format!(
                "access denied: AI clients may only read EDL files inside the session directory ({})",
                self.dir.display()
            )));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|err| RpcError::invalid_params(format!("cannot read '{}': {err}", path.display())))?;
        let session = self.session()?;
        let state = session.state()?;
        let imported = crate::edl::import_edl(state.engine.project(), &text, path.parent())
            .map_err(RpcError::invalid_params)?;
        let actor = actor_param(params);
        let label = params
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("import EDL")
            .to_string();
        let base_revision = match params.get("base_revision") {
            Some(value) if !value.is_null() => {
                let rev = int_param(value, "base_revision")?;
                Some(u64::try_from(rev).map_err(|_| {
                    RpcError::invalid_params("'base_revision' must be non-negative")
                })?)
            }
            _ if self.caller.origin == Origin::Ai => Some(state.engine.revision()),
            _ => None,
        };
        let mut tx = Transaction::new(label, actor, imported.operations);
        tx.base_revision = base_revision;
        if let Some(key) = params
            .get("idempotency_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            tx.idempotency_key = Some(key.to_string());
        }
        let outcome = session.apply_controlled(tx, self.caller.origin)?;
        let mut value = to_value(outcome)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("edl".into(), Value::String(path.display().to_string()));
            object.insert("title".into(), json!(imported.title));
            object.insert("fps".into(), json!(imported.fps));
            object.insert("events".into(), json!(imported.events));
            object.insert("skipped".into(), json!(imported.skipped));
            object.insert("sources_created".into(), json!(imported.sources_created));
            object.insert("tracks_created".into(), json!(imported.tracks_created));
            object.insert("warnings".into(), json!(imported.warnings));
        }
        Ok(value)
    }

    fn fcpxml_import(&self, params: &Value) -> Result<Value, RpcError> {
        let raw = params
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("fcpxml.import requires a non-empty 'path'"))?;
        let raw_path = PathBuf::from(raw);
        let path = if raw_path.is_absolute() {
            raw_path
        } else {
            self.dir.join(raw_path)
        };
        if self.caller.origin == Origin::Ai && !control::path_is_within(&self.dir, &path) {
            return Err(RpcError::forbidden(format!(
                "access denied: AI clients may only read FCPXML files inside the session directory ({})",
                self.dir.display()
            )));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|err| RpcError::invalid_params(format!("cannot read '{}': {err}", path.display())))?;
        let session = self.session()?;
        let state = session.state()?;
        let imported = crate::fcpxml_import::import_fcpxml(state.engine.project(), &text, path.parent())
            .map_err(RpcError::invalid_params)?;
        let actor = actor_param(params);
        let label = params
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("import FCPXML")
            .to_string();
        let base_revision = match params.get("base_revision") {
            Some(value) if !value.is_null() => {
                let rev = int_param(value, "base_revision")?;
                Some(u64::try_from(rev).map_err(|_| {
                    RpcError::invalid_params("'base_revision' must be non-negative")
                })?)
            }
            _ if self.caller.origin == Origin::Ai => Some(state.engine.revision()),
            _ => None,
        };
        let mut tx = Transaction::new(label, actor, imported.operations);
        tx.base_revision = base_revision;
        if let Some(key) = params
            .get("idempotency_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            tx.idempotency_key = Some(key.to_string());
        }
        let outcome = session.apply_controlled(tx, self.caller.origin)?;
        let mut value = to_value(outcome)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("fcpxml".into(), Value::String(path.display().to_string()));
            object.insert("title".into(), json!(imported.title));
            object.insert("fps".into(), json!(imported.fps));
            object.insert("clips".into(), json!(imported.clips));
            object.insert("skipped".into(), json!(imported.skipped));
            object.insert("sources_created".into(), json!(imported.sources_created));
            object.insert("tracks_created".into(), json!(imported.tracks_created));
            object.insert("warnings".into(), json!(imported.warnings));
        }
        Ok(value)
    }
    /// Measure the edit style of a timeline as a `StyleProfile` (pacing,
    /// shot lengths, cuts, transitions, speed changes, grades, LUTs, motion,
    /// titles/captions and their text style, audio mix). Read-only: nothing
    /// is edited.
    ///
    /// Params: `{ "reference"?: string }`. Without `reference` the current
    /// session's timeline is analysed; with `reference` that path is analysed
    /// instead - a `.kdenlive` file or a session directory (whose
    /// `working.kdenlive` or `base.kdenlive` is read). AI callers may only read
    /// references inside the session directory.
    /// Capture the session project's setup (profile and track layout) as a
    /// reusable project template. Read-only: clips, media and markers are not
    /// copied and the session is not modified.
    fn project_template_capture(&self, params: &Value) -> Result<Value, RpcError> {
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("'id' is required (template id, e.g. 'my-show')"))?;
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let description = params
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let state = self.session()?.state()?;
        let template = crate::project_templates::project_template_from_project(
            state.engine.project(),
            id,
            name,
            description,
        )
        .map_err(RpcError::invalid_params)?;
        Ok(json!({ "template": template }))
    }

    fn style_analyze(&self, params: &Value) -> Result<Value, RpcError> {
        let reference = params
            .get("reference")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (project, source) = match reference {
            None => {
                let session = self.session()?;
                let state = session.state()?;
                (state.engine.project().clone(), "session".to_string())
            }
            Some(raw) => self.load_reference_project(raw)?,
        };
        let profile = crate::style::analyze_style(&project);
        let mut value = to_value(&profile)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("source".to_string(), json!(source));
        }
        Ok(value)
    }

    /// Load a reference project for style analysis / style templates: a
    /// `.kdenlive` file, or a session directory whose `working.kdenlive`
    /// (then `base.kdenlive`) is read. AI callers may only read files inside
    /// the session directory.
    fn load_reference_project(&self, raw: &str) -> Result<(widevideo_core::Project, String), RpcError> {
        let path = crate::control::resolve_output_path(&self.dir, raw, self.caller.origin)
            .map_err(|err| RpcError::forbidden(err.to_string()))?;
        let project_path = if path.is_dir() {
            let working = path.join("working.kdenlive");
            let base = path.join("base.kdenlive");
            if working.is_file() {
                working
            } else if base.is_file() {
                base
            } else {
                return Err(RpcError::invalid_params(format!(
                    "reference directory '{}' has no working.kdenlive or base.kdenlive",
                    path.display()
                )));
            }
        } else {
            path
        };
        let xml = std::fs::read_to_string(&project_path).map_err(|err| {
            RpcError::invalid_params(format!(
                "cannot read reference project '{}': {err}",
                project_path.display()
            ))
        })?;
        let imported = widevideo_project::import_kdenlive(&xml)
            .map_err(|err| RpcError::invalid_params(format!("invalid reference project: {err}")))?;
        Ok((imported.project, project_path.display().to_string()))
    }

    /// Apply a style template to the session's video clips. The template is
    /// either built-in (`template`) or derived from a reference project
    /// (`reference`): its grade and zoom/position are written onto every clip
    /// on the video tracks (or only `track_id`) as one transaction through the
    /// normal controlled edit path (journal, approvals, provenance). Clips that
    /// already match are skipped; audio tracks are never touched.
    ///
    /// Params: `{ "template"?: string, "reference"?: string, "track_id"?:
    /// string, "dry_run"?: bool, "label"?: string }`. Exactly one of
    /// `template` / `reference` is required. `dry_run` returns the template
    /// and the operations that would be applied without editing. Returns
    /// `{ applied, dry_run, template, source, operations, operation_count,
    /// grades, motions, outcome? }`.
    fn style_apply(&self, params: &Value) -> Result<Value, RpcError> {
        let template_name = params
            .get("template")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let reference = params
            .get("reference")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (template, source) = match (template_name, reference) {
            (Some(_), Some(_)) => {
                return Err(RpcError::invalid_params(
                    "pass either 'template' or 'reference', not both",
                ))
            }
            (None, None) => {
                return Err(RpcError::invalid_params(
                    "style.apply requires 'template' (built-in name) or 'reference' (a .kdenlive file or session directory)",
                ))
            }
            (Some(name), None) => {
                let template = crate::style::lookup_template(name).ok_or_else(|| {
                    let names: Vec<String> = crate::style::builtin_templates()
                        .iter()
                        .map(|template| format!("'{}'", template.name))
                        .collect();
                    RpcError::invalid_params(format!(
                        "unknown style template '{name}' (choose {})",
                        names.join(", ")
                    ))
                })?;
                let source = format!("template:{}", template.name);
                (template, source)
            }
            (None, Some(raw)) => {
                let (project, path) = self.load_reference_project(raw)?;
                let profile = crate::style::analyze_style(&project);
                (crate::style::template_from_profile(&profile), path)
            }
        };
        let track = params
            .get("track_id")
            .or_else(|| params.get("track"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let dry_run = params
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let session = self.session()?;
        let (operations, base_revision) = {
            let state = session.state()?;
            let operations =
                crate::style::template_operations(state.engine.project(), &template, track)
                    .map_err(RpcError::invalid_params)?;
            (operations, state.engine.revision())
        };
        let grades = operations
            .iter()
            .filter(|op| matches!(op, widevideo_core::Operation::SetClipGrade { .. }))
            .count();
        let motions = operations
            .iter()
            .filter(|op| matches!(op, widevideo_core::Operation::SetClipMotion { .. }))
            .count();
        let operation_count = operations.len();
        if dry_run {
            return Ok(json!({
                "applied": false,
                "dry_run": true,
                "template": template,
                "source": source,
                "operations": operations,
                "operation_count": operation_count,
                "grades": grades,
                "motions": motions,
            }));
        }
        let label = params
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("apply style template '{}'", template.name));
        let mut tx = Transaction::new(label, self.caller.actor.clone(), operations);
        if self.caller.origin != Origin::Human {
            tx.base_revision = Some(base_revision);
        }
        let outcome = session
            .apply_controlled(tx, self.caller.origin)
            .map_err(RpcError::from)?;
        let applied = outcome.commit().is_some();
        Ok(json!({
            "applied": applied,
            "dry_run": false,
            "template": template,
            "source": source,
            "operation_count": operation_count,
            "grades": grades,
            "motions": motions,
            "outcome": to_value(outcome)?,
        }))
    }

    /// Auto re-cut the session's own footage to a reference's or template's
    /// pacing: lays the bin's media sources end to end on a new or empty video
    /// track, cutting shots to the reference's shot rhythm, and applies the
    /// reference's dominant grade/motion when `look` is true (the default).
    /// Params: `{ "template"?: string, "reference"?: string, "track_id"?: string,
    /// "look"?: bool, "dry_run"?: bool, "label"?: string }`.
    fn style_recut(&self, params: &Value) -> Result<Value, RpcError> {
        let template_name = params
            .get("template")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let reference = params
            .get("reference")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (template, profile, source) = match (template_name, reference) {
            (Some(_), Some(_)) => {
                return Err(RpcError::invalid_params(
                    "pass either 'template' or 'reference', not both",
                ))
            }
            (None, None) => {
                return Err(RpcError::invalid_params(
                    "style.recut requires 'template' (built-in name) or 'reference' (a .kdenlive file or session directory)",
                ))
            }
            (Some(name), None) => {
                let template = crate::style::lookup_template(name).ok_or_else(|| {
                    let names: Vec<String> = crate::style::builtin_templates()
                        .iter()
                        .map(|template| format!("'{}'", template.name))
                        .collect();
                    RpcError::invalid_params(format!(
                        "unknown style template '{name}' (choose {})",
                        names.join(", ")
                    ))
                })?;
                let source = format!("template:{}", template.name);
                (Some(template), None, source)
            }
            (None, Some(raw)) => {
                let (project, path) = self.load_reference_project(raw)?;
                let profile = crate::style::analyze_style(&project);
                (None, Some(profile), path)
            }
        };
        let track = params
            .get("track_id")
            .or_else(|| params.get("track"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let with_look = params.get("look").and_then(Value::as_bool).unwrap_or(true);
        let dry_run = params.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
        let session = self.session()?;
        let (plan, base_revision) = {
            let state = session.state()?;
            let project = state.engine.project();
            let plan = match (&template, &profile) {
                (Some(template), _) => {
                    crate::recut::recut_operations_from_template(project, template, track, with_look)
                }
                (_, Some(profile)) => {
                    crate::recut::recut_operations_from_profile(project, profile, track, with_look)
                }
                _ => unreachable!("template or reference was resolved"),
            }
            .map_err(RpcError::invalid_params)?;
            (plan, state.engine.revision())
        };
        let operation_count = plan.operations.len();
        let mut result = json!({
            "applied": false,
            "dry_run": dry_run,
            "source": source,
            "track_id": plan.track_id,
            "new_track": plan.new_track,
            "shots": plan.shots,
            "total_frames": plan.total_frames,
            "sources_used": plan.sources_used,
            "pattern_frames": plan.pattern_frames,
            "grades": plan.grades,
            "motions": plan.motions,
            "transitions": plan.transitions,
            "transition_services": plan.transition_services,
            "warnings": plan.warnings,
            "operation_count": operation_count,
        });
        if let Some(template) = &template {
            result["template"] = json!(template);
        }
        if let Some(profile) = &profile {
            result["reference"] = json!({
                "name": profile.name,
                "rhythm": profile.rhythm,
                "cuts_per_minute": profile.cuts_per_minute,
                "shots": profile.shots,
            });
        }
        if dry_run {
            result["operations"] = json!(plan.operations);
            return Ok(result);
        }
        let label = params
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("auto re-cut ({source})"));
        let mut tx = Transaction::new(label, self.caller.actor.clone(), plan.operations);
        if self.caller.origin != Origin::Human {
            tx.base_revision = Some(base_revision);
        }
        let outcome = session
            .apply_controlled(tx, self.caller.origin)
            .map_err(RpcError::from)?;
        result["applied"] = json!(outcome.commit().is_some());
        result["outcome"] = to_value(outcome)?;
        Ok(result)
    }
    /// Import a SubRip (`.srt`) caption file as title clips, one title source
    /// and one clip per cue, on a video track (default: topmost video track).
    /// Params: `{ "path": string, "track_id"?: string, "font_size"?: u32,
    /// "color"?: string, "actor"?: string, "label"?: string,
    /// "base_revision"?: u64 }`. The edit goes through the normal control
    /// plane (journal, approvals, provenance); AI callers may only read SRT
    /// files inside the session directory. Returns the apply outcome plus
    /// `track_id`, `cues` and `srt`.
    fn captions_import(&self, params: &Value) -> Result<Value, RpcError> {
        let raw = params
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("captions.import requires a non-empty 'path'"))?;
        let raw_path = PathBuf::from(raw);
        let path = if raw_path.is_absolute() {
            raw_path
        } else {
            self.dir.join(raw_path)
        };
        if self.caller.origin == Origin::Ai && !control::path_is_within(&self.dir, &path) {
            return Err(RpcError::forbidden(format!(
                "access denied: AI clients may only read caption files inside the session directory ({})",
                self.dir.display()
            )));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|err| RpcError::invalid_params(format!("cannot read '{}': {err}", path.display())))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let track_id = params
            .get("track_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let font_size = match params.get("font_size") {
            None | Some(Value::Null) => widevideo_core::DEFAULT_TITLE_FONT_SIZE,
            Some(value) => {
                let size = int_param(value, "font_size")?;
                u32::try_from(size)
                    .ok()
                    .filter(|size| *size > 0)
                    .ok_or_else(|| RpcError::invalid_params("'font_size' must be a positive integer"))?
            }
        };
        let color = params
            .get("color")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(widevideo_core::DEFAULT_TITLE_COLOR)
            .to_string();
        let session = self.session()?;
        let state = session.state()?;
        let (track, operations, cues) = crate::captions::import_srt(
            state.engine.project(),
            text,
            track_id,
            font_size,
            &color,
        )
        .map_err(RpcError::invalid_params)?;
        let actor = actor_param(params);
        let label = params
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("import SRT captions")
            .to_string();
        let base_revision = match params.get("base_revision") {
            Some(value) if !value.is_null() => {
                let rev = int_param(value, "base_revision")?;
                Some(u64::try_from(rev).map_err(|_| {
                    RpcError::invalid_params("'base_revision' must be non-negative")
                })?)
            }
            _ if self.caller.origin == Origin::Ai => Some(state.engine.revision()),
            _ => None,
        };
        let mut tx = Transaction::new(label, actor, operations);
        tx.base_revision = base_revision;
        if let Some(key) = params
            .get("idempotency_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            tx.idempotency_key = Some(key.to_string());
        }
        let outcome = session.apply_controlled(tx, self.caller.origin)?;
        let mut value = to_value(outcome)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("track_id".into(), Value::String(track));
            object.insert("cues".into(), json!(cues));
            object.insert("srt".into(), Value::String(path.display().to_string()));
        }
        Ok(value)
    }

    /// Render a single frame still to PNG for the desktop project monitor.
    /// Params: `{ "frame": integer, "out"?: string, "width"?: integer,
    /// "height"?: integer, "proxies"?: boolean }`. A relative `out` resolves
    /// against the session directory and defaults to `preview/frame-<frame>.png`.
    /// The still is rendered from a windowed copy of the project (only the
    /// chains active at `frame`) at preview resolution (default 960 px wide,
    /// aspect-derived height).
    fn preview_frame(&self, params: &Value) -> Result<Value, RpcError> {
        let frame = params
            .get("frame")
            .ok_or_else(|| RpcError::invalid_params("preview.frame requires 'frame'"))
            .and_then(|value| int_param(value, "frame"))?;
        if frame < 0 {
            return Err(RpcError::invalid_params("'frame' must be non-negative"));
        }
        let session = self.session()?;
        let status = session.status()?;
        let profile = status.profile.clone();
        let width = match params.get("width") {
            None | Some(Value::Null) => 960.min(profile.width.max(2)),
            Some(value) => {
                let n = int_param(value, "width")?;
                if !(32..=1920).contains(&n) {
                    return Err(RpcError::invalid_params("'width' must be between 32 and 1920"));
                }
                n as u32
            }
        };
        let height = match params.get("height") {
            None | Some(Value::Null) => even_round(
                f64::from(width) * f64::from(profile.height) / f64::from(profile.width.max(1)),
            ),
            Some(value) => {
                let n = int_param(value, "height")?;
                if !(32..=1080).contains(&n) {
                    return Err(RpcError::invalid_params("'height' must be between 32 and 1080"));
                }
                n as u32
            }
        };
        let working = session.working_path();
        let out_path = match params.get("out").and_then(Value::as_str).map(str::trim) {
            Some(out) if !out.is_empty() => control::resolve_output_path(&self.dir, out, self.caller.origin)
                .map_err(|err| RpcError::forbidden(err.to_string()))?,
            _ => self.dir.join("preview").join(format!("frame-{frame}.png")),
        };
        // An optional `transaction` renders the project as that transaction
        // would leave it, without journaling or saving: hover previews and
        // live slider drags use this.
        let preview_xml = match params.get("transaction") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let tx: Transaction = serde_json::from_value(value.clone())
                    .map_err(|err| RpcError::invalid_params(format!("invalid 'transaction': {err}")))?;
                Some(
                    session
                        .preview_project_xml(&tx)
                        .map_err(|err| RpcError::application(err.to_string()))?,
                )
            }
        };
        if preview_xml.is_none() {
            session
                .save(&working)
                .map_err(|e| RpcError::application(e.to_string()))?;
        }
        let use_proxies = match params.get("proxies") {
            None | Some(Value::Null) => true,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid_params("'proxies' must be a boolean"))?,
        };
        // Window the project to the requested frame (drops bin-only chains)
        // then, proxies-first, swap resources in the throw-away copy. The
        // session project is never modified.
        let preview_dir = self.dir.join("preview");
        std::fs::create_dir_all(&preview_dir)
            .map_err(|e| RpcError::application(format!("failed to create preview directory: {e}")))?;
        let raw_xml = match preview_xml {
            Some(xml) => xml,
            None => std::fs::read_to_string(&working)
                .map_err(|e| RpcError::application(format!("failed to read working project: {e}")))?,
        };
        let windowed = render_window_xml(&raw_xml, frame, 1).unwrap_or_else(|_| raw_xml);
        let mut used_proxies = false;
        let mut swapped_resources = 0usize;
        let mut render_xml = windowed;
        if use_proxies {
            let proxy_list = proxies::load_index(&self.dir);
            if !proxy_list.is_empty() {
                let (swapped_xml, swapped) = proxies::proxy_project_xml(&render_xml, &proxy_list);
                if swapped > 0 {
                    render_xml = swapped_xml;
                    used_proxies = true;
                    swapped_resources = swapped;
                }
            }
        }
        let render_input = preview_dir.join("still.kdenlive");
        std::fs::write(&render_input, render_xml)
            .map_err(|e| RpcError::application(format!("failed to write preview project: {e}")))?;
        let mut options = FrameOptions::new(out_path.clone(), frame);
        options.draft_size = Some((width, height));
        options.source_profile = Some(profile);
        // Keep the previous still as a stable fallback for the GUI while a
        // new frame renders, then replace it atomically.
        if let Some(parent) = options.out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let staging = options.out.with_extension("staging.png");
        options.out = staging.clone();
        let mut result = render_frame_png(&render_input, &options)?;
        std::fs::rename(&staging, &out_path)
            .map_err(|e| RpcError::application(format!("failed to move preview still: {e}")))?;
        result.output = out_path.display().to_string();
        let mut value = to_value(result)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("used_proxies".into(), json!(used_proxies));
            object.insert("swapped_resources".into(), json!(swapped_resources));
            object.insert("width".into(), json!(width));
            object.insert("height".into(), json!(height));
        }
        Ok(value)
    }

    /// `media.scopes`: render one project frame and measure colour scopes
    /// (RGB/luma histogram, luma waveform, Cb/Cr vectorscope). Params:
    /// `{ frame?, width? }` - `frame` defaults to 0 and `width` (64..=1920,
    /// default 480) sets the analysis frame width; height follows the project
    /// aspect ratio. The still is written under `<session>/preview/`.
    fn media_scopes(&self, params: &Value) -> Result<Value, RpcError> {
        let frame = match params.get("frame") {
            None | Some(Value::Null) => 0,
            Some(value) => int_param(value, "frame")?,
        };
        if frame < 0 {
            return Err(RpcError::invalid_params("'frame' must be non-negative"));
        }
        let width = match params.get("width") {
            None | Some(Value::Null) => 480u32,
            Some(value) => {
                let n = int_param(value, "width")?;
                if !(64..=1920).contains(&n) {
                    return Err(RpcError::invalid_params("'width' must be between 64 and 1920"));
                }
                n as u32
            }
        };
        let session = self.session()?;
        let status = session.status()?;
        let duration = status.duration_frames.max(1);
        if frame >= duration {
            return Err(RpcError::invalid_params(format!(
                "frame {frame} is outside the project (0..{duration})"
            )));
        }
        let profile = status.profile;
        let height = ((u64::from(width) * u64::from(profile.height)
            + u64::from(profile.width) / 2)
            / u64::from(profile.width).max(1))
        .max(1) as u32;
        let working = session.working_path();
        session
            .save(&working)
            .map_err(|e| RpcError::application(e.to_string()))?;
        let preview_dir = self.dir.join("preview");
        std::fs::create_dir_all(&preview_dir).map_err(|e| {
            RpcError::application(format!("failed to create preview directory: {e}"))
        })?;
        let final_path = preview_dir.join("scopes-frame.png");
        let staging = preview_dir.join("scopes-frame.staging.png");
        let rendered = render_frame_png(
            &working,
            &FrameOptions {
                out: staging.clone(),
                frame,
                melt: None,
                width: Some(width),
                height: Some(height),
                draft_size: None,
                source_profile: None,
            },
        )?;
        std::fs::rename(&staging, &final_path)
            .map_err(|e| RpcError::application(format!("failed to move scope still: {e}")))?;
        let report = scopes::scopes_from_png(&final_path, None)?;
        let mut value = to_value(report)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("frame".into(), json!(frame));
            object.insert("output".into(), json!(final_path.display().to_string()));
            object.insert("render_ms".into(), json!(rendered.elapsed_ms));
        }
        Ok(value)
    }

    /// `preview.playback`: encode a short, low-resolution, fast-start clip of
    /// the project for the desktop project viewer. When proxies exist, the
    /// clip is rendered from a proxy-swapped copy of the materialised project
    /// (proxies-first); the session project, journal and exports are never
    /// modified. Params: `{ start?, frames?, width?, height?, audio? }`.
    fn preview_playback(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let status = session.status()?;
        let profile = status.profile.clone();
        let start = match params.get("start") {
            None | Some(Value::Null) => 0,
            Some(value) => int_param(value, "start")?,
        };
        if start < 0 {
            return Err(RpcError::invalid_params("'start' must be non-negative"));
        }
        if status.duration_frames > 0 && start >= status.duration_frames {
            return Err(RpcError::invalid_params(
                "'start' is at or beyond the end of the project",
            ));
        }
        let default_frames = (status.duration_frames - start).clamp(1, 75);
        let frames = match params.get("frames") {
            None | Some(Value::Null) => default_frames,
            Some(value) => int_param(value, "frames")?,
        };
        if !(1..=1500).contains(&frames) {
            return Err(RpcError::invalid_params("'frames' must be between 1 and 1500"));
        }
        let width = match params.get("width") {
            None | Some(Value::Null) => 640.min(profile.width.max(2)),
            Some(value) => {
                let n = int_param(value, "width")?;
                if !(32..=1920).contains(&n) {
                    return Err(RpcError::invalid_params("'width' must be between 32 and 1920"));
                }
                n as u32
            }
        };
        let height = match params.get("height") {
            None | Some(Value::Null) => {
                even_round(f64::from(width) * f64::from(profile.height) / f64::from(profile.width.max(1)))
            }
            Some(value) => {
                let n = int_param(value, "height")?;
                if !(32..=1080).contains(&n) {
                    return Err(RpcError::invalid_params("'height' must be between 32 and 1080"));
                }
                n as u32
            }
        };
        let audio = match params.get("audio") {
            None | Some(Value::Null) => true,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid_params("'audio' must be a boolean"))?,
        };
        let use_proxies = match params.get("proxies") {
            None | Some(Value::Null) => true,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid_params("'proxies' must be a boolean"))?,
        };

        let working = session.working_path();
        session.save(&working)?;
        let preview_dir = self.dir.join("preview");
        std::fs::create_dir_all(&preview_dir)
            .map_err(|err| RpcError::application(format!("failed to create preview dir: {err}")))?;
        let out_path = preview_dir.join("playback.mp4");
        let staging = preview_dir.join("playback.staging.mp4");

        // Window the project to the requested frame range (drops bin-only
        // chains and trims playlists) then, proxies-first, swap resources in
        // the throw-away copy. The session project is never modified.
        let raw_xml = std::fs::read_to_string(&working)
            .map_err(|err| RpcError::application(format!("failed to read working project: {err}")))?;
        let mut render_xml = render_window_xml(&raw_xml, start, frames).unwrap_or(raw_xml);
        let mut used_proxies = false;
        let mut swapped = 0usize;
        if use_proxies {
            let proxy_list = proxies::load_index(&self.dir);
            if !proxy_list.is_empty() {
                let (swapped_xml, count) = proxies::proxy_project_xml(&render_xml, &proxy_list);
                if count > 0 {
                    render_xml = swapped_xml;
                    used_proxies = true;
                    swapped = count;
                }
            }
        }
        let project_input = preview_dir.join("playback.kdenlive");
        std::fs::write(&project_input, render_xml)
            .map_err(|err| RpcError::application(format!("failed to write preview project: {err}")))?;

        let mut options = RenderOptions::new(staging.clone());
        options.start = start;
        options.frames = frames;
        options.preset = "ultrafast".into();
        options.crf = 32;
        options.no_audio = !audio;
        options.faststart = true;
        options.draft_size = Some((width, height));
        options.source_profile = Some(profile.clone());
        let result = match render_project(&project_input, &options) {
            Ok(result) => result,
            Err(err) => {
                let _ = std::fs::remove_file(&staging);
                return Err(err.into());
            }
        };
        if std::fs::rename(&staging, &out_path).is_err() {
            // Windows can refuse a rename while a player still holds the old
            // file; fall back to copy-then-remove.
            std::fs::copy(&staging, &out_path)
                .map_err(|err| RpcError::application(format!("failed to place playback clip: {err}")))?;
            let _ = std::fs::remove_file(&staging);
        }
        // Meter feed for the shell: decode the clip that was just rendered.
        // Projects without an audio stream (or a missing ffmpeg) simply get
        // no levels; playback itself still succeeds.
        let audio_levels = if audio {
            let ffmpeg = resolve_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
            extract_audio_levels(&ffmpeg, &out_path, 24).ok()
        } else {
            None
        };
        let has_audio_levels = audio_levels.is_some();
        let _ = append_render_event(
            &self.dir,
            "preview.playback",
            &self.caller.actor,
            json!({
                "out": out_path.display().to_string(),
                "start": start,
                "frames": frames,
                "width": width,
                "height": height,
                "used_proxies": used_proxies,
                "swapped_resources": swapped,
                "has_audio_levels": has_audio_levels,
                "elapsed_ms": result.elapsed_ms,
            }),
        );
        Ok(json!({
            "output": out_path.display().to_string(),
            "start": start,
            "frames": frames,
            "end_inclusive": result.end_inclusive,
            "width": width,
            "height": height,
            "audio": audio,
            "fps_num": profile.frame_rate.num,
            "fps_den": profile.frame_rate.den,
            "duration_ms": (frames as f64 * f64::from(profile.frame_rate.den) * 1000.0
                / f64::from(profile.frame_rate.num.max(1))).round() as i64,
            "used_proxies": used_proxies,
            "swapped_resources": swapped,
            "audio_levels": audio_levels,
            "output_bytes": result.output_bytes,
            "elapsed_ms": result.elapsed_ms,
        }))
    }

    fn preview_contact_sheet(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let status = session.status()?;
        let duration = status.duration_frames;
        let profile = status.profile.clone();
        let frames = contact_sheet_frames(params, duration)?;
        let provided_count = frames.len();
        let columns = match params.get("columns") {
            None | Some(Value::Null) => (provided_count as f64).sqrt().ceil() as usize,
            Some(value) => {
                let n = int_param(value, "columns")?;
                if !(1..=16).contains(&n) {
                    return Err(RpcError::invalid_params("'columns' must be between 1 and 16"));
                }
                n as usize
            }
        }
        .min(provided_count);
        let tile_width = match params.get("tile_width") {
            None | Some(Value::Null) => 320u32,
            Some(value) => {
                let n = int_param(value, "tile_width")?;
                if !(16..=1920).contains(&n) {
                    return Err(RpcError::invalid_params("'tile_width' must be between 16 and 1920"));
                }
                n as u32
            }
        };
        let tile_height = match params.get("tile_height") {
            None | Some(Value::Null) => {
                ((u64::from(tile_width) * u64::from(profile.height)
                    + u64::from(profile.width) / 2)
                    / u64::from(profile.width))
                .max(1) as u32
            }
            Some(value) => {
                let n = int_param(value, "tile_height")?;
                if !(16..=1080).contains(&n) {
                    return Err(RpcError::invalid_params("'tile_height' must be between 16 and 1080"));
                }
                n as u32
            }
        };
        let out_path = match params.get("out").and_then(Value::as_str).map(str::trim) {
            Some(out) if !out.is_empty() => control::resolve_output_path(&self.dir, out, self.caller.origin)
                .map_err(|err| RpcError::forbidden(err.to_string()))?,
            _ => self.dir.join("contact-sheets").join(format!(
                "sheet-{}-{}.png",
                unix_millis(),
                std::process::id()
            )),
        };
        let working = session.working_path();
        session.save(&working)?;
        let result = render_contact_sheet(
            &working,
            &ContactSheetOptions {
                out: out_path,
                frames,
                columns,
                tile_width,
                tile_height,
                melt: None,
                ffmpeg: None,
                ffprobe: None,
            },
        )?;
        let _ = append_render_event(
            &self.dir,
            "render.contact_sheet",
            &self.caller.actor,
            json!({
                "out": &result.output,
                "frames": &result.frames,
                "columns": result.columns,
                "rows": result.rows,
                "sheet_width": result.sheet_width,
                "sheet_height": result.sheet_height,
                "elapsed_ms": result.elapsed_ms,
            }),
        );
        to_value(result)
    }

    /// Resolve the media file a `media.*` call refers to. Params carry either
    /// `source_id` (a project bin source; its resource is resolved relative to
    /// the original project directory) or `path` (relative paths resolve
    /// against the session directory first, then the project directory).
    /// AI callers may only read files inside the session or project directory.
    fn media_target(&self, session: &Session, params: &Value) -> Result<PathBuf, RpcError> {
        let source_id = params
            .get("source_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let raw_path = params
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let source_dir = session.source_dir();
        let candidate = match (source_id, raw_path) {
            (Some(id), None) => {
                let state = session.state()?;
                let source = state
                    .engine
                    .project()
                    .bin
                    .iter()
                    .find(|s| s.id == id)
                    .cloned()
                    .ok_or_else(|| {
                        RpcError::invalid_params(format!("unknown source_id '{id}'"))
                    })?;
                let resource = source.resource.trim().to_string();
                if resource.is_empty()
                    || resource.starts_with('<')
                    || source.service == "color"
                    || source.service == "blipflash"
                {
                    return Err(RpcError::invalid_params(format!(
                        "source '{id}' ({}) is a generator, not a media file",
                        source.service
                    )));
                }
                let mut path = PathBuf::from(&resource);
                if path.is_relative() {
                    if let Some(dir) = &source_dir {
                        let joined = dir.join(&path);
                        if joined.exists() {
                            path = joined;
                        } else {
                            let in_session = self.dir.join(&path);
                            path = if in_session.exists() { in_session } else { joined };
                        }
                    } else {
                        path = self.dir.join(&path);
                    }
                }
                path
            }
            (None, Some(raw)) => {
                let mut path = PathBuf::from(raw);
                if path.is_relative() {
                    let in_session = self.dir.join(&path);
                    if in_session.exists() {
                        path = in_session;
                    } else if let Some(dir) = &source_dir {
                        path = dir.join(&path);
                    } else {
                        path = in_session;
                    }
                }
                path
            }
            (Some(_), Some(_)) => {
                return Err(RpcError::invalid_params(
                    "pass either 'source_id' or 'path', not both",
                ))
            }
            (None, None) => {
                return Err(RpcError::invalid_params(
                    "media requests need a 'source_id' or 'path'",
                ))
            }
        };
        if self.caller.origin == Origin::Ai {
            let in_session = control::path_is_within(&self.dir, &candidate);
            let in_project = source_dir
                .as_ref()
                .is_some_and(|dir| control::path_is_within(dir, &candidate));
            if !in_session && !in_project {
                return Err(RpcError::forbidden(format!(
                    "access denied: AI clients may only read media inside the session ({}) or project directory",
                    self.dir.display()
                )));
            }
        }
        if !candidate.exists() {
            return Err(RpcError::application(format!(
                "media file not found: {}",
                candidate.display()
            )));
        }
        Ok(candidate)
    }

    fn project_fps(&self, session: &Session) -> Result<f64, RpcError> {
        let rate = session.status()?.profile.frame_rate;
        Ok(f64::from(rate.num) / f64::from(rate.den))
    }

    /// `media.probe`: FFprobe metadata for a bin source or file. Params:
    /// `{ source_id | path }`. Returns `{path, summary, summary_line,
    /// length_frames}` where `length_frames` is the duration at project fps.
    fn media_probe(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let path = self.media_target(&session, params)?;
        let fps = self.project_fps(&session)?;
        let ffprobe = resolve_tool(None, "WIDEVIDEO_FFPROBE", "ffprobe.exe", "ffprobe.exe");
        let summary = probe_media(&ffprobe, &path)?;
        let length_frames = summary
            .duration
            .map(|d| (d * fps).round() as i64)
            .filter(|n| *n > 0);
        let mut value = to_value(&summary)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("path".into(), json!(path.display().to_string()));
            object.insert("summary_line".into(), json!(summary.summary_line()));
            object.insert("length_frames".into(), json!(length_frames));
            object.insert("fps".into(), json!((fps * 1000.0).round() / 1000.0));
        }
        Ok(value)
    }

    /// `media.peaks`: waveform peak buckets for a bin source or file. Params:
    /// `{ source_id | path, buckets? }` (default 200, max `MAX_PEAK_BUCKETS`).
    fn media_peaks(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let path = self.media_target(&session, params)?;
        let buckets = match params.get("buckets") {
            None | Some(Value::Null) => 200usize,
            Some(value) => {
                let n = int_param(value, "buckets")?;
                if n < 1 || n as usize > MAX_PEAK_BUCKETS {
                    return Err(RpcError::invalid_params(format!(
                        "'buckets' must be between 1 and {MAX_PEAK_BUCKETS}"
                    )));
                }
                n as usize
            }
        };
        let ffmpeg = resolve_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
        let peaks = extract_audio_peaks(&ffmpeg, &path, buckets)?;
        to_value(peaks)
    }

    /// `media.analyze`: probe + silence + scene cuts for a bin source or file.
    /// Params: `{ source_id | path, silence_db?, silence_min_s?,
    /// scene_threshold? }`.
    fn media_analyze(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let path = self.media_target(&session, params)?;
        let fps = self.project_fps(&session)?;
        let mut options = AnalyzeOptions::default();
        if let Some(value) = params.get("silence_db").filter(|v| !v.is_null()) {
            let db = float_param(value, "silence_db")?;
            if !db.is_finite() || db > 0.0 {
                return Err(RpcError::invalid_params(
                    "'silence_db' must be a negative dB value",
                ));
            }
            options.noise_db = db;
        }
        if let Some(value) = params.get("silence_min_s").filter(|v| !v.is_null()) {
            let secs = float_param(value, "silence_min_s")?;
            if !secs.is_finite() || secs <= 0.0 {
                return Err(RpcError::invalid_params(
                    "'silence_min_s' must be positive",
                ));
            }
            options.silence_min_s = secs;
        }
        if let Some(value) = params.get("scene_threshold").filter(|v| !v.is_null()) {
            let threshold = float_param(value, "scene_threshold")?;
            if !threshold.is_finite() || !(0.0..=1.0).contains(&threshold) {
                return Err(RpcError::invalid_params(
                    "'scene_threshold' must be between 0 and 1",
                ));
            }
            options.scene_threshold = threshold;
        }
        let ffmpeg = resolve_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
        let ffprobe = resolve_tool(None, "WIDEVIDEO_FFPROBE", "ffprobe.exe", "ffprobe.exe");
        let analysis = analyze_media(&ffmpeg, &ffprobe, &path, &options)?;
        let mut value = to_value(&analysis)?;
        if let Some(object) = value.as_object_mut() {
            let length_frames = analysis
                .summary
                .duration
                .map(|d| (d * fps).round() as i64)
                .filter(|n| *n > 0);
            object.insert("fps".into(), json!((fps * 1000.0).round() / 1000.0));
            object.insert("length_frames".into(), json!(length_frames));
        }
        Ok(value)
    }

    /// `media.thumbnail`: write one still from a bin source or file into the
    /// session directory. Params: `{ source_id | path, out?, at_s?, max_width? }`.
    fn media_thumbnail(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let source = self.media_target(&session, params)?;
        let at_s = match params.get("at_s") {
            None | Some(Value::Null) => 0.0,
            Some(value) => float_param(value, "at_s")?,
        };
        if !at_s.is_finite() || at_s < 0.0 {
            return Err(RpcError::invalid_params("'at_s' must be >= 0"));
        }
        let max_width = match params.get("max_width") {
            None | Some(Value::Null) => 160u32,
            Some(value) => {
                let n = int_param(value, "max_width")?;
                if !(16..=3840).contains(&n) {
                    return Err(RpcError::invalid_params(
                        "'max_width' must be between 16 and 3840",
                    ));
                }
                n as u32
            }
        };
        let out_path = match params.get("out").and_then(Value::as_str).map(str::trim) {
            Some(out) if !out.is_empty() => control::resolve_output_path(&self.dir, out, self.caller.origin)
                .map_err(|err| RpcError::forbidden(err.to_string()))?,
            _ => self.dir.join("thumbs").join(format!(
                "thumb-{}-{}.png",
                unix_millis(),
                std::process::id()
            )),
        };
        let ffmpeg = resolve_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
        let staging = out_path.with_extension("staging.png");
        let result = extract_thumbnail(&ffmpeg, &source, &staging, at_s, max_width)?;
        std::fs::rename(&staging, &out_path)
            .map_err(|e| RpcError::application(format!("failed to move thumbnail: {e}")))?;
        let mut result = result;
        result.output = out_path.display().to_string();
        let _ = append_render_event(
            &self.dir,
            "media.thumbnail",
            &self.caller.actor,
            json!({
                "source": &result.source,
                "out": &result.output,
                "at_s": result.at_s,
                "max_width": result.max_width,
                "bytes": result.bytes,
                "elapsed_ms": result.elapsed_ms,
            }),
        );
        to_value(result)
    }

    /// `media.proxies`: proxy state for every bin source. Read-only.
    fn media_proxies(&self) -> Result<Value, RpcError> {
        let session = self.session()?;
        let status = session.status()?;
        let source_dir = session.source_dir();
        let records = proxies::load_index(&self.dir);
        let mut sources = Vec::new();
        let mut ready = 0usize;
        let mut stale = 0usize;
        let mut missing = 0usize;
        for source in &status.sources {
            let candidate = proxies::is_proxy_candidate(&source.resource);
            let original = resolve_bin_resource(source_dir.as_deref(), &self.dir, &source.resource);
            let record = records
                .iter()
                .find(|r| r.source_id == source.id && r.resource == source.resource);
            let freshness = record.map(|r| proxies::record_freshness(r, &original));
            let (proxy_ready, proxy_stale, proxy_status) = match freshness {
                Some(proxies::ProxyFreshness::Fresh) => (true, false, "ready"),
                Some(proxies::ProxyFreshness::Stale) => (true, true, "stale"),
                _ if candidate => (false, false, "missing"),
                _ => (false, false, "none"),
            };
            if proxy_ready && !proxy_stale {
                ready += 1;
            } else if proxy_stale {
                stale += 1;
            } else if candidate && original.exists() {
                missing += 1;
            }
            sources.push(json!({
                "source_id": source.id,
                "caption": source.caption.clone().unwrap_or_else(|| source.id.clone()),
                "resource": source.resource,
                "original": original.display().to_string(),
                "candidate": candidate,
                "exists": original.exists(),
                "original_bytes": std::fs::metadata(&original).map(|m| m.len()).unwrap_or(0),
                "proxy": record,
                "proxy_ready": proxy_ready,
                "proxy_fresh": proxy_ready && !proxy_stale,
                "proxy_stale": proxy_stale,
                "proxy_status": proxy_status,
            }));
        }
        Ok(json!({
            "proxy_dir": proxies::proxy_dir(&self.dir).display().to_string(),
            "sources": sources,
            "proxies": proxies::proxies_json(&records),
            "ready": ready,
            "stale": stale,
            "missing": missing,
        }))
    }

    /// `media.proxy`: build (or reuse) an editing proxy for one bin source.
    /// Params: `{ source_id, height?, force? }`. The original media and the
    /// project model are untouched; the proxy is written to `proxies/` inside
    /// the session and recorded in the proxy index.
    fn media_proxy(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let source_id = required_str(params, "source_id", "media.proxy")?;
        let state = session.state()?;
        let source = state
            .engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == source_id)
            .cloned()
            .ok_or_else(|| RpcError::invalid_params(format!("unknown source_id '{source_id}'")))?;
        let original = self.media_target(&session, params)?;
        let explicit_height = match params.get("height") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let n = int_param(value, "height")?;
                if !(64..=2160).contains(&n) {
                    return Err(RpcError::invalid_params("'height' must be between 64 and 2160"));
                }
                Some(n as u32)
            }
        };
        let force = match params.get("force") {
            None | Some(Value::Null) => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid_params("'force' must be a boolean"))?,
        };
        let mut records = proxies::load_index(&self.dir);
        let now = unix_millis() as u64 / 1000;
        let build = proxies::build_proxy(
            &self.dir,
            &source.id,
            &source.resource,
            &original,
            explicit_height,
            force,
            &records,
            now,
        )
        .map_err(RpcError::application)?;
        let reused = !build.replaced_existing
            && records.iter().any(|r| r == &build.record);
        proxies::merge_records(&mut records, std::slice::from_ref(&build.record));
        proxies::save_index(&self.dir, &records)?;
        let _ = append_render_event(
            &self.dir,
            "media.proxy",
            &self.caller.actor,
            json!({
                "source_id": source.id,
                "proxy": build.record.proxy,
                "height": build.record.height,
                "reused": reused,
                "proxy_bytes": build.record.proxy_bytes,
            }),
        );
        Ok(json!({
            "source_id": source.id,
            "resource": source.resource,
            "proxy": build.record.proxy,
            "width": build.record.width,
            "height": build.record.height,
            "target_height": build.record.target_height,
            "original_bytes": build.record.original_bytes,
            "proxy_bytes": build.record.proxy_bytes,
            "reused": reused,
            "replaced": build.replaced_existing,
            "record": build.record,
        }))
    }

    /// `media.proxy.delete`: remove the editing proxy for one bin source.
    /// Params: `{ source_id }`. Original media and the project model are
    /// untouched; orphaned proxy files for the source are removed too.
    fn media_proxy_delete(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let source_id = required_str(params, "source_id", "media.proxy.delete")?;
        let state = session.state()?;
        let source = state
            .engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == source_id)
            .cloned()
            .ok_or_else(|| RpcError::invalid_params(format!("unknown source_id '{source_id}'")))?;
        let mut records = proxies::load_index(&self.dir);
        let removal = proxies::delete_proxies(&self.dir, &source.id, &mut records);
        let deleted = removal.removed_records > 0 || !removal.removed_files.is_empty();
        if deleted {
            proxies::save_index(&self.dir, &records)?;
            let _ = append_render_event(
                &self.dir,
                "media.proxy_deleted",
                &self.caller.actor,
                json!({
                    "source_id": source.id,
                    "removed_records": removal.removed_records,
                    "removed_files": removal.removed_files.len(),
                    "freed_bytes": removal.freed_bytes,
                }),
            );
        }
        Ok(json!({
            "source_id": source.id,
            "resource": source.resource,
            "deleted": deleted,
            "removed_records": removal.removed_records,
            "removed_files": removal.removed_files,
            "freed_bytes": removal.freed_bytes,
        }))
    }

    /// `render.presets` helper lives in the dispatcher; this validates and
    /// normalises an enqueue request's export parameters.
    fn render_enqueue(&self, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let status = session.status()?;
        let planned = self.normalise_render_params(
            &session,
            &status,
            "render.start",
            params,
            self.caller.origin,
        )?;
        let out_path = planned.out_path.clone();
        if out_path.exists()
            && self.caller.origin == Origin::Ai
            && session.mode()? != SessionMode::Autonomous
        {
            let mut stored = params.clone();
            if let Some(object) = stored.as_object_mut() {
                object.insert("out".into(), Value::String(out_path.display().to_string()));
            }
            let state = session.state()?;
            let base_revision = state.engine.revision();
            let (approval, _) = control::request_approval(
                &self.dir,
                ApprovalAction::Render {
                    method: "render.enqueue".to_string(),
                    params: stored,
                },
                &self.caller.actor,
                base_revision,
                &format!(
                    "overwriting existing export '{}' needs approval",
                    out_path.display()
                ),
            )?;
            return Ok(json!({
                "status": "pending_approval",
                "approval": approval,
            }));
        }
        self.execute_enqueue(&session, params, false)
    }

    fn execute_enqueue(
        &self,
        session: &Session,
        params: &Value,
        approved: bool,
    ) -> Result<Value, RpcError> {
        let status = session.status()?;
        let path_origin = if approved { Origin::Human } else { self.caller.origin };
        let new_job = self.prepare_new_job(session, &status, params, path_origin)?;
        let job = jobs::enqueue(&self.dir, new_job)?;
        let _ = append_render_event(
            &self.dir,
            "render.enqueued",
            &self.caller.actor,
            json!({
                "job": job.id,
                "out": job.out,
                "format": job.format,
                "start": job.start,
                "frames": job.frames,
                "revision": job.revision,
                "snapshot": job.snapshot,
            }),
        );
        let all = jobs::list(&self.dir)?;
        Ok(json!({
            "status": "queued",
            "job": job,
            "counts": jobs::counts(&all),
        }))
    }

    /// Validate an enqueue or queued-job edit request and pin the current
    /// project revision, snapshot, plan and profile as one `NewJob`.
    fn prepare_new_job(
        &self,
        session: &Session,
        status: &crate::session::SessionStatus,
        params: &Value,
        path_origin: Origin,
    ) -> Result<jobs::NewJob, RpcError> {
        let method = "render.start";
        let planned = self.normalise_render_params(session, status, method, params, path_origin)?;
        let out_path = planned.out_path.clone();
        let format = planned.format;
        let preset_id = planned.preset_id.clone();
        let start = planned.start;
        let frames = planned.frames;
        let mut normalised = params.clone();
        if let Some(object) = normalised.as_object_mut() {
            object.insert("out".into(), Value::String(out_path.display().to_string()));
            object.insert("format".into(), Value::String(format.as_str().to_string()));
            object.insert("preset".into(), Value::String(planned.preset.clone()));
            object.insert("crf".into(), json!(planned.crf));
            object.insert("no_audio".into(), json!(planned.no_audio));
            object.insert("start".into(), json!(start));
            object.insert("frames".into(), json!(frames));
            object.insert("faststart".into(), json!(planned.faststart));
            if let Some((w, h)) = planned.draft_dims {
                object.insert("width".into(), json!(w));
                object.insert("height".into(), json!(h));
            }
            object.insert("proxies".into(), json!(planned.proxies));
            if let Some(id) = &preset_id {
                object.insert("preset_id".into(), Value::String(id.clone()));
            } else {
                object.remove("preset_id");
            }
        }
        let label = params
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let name = Path::new(&out_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| out_path.display().to_string());
                format!("{name} ({start}+{frames})")
            });
        // Freeze the project, planned request and project profile as they are
        // right now. The queued job renders this immutable snapshot with these
        // pinned values, so edits (including timeline and profile changes)
        // made before the worker picks the job up never leak into the export.
        //
        // Approval-gated `render.enqueue` requests reach this function only
        // from `approval_approve` once a human approves, so their snapshot,
        // plan and profile are pinned at approval time, not when the AI first
        // asked. Approval semantics are unchanged.
        let (revision, snapshot) = session.create_render_snapshot()?;
        let out_string = out_path.display().to_string();
        let plan = jobs::PinnedRenderPlan {
            out: out_string.clone(),
            format: format.as_str().to_string(),
            preset_id: preset_id.clone(),
            preset: planned.preset.clone(),
            crf: planned.crf,
            no_audio: planned.no_audio,
            start,
            frames,
            faststart: planned.faststart,
            draft_width: planned.draft_dims.map(|(width, _)| width),
            draft_height: planned.draft_dims.map(|(_, height)| height),
            proxies: planned.proxies,
        };
        Ok(jobs::NewJob {
            method: method.to_string(),
            label,
            params: normalised,
            out: out_string,
            format: format.as_str().to_string(),
            preset_id,
            start,
            frames,
            revision: Some(revision),
            snapshot: Some(snapshot),
            plan: Some(plan),
            profile: Some(status.profile.clone()),
        })
    }

    /// Replace the parameters of a queued job with a freshly pinned snapshot
    /// and plan, keeping its id and queue position.
    fn execute_update(
        &self,
        session: &Session,
        id: &str,
        params: &Value,
        approved: bool,
    ) -> Result<Value, RpcError> {
        let existing = jobs::get(&self.dir, id)?;
        if existing.status != "queued" {
            return Err(RpcError::application(format!(
                "render job '{id}' is {} and cannot be edited",
                existing.status
            )));
        }
        let status = session.status()?;
        let path_origin = if approved { Origin::Human } else { self.caller.origin };
        let new_job = self.prepare_new_job(session, &status, params, path_origin)?;
        let job = jobs::update_queued(&self.dir, id, new_job)?;
        let _ = append_render_event(
            &self.dir,
            "render.updated",
            &self.caller.actor,
            json!({
                "job": job.id,
                "out": job.out,
                "format": job.format,
                "start": job.start,
                "frames": job.frames,
                "revision": job.revision,
                "snapshot": job.snapshot,
            }),
        );
        let all = jobs::list(&self.dir)?;
        Ok(json!({
            "status": "queued",
            "job": job,
            "counts": jobs::counts(&all),
        }))
    }

    /// `render.update`: edit a queued job's request. The job keeps its id and
    /// position but is re-pinned against the current project revision.
    fn render_update(&self, params: &Value) -> Result<Value, RpcError> {
        let id = required_str(params, "id", "render.update")?;
        let session = self.session()?;
        let existing = jobs::get(&self.dir, &id)?;
        if existing.status != "queued" {
            return Err(RpcError::application(format!(
                "render job '{id}' is {} and cannot be edited",
                existing.status
            )));
        }
        let status = session.status()?;
        let planned = self.normalise_render_params(
            &session,
            &status,
            "render.start",
            params,
            self.caller.origin,
        )?;
        let out_path = planned.out_path.clone();
        // Repointing an AI queued job at an existing file needs human approval,
        // the same as enqueueing over an existing export.
        if out_path.exists()
            && self.caller.origin == Origin::Ai
            && session.mode()? != SessionMode::Autonomous
        {
            let mut stored = params.clone();
            if let Some(object) = stored.as_object_mut() {
                object.insert("id".into(), Value::String(id.clone()));
                object.insert("out".into(), Value::String(out_path.display().to_string()));
            }
            let state = session.state()?;
            let base_revision = state.engine.revision();
            let (approval, _) = control::request_approval(
                &self.dir,
                ApprovalAction::Render {
                    method: "render.update".to_string(),
                    params: stored,
                },
                &self.caller.actor,
                base_revision,
                &format!(
                    "overwriting existing export '{}' needs approval",
                    out_path.display()
                ),
            )?;
            return Ok(json!({
                "status": "pending_approval",
                "approval": approval,
            }));
        }
        self.execute_update(&session, &id, params, false)
    }

    /// `render.duplicate`: copy a queued job to the end of the queue with a new
    /// snapshot file and a unique output path.
    fn render_duplicate(&self, params: &Value) -> Result<Value, RpcError> {
        let id = required_str(params, "id", "render.duplicate")?;
        let _ = self.fail_stale_jobs();
        let job = jobs::duplicate(&self.dir, &id)?;
        let _ = append_render_event(
            &self.dir,
            "render.duplicated",
            &self.caller.actor,
            json!({
                "job": job.id,
                "source": id,
                "out": job.out,
                "format": job.format,
                "start": job.start,
                "frames": job.frames,
                "revision": job.revision,
                "snapshot": job.snapshot,
            }),
        );
        let all = jobs::list(&self.dir)?;
        Ok(json!({
            "status": "queued",
            "job": job,
            "counts": jobs::counts(&all),
        }))
    }

    /// `render.move`: move a queued job to `to_index` in the queue list.
    fn render_move(&self, params: &Value) -> Result<Value, RpcError> {
        let id = required_str(params, "id", "render.move")?;
        let to_index = match params.get("to_index") {
            Some(value) => int_param(value, "to_index")?,
            None => return Err(RpcError::invalid_params("missing 'to_index'")),
        };
        if to_index < 0 {
            return Err(RpcError::invalid_params("'to_index' must be non-negative"));
        }
        let _ = self.fail_stale_jobs();
        let job = jobs::move_to(&self.dir, &id, to_index as usize)?;
        let _ = append_render_event(
            &self.dir,
            "render.reordered",
            &self.caller.actor,
            json!({ "job": job.id, "to_index": to_index, "out": job.out }),
        );
        let all = jobs::list(&self.dir)?;
        Ok(json!({
            "status": "queued",
            "job": job,
            "counts": jobs::counts(&all),
        }))
    }

    /// Fail jobs left `running` by a dead worker (no live worker lock) so the
    /// queue never reports a phantom running job until the next worker starts.
    fn fail_stale_jobs(&self) -> Result<(), RpcError> {
        let failed = jobs::fail_stale_running(&self.dir)?;
        for job in failed {
            let _ = append_render_event(
                &self.dir,
                "render.job_failed",
                &self.caller.actor,
                json!({
                    "job": job.id,
                    "status": job.status,
                    "out": job.out,
                    "revision": job.revision,
                    "error": job.error,
                }),
            );
        }
        Ok(())
    }

    /// `render.queue`: list queue jobs (optionally `status` filter) + counts.
    fn render_queue(&self, params: &Value) -> Result<Value, RpcError> {
        let _ = self.fail_stale_jobs();
        let all = jobs::list(&self.dir)?;
        let filter = params
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let listed: Vec<&jobs::RenderJob> = all
            .iter()
            .filter(|job| filter.is_none_or(|status| job.status == status))
            .collect();
        Ok(json!({
            "jobs": listed,
            "counts": jobs::counts(&all),
            "running": all.iter().any(|job| job.status == "running"),
            "worker_pid": self.render_worker_pid(),
        }))
    }

    fn render_worker_pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.dir.join("render-worker.pid"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
    }

    /// `render.status`: queue summary, or one job when `id` is given. Safe to
    /// poll while the worker encodes (lock-free read of the queue file).
    fn render_status(&self, params: &Value) -> Result<Value, RpcError> {
        let _ = self.fail_stale_jobs();
        let all = jobs::list(&self.dir)?;
        let running = all.iter().any(|job| job.status == "running");
        let pid = self.render_worker_pid();
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(id) = id {
            let job = all
                .iter()
                .find(|job| job.id == id)
                .cloned()
                .ok_or_else(|| RpcError::application(format!("render job '{id}' not found")))?;
            return Ok(json!({
                "job": job,
                "counts": jobs::counts(&all),
                "running": running,
                "worker_pid": pid,
            }));
        }
        Ok(json!({
            "jobs": all,
            "counts": jobs::counts(&all),
            "running": running,
            "worker_pid": pid,
        }))
    }

    /// `render.run_next`: claim the next queued job and render it through the
    /// same code path as `render.start`. Returns `{ran: false}` when the queue
    /// has no queued jobs. Each job runs under its own session lock.
    ///
    /// The job renders the immutable snapshot taken when it was enqueued using
    /// the render plan and project profile pinned with it, so the output is
    /// always the project revision, planned parameters and profile recorded on
    /// the job, regardless of later timeline/profile edits. A job without a
    /// snapshot or pinned plan/profile (legacy queue record), or whose
    /// snapshot file has gone missing or escapes the session directory, is
    /// refused explicitly and failed; it never falls back to the session's
    /// current state.
    fn render_run_next(&self) -> Result<Value, RpcError> {
        // Hold the session's worker lock for the whole encode so queue polls
        // can tell a live worker from one that died mid-job.
        let _worker = match jobs::try_acquire_worker(&self.dir) {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                return Err(RpcError::application(
                    "another render worker is already running for this session",
                ))
            }
            Err(err) => return Err(err.into()),
        };
        let Some(job) = jobs::claim_next(&self.dir)? else {
            return Ok(json!({ "ran": false, "job": Value::Null }));
        };
        let _ = append_render_event(
            &self.dir,
            "render.job_started",
            &self.caller.actor,
            json!({
                "job": job.id,
                "out": job.out,
                "method": job.method,
                "revision": job.revision,
                "snapshot": job.snapshot,
            }),
        );
        let session = self.session()?;
        let outcome = match job.snapshot.as_deref() {
            None => Err(match job.revision {
                Some(revision) => format!(
                    "queued job has no project snapshot for revision {revision}; refusing to render (re-enqueue the job)"
                ),
                None => "queued before project revision snapshots existed; refusing to render a newer revision (cancel and re-enqueue the job)".to_string(),
            }),
            Some(reference) => match resolve_queue_snapshot(&self.dir, reference) {
                Err(message) => Err(message),
                Ok(path) if !path.is_file() => Err(format!(
                    "project snapshot for revision {} is missing ({}); refusing to render a different revision",
                    job.revision
                        .map(|r| r.to_string())
                        .unwrap_or_else(|| "?".into()),
                    path.display()
                )),
                Ok(path) => match (&job.plan, &job.profile) {
                    (Some(plan), Some(profile)) => self
                        .execute_render_from(
                            &session,
                            &job.method,
                            &job.params,
                            &self.caller.actor,
                            true,
                            Some(QueuedRender {
                                job_id: &job.id,
                                snapshot: &path,
                                revision: job.revision,
                                plan,
                                profile,
                            }),
                        )
                        .map_err(|err| err.message),
                    (None, _) | (_, None) => Err(format!(
                        "queued job for revision {} has no pinned render plan/profile; refusing to render (re-enqueue the job)",
                        job.revision
                            .map(|r| r.to_string())
                            .unwrap_or_else(|| "?".into())
                    )),
                },
            },
        };
        let finished = if outcome.is_err() && jobs::cancel_requested(&self.dir, &job.id) {
            match jobs::mark_cancelled(&self.dir, &job.id)? {
                Some(cancelled) => cancelled,
                None => jobs::finish(
                    &self.dir,
                    &job.id,
                    match &outcome {
                        Ok(value) => Ok(value.clone()),
                        Err(message) => Err(message.clone()),
                    },
                )?,
            }
        } else {
            jobs::finish(
                &self.dir,
                &job.id,
                match &outcome {
                    Ok(value) => Ok(value.clone()),
                    Err(message) => Err(message.clone()),
                },
            )?
        };
        let kind = match finished.status.as_str() {
            "completed" => "render.job_finished",
            "cancelled" => "render.job_cancelled",
            _ => "render.job_failed",
        };
        let _ = append_render_event(
            &self.dir,
            kind,
            &self.caller.actor,
            json!({
                "job": finished.id,
                "status": finished.status,
                "out": finished.out,
                "revision": finished.revision,
                "error": finished.error,
            }),
        );
        Ok(json!({
            "ran": true,
            "job": finished,
            "counts": jobs::counts(&jobs::list(&self.dir)?),
        }))
    }

    /// `render.cancel`: cancel a queued job, or request cancellation of a
    /// running job (`status: "cancelling"`; the worker kills melt and records
    /// the job as cancelled).
    fn render_cancel(&self, params: &Value) -> Result<Value, RpcError> {
        let id = required_str(params, "id", "render.cancel")?;
        // A running job whose worker is gone is failed first (releasing its
        // snapshot); cancelling then reports that it is no longer running.
        let _ = self.fail_stale_jobs();
        let job = jobs::cancel(&self.dir, &id)?;
        if job.status == "running" {
            let _ = append_render_event(
                &self.dir,
                "render.cancel_requested",
                &self.caller.actor,
                json!({ "job": job.id, "out": job.out }),
            );
            return Ok(json!({
                "status": "cancelling",
                "job": job,
                "counts": jobs::counts(&jobs::list(&self.dir)?),
            }));
        }
        let _ = append_render_event(
            &self.dir,
            "render.cancelled",
            &self.caller.actor,
            json!({ "job": job.id, "out": job.out }),
        );
        Ok(json!({
            "status": "cancelled",
            "job": job,
            "counts": jobs::counts(&jobs::list(&self.dir)?),
        }))
    }

    fn render_request(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        let session = self.session()?;
        let origin = self.caller.origin;
        let status = session.status()?;
        let planned = self.normalise_render_params(&session, &status, method, params, origin)?;
        let out_path = planned.out_path.clone();
        // Writing over an existing export needs human approval for AI callers
        // in suggest_only/co_edit; autonomous mode may overwrite inside the
        // session directory.
        if out_path.exists() && origin == Origin::Ai && session.mode()? != SessionMode::Autonomous {
            let mut stored = params.clone();
            if let Some(object) = stored.as_object_mut() {
                object.insert(
                    "out".into(),
                    Value::String(out_path.display().to_string()),
                );
            }
            let state = session.state()?;
            let base_revision = state.engine.revision();
            let (approval, _) = control::request_approval(
                &self.dir,
                ApprovalAction::Render {
                    method: method.to_string(),
                    params: stored,
                },
                &self.caller.actor,
                base_revision,
                &format!(
                    "overwriting existing export '{}' needs approval",
                    out_path.display()
                ),
            )?;
            return Ok(json!({
                "status": "pending_approval",
                "approval": approval,
            }));
        }
        self.execute_render(&session, method, params, &self.caller.actor, false)
    }

    /// Validate and normalise every render parameter once for immediate
    /// renders, approval re-runs and `render.enqueue` (whose normalised result
    /// becomes the job's pinned plan). Explicit request fields override the
    /// named preset.
    #[allow(clippy::too_many_arguments)]
    fn normalise_render_params(
        &self,
        _session: &Session,
        status: &crate::session::SessionStatus,
        method: &str,
        params: &Value,
        path_origin: Origin,
    ) -> Result<PlannedRender, RpcError> {
        let is_draft = method == "render.draft";
        let preset_id = params
            .get("preset_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let preset = match &preset_id {
            Some(id) => Some(
                jobs::find_preset(id)
                    .ok_or_else(|| RpcError::invalid_params(format!("unknown render preset '{id}'")))?,
            ),
            None => None,
        };
        let format = match params.get("format").and_then(Value::as_str).map(str::trim) {
            Some(raw) if !raw.is_empty() => RenderFormat::parse(raw)
                .ok_or_else(|| RpcError::invalid_params(format!("unknown render format '{raw}'")))?,
            _ => match &preset {
                Some(preset) => RenderFormat::parse(&preset.format).unwrap_or(RenderFormat::Mp4),
                None => RenderFormat::Mp4,
            },
        };
        let out_path = match params.get("out").and_then(Value::as_str).map(str::trim) {
            Some(out) if !out.is_empty() => {
                control::resolve_output_path(&self.dir, out, path_origin)
                    .map_err(|err| RpcError::forbidden(err.to_string()))?
            }
            Some(_) => return Err(RpcError::invalid_params("'out' must not be empty")),
            None if is_draft => {
                // Default draft path is always unique and inside the session.
                let name = if format == RenderFormat::PngSequence {
                    format!("draft-{}-{}-frame-%05d.png", unix_millis(), std::process::id())
                } else {
                    format!("draft-{}-{}.mp4", unix_millis(), std::process::id())
                };
                self.dir.join("drafts").join(name)
            }
            None => {
                return Err(RpcError::invalid_params(
                    "render.start requires a non-empty 'out' path",
                ))
            }
        };
        let start = match params.get("start") {
            None | Some(Value::Null) => 0,
            Some(value) => int_param(value, "start")?,
        };
        if start < 0 {
            return Err(RpcError::invalid_params("'start' must be non-negative"));
        }
        let frames = match params.get("frames") {
            None | Some(Value::Null) if is_draft => {
                let remaining = (status.duration_frames - start).max(0);
                if remaining == 0 {
                    return Err(RpcError::invalid_params(
                        "'start' is at or beyond the end of the project",
                    ));
                }
                remaining.min(75)
            }
            None | Some(Value::Null) => 25,
            Some(value) => int_param(value, "frames")?,
        };
        if frames < 1 {
            return Err(RpcError::invalid_params("'frames' must be at least 1"));
        }
        let x264_preset = params
            .get("preset")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| preset.as_ref().map(|p| p.preset.clone()))
            .unwrap_or_else(|| "ultrafast".to_string());
        let default_crf = if is_draft { 32 } else { 28 };
        let crf = match params.get("crf") {
            None | Some(Value::Null) => preset.as_ref().map(|p| p.crf).unwrap_or(default_crf),
            Some(value) => {
                let crf = int_param(value, "crf")?;
                u32::try_from(crf)
                    .ok()
                    .filter(|v| *v <= 51)
                    .ok_or_else(|| RpcError::invalid_params("'crf' must be between 0 and 51"))?
            }
        };
        let no_audio = match params.get("no_audio") {
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid_params("'no_audio' must be a boolean"))?,
            None => match &preset {
                Some(preset) => !preset.audio || format == RenderFormat::PngSequence,
                None => is_draft || format == RenderFormat::PngSequence,
            },
        };
        let mut draft_dims = None;
        if is_draft {
            let (width, height) = draft_dimensions(&status.profile, params)?;
            draft_dims = Some((width, height));
        }
        // Draft exports default to proxy-swapped media (fast review renders);
        // final deliverables render originals unless proxies are requested.
        let proxies = match params.get("proxies") {
            None | Some(Value::Null) => {
                is_draft || preset_id.as_deref() == Some("mp4_h264_draft")
            }
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid_params("'proxies' must be a boolean"))?,
        };
        let faststart = match params.get("faststart") {
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid_params("'faststart' must be a boolean"))?,
            None => preset.as_ref().is_none_or(|p| p.faststart),
        };
        Ok(PlannedRender {
            out_path,
            format,
            preset_id,
            preset: x264_preset,
            crf,
            no_audio,
            start,
            frames,
            faststart,
            draft_dims,
            proxies,
        })
    }

    fn execute_render(
        &self,
        session: &Session,
        method: &str,
        params: &Value,
        actor: &str,
        approved: bool,
    ) -> Result<Value, RpcError> {
        self.execute_render_from(session, method, params, actor, approved, None)
    }

    /// Render a queued job or an immediate request.
    ///
    /// With `queued: None` the session's current state is materialised to
    /// `working.kdenlive` first and the request is planned against the live
    /// session (immediate renders and approval re-runs). With
    /// `Some(QueuedRender { .. })` the immutable queue snapshot is rendered
    /// with the plan and project profile pinned when the job was enqueued;
    /// live session status/profile is not consulted at all.
    fn execute_render_from(
        &self,
        session: &Session,
        method: &str,
        params: &Value,
        actor: &str,
        approved: bool,
        queued: Option<QueuedRender<'_>>,
    ) -> Result<Value, RpcError> {
        let is_draft = method == "render.draft";
        let path_origin = if approved { Origin::Human } else { self.caller.origin };
        let (planned, source_profile) = match queued {
            Some(queued) => {
                let planned = planned_from_pinned(queued.plan)?;
                let profile = planned.draft_dims.map(|_| queued.profile.clone());
                (planned, profile)
            }
            None => {
                let status = session.status()?;
                let planned =
                    self.normalise_render_params(session, &status, method, params, path_origin)?;
                let profile = planned.draft_dims.map(|_| status.profile.clone());
                (planned, profile)
            }
        };
        let out_path = planned.out_path.clone();
        let start = planned.start;
        let frames = planned.frames;
        let mut options = RenderOptions::new(out_path.clone());
        options.start = start;
        options.frames = frames;
        options.preset = planned.preset.clone();
        options.crf = planned.crf;
        options.no_audio = planned.no_audio;
        options.format = planned.format;
        options.faststart = planned.faststart;
        let draft_dims = planned.draft_dims;
        if let Some((width, height)) = draft_dims {
            options.draft_size = Some((width, height));
            options.source_profile = source_profile;
        }

        let (source_project, project_revision) = match queued {
            Some(queued) => {
                let path = queued.snapshot;
                if !path.is_file() {
                    return Err(RpcError::application(format!(
                        "project snapshot for revision {} is missing ({}); refusing to render a different revision",
                        queued
                            .revision
                            .map(|r| r.to_string())
                            .unwrap_or_else(|| "?".into()),
                        path.display()
                    )));
                }
                (path.to_path_buf(), queued.revision)
            }
            None => {
                // Make sure the working file reflects the full journal before rendering.
                let working = session.working_path();
                let saved = session.save(&working)?;
                (working, Some(saved.revision))
            }
        };
        // Render from a throw-away windowed copy: only the chains and playlist
        // spans active in `[start, start+frames)` are kept, and for draft jobs
        // (or explicit `proxies: true`) bin resources are swapped for their
        // proxies. The project file, journal and snapshot are never modified.
        let (project, temp_window, used_proxies, swapped_resources) =
            match prepare_render_window(&self.dir, &source_project, start, frames, planned.proxies) {
                Some((path, used_proxies, swapped)) => (path.clone(), Some(path), used_proxies, swapped),
                None => (source_project.clone(), None, false, 0),
            };
        let _ = append_render_event(
            &self.dir,
            "render.started",
            actor,
            json!({
                "method": method,
                "out": out_path.display().to_string(),
                "start": start,
                "frames": frames,
                "draft": is_draft,
                "format": planned.format.as_str(),
                "preset_id": planned.preset_id,
                "revision": project_revision,
                "queued": queued.is_some(),
                "used_proxies": used_proxies,
                "swapped_resources": swapped_resources,
            }),
        );
        let rendered = match queued {
            Some(queued) => {
                // Queued jobs report throttled progress into the queue file and
                // poll their cancel marker while melt encodes.
                let job_id = queued.job_id.to_string();
                let mut last_write: Option<std::time::Instant> = None;
                let mut on_progress = |progress: RenderProgress| {
                    let due = last_write.is_none_or(|at| {
                        at.elapsed() >= std::time::Duration::from_millis(300)
                    });
                    if due || progress.percent == 100 {
                        last_write = Some(std::time::Instant::now());
                        let updated_at = SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let _ = jobs::update_progress(
                            &self.dir,
                            &job_id,
                            jobs::JobProgress {
                                frames_done: progress.frames_done,
                                frames_total: progress.frames_total,
                                percent: progress.percent,
                                updated_at,
                            },
                        );
                    }
                };
                let mut should_cancel = || jobs::cancel_requested(&self.dir, &job_id);
                render_project_with_control(
                    &project,
                    &options,
                    Some(RenderControl {
                        on_progress: &mut on_progress,
                        should_cancel: &mut should_cancel,
                    }),
                )
            }
            None => render_project(&project, &options),
        };
        let result = match rendered {
            Ok(result) => result,
            Err(err) => {
                if let Some(path) = &temp_window {
                    let _ = std::fs::remove_file(path);
                }
                let _ = append_render_event(
                    &self.dir,
                    "render.failed",
                    actor,
                    json!({
                        "method": method,
                        "out": out_path.display().to_string(),
                        "revision": project_revision,
                        "used_proxies": used_proxies,
                        "swapped_resources": swapped_resources,
                        "error": err.to_string(),
                    }),
                );
                return Err(err.into());
            }
        };
        if let Some(path) = &temp_window {
            let _ = std::fs::remove_file(path);
        }
        let _ = append_render_event(
            &self.dir,
            "render.finished",
            actor,
            json!({
                "method": method,
                "out": result.output,
                "start": result.start,
                "frames": result.frames,
                "output_bytes": result.output_bytes,
                "elapsed_ms": result.elapsed_ms,
                "draft": is_draft,
                "format": result.format,
                "outputs": result.outputs,
                "revision": project_revision,
                "used_proxies": used_proxies,
                "swapped_resources": swapped_resources,
            }),
        );
        render_response(result, draft_dims, planned.preset_id, project_revision)
    }
}

/// Enqueue-time pinned data for a queued job: the immutable snapshot, the
/// planned request and the project profile captured with it.
#[derive(Clone, Copy)]
struct QueuedRender<'a> {
    job_id: &'a str,
    snapshot: &'a Path,
    revision: Option<u64>,
    plan: &'a jobs::PinnedRenderPlan,
    profile: &'a Profile,
}

/// Rebuild the render plan from a job's pinned enqueue-time fields. No live
/// session status or profile is consulted.
fn planned_from_pinned(plan: &jobs::PinnedRenderPlan) -> Result<PlannedRender, RpcError> {
    let format = RenderFormat::parse(&plan.format).ok_or_else(|| {
        RpcError::application(format!(
            "queued render plan has unknown format '{}'; refusing to render",
            plan.format
        ))
    })?;
    let draft_dims = match (plan.draft_width, plan.draft_height) {
        (Some(width), Some(height)) => Some((width, height)),
        (None, None) => None,
        _ => {
            return Err(RpcError::application(
                "queued render plan has incomplete draft dimensions; refusing to render",
            ))
        }
    };
    Ok(PlannedRender {
        out_path: PathBuf::from(&plan.out),
        format,
        preset_id: plan.preset_id.clone(),
        preset: plan.preset.clone(),
        crf: plan.crf,
        no_audio: plan.no_audio,
        start: plan.start,
        frames: plan.frames,
        faststart: plan.faststart,
        draft_dims,
        proxies: plan.proxies,
    })
}

/// Write a render-only windowed copy of `source` for `[start, start+frames)`,
/// optionally swapping bin resources for their proxies. Returns the temp path
/// plus `(used_proxies, swapped_resources)`, or `None` to render the original
/// (unchanged) project file when windowing and proxy swapping do not apply.
fn prepare_render_window(
    dir: &Path,
    source: &Path,
    start: i64,
    frames: i64,
    use_proxies: bool,
) -> Option<(PathBuf, bool, usize)> {
    let raw = std::fs::read_to_string(source).ok()?;
    let windowed = render_window_xml(&raw, start, frames);
    let windowed_ok = windowed.is_ok();
    let mut xml = windowed.unwrap_or(raw);
    let mut used_proxies = false;
    let mut swapped = 0usize;
    if use_proxies {
        let proxy_list = proxies::load_index(dir);
        if !proxy_list.is_empty() {
            let (swapped_xml, count) = proxies::proxy_project_xml(&xml, &proxy_list);
            if count > 0 {
                xml = swapped_xml;
                used_proxies = true;
                swapped = count;
            }
        }
    }
    if !windowed_ok && !used_proxies {
        return None;
    }
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = dir.join(format!(
        "render-window-{}-{nanos}.kdenlive",
        std::process::id()
    ));
    std::fs::write(&path, xml).ok()?;
    Some((path, used_proxies, swapped))
}

/// Resolve a queue job's snapshot reference against the session directory.
/// Only a single plain file-name component is accepted.
fn resolve_queue_snapshot(session_dir: &Path, reference: &str) -> Result<PathBuf, String> {
    let relative = Path::new(reference);
    let mut components = relative.components();
    let plain = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    if reference.trim().is_empty() || !plain {
        return Err(format!(
            "render queue snapshot reference '{reference}' is not a plain file name; refusing to render"
        ));
    }
    Ok(session_dir.join(relative))
}

/// Validated render request used by `render.start`, `render.draft`,
/// `render.enqueue` and live approval re-runs. `render.run_next` rebuilds the
/// same shape from a job's pinned `jobs::PinnedRenderPlan` instead.
#[derive(Debug, Clone)]
struct PlannedRender {
    out_path: PathBuf,
    format: RenderFormat,
    preset_id: Option<String>,
    preset: String,
    crf: u32,
    no_audio: bool,
    start: i64,
    frames: i64,
    faststart: bool,
    draft_dims: Option<(u32, u32)>,
    proxies: bool,
}

#[derive(Serialize)]
struct RenderResponse<'a> {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset_id: Option<&'a str>,
    /// Project revision the rendered project file was materialised from.
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<u64>,
    #[serde(flatten)]
    render: &'a RenderResult,
}

#[derive(Serialize)]
struct DraftResponse<'a> {
    status: &'static str,
    draft: bool,
    width: u32,
    height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<u64>,
    #[serde(flatten)]
    render: &'a RenderResult,
}

fn render_response(
    result: RenderResult,
    draft_dims: Option<(u32, u32)>,
    preset_id: Option<String>,
    revision: Option<u64>,
) -> Result<Value, RpcError> {
    match draft_dims {
        Some((width, height)) => to_value(DraftResponse {
            status: "completed",
            draft: true,
            width,
            height,
            preset_id: preset_id.as_deref(),
            revision,
            render: &result,
        }),
        None => to_value(RenderResponse {
            status: "completed",
            preset_id: preset_id.as_deref(),
            revision,
            render: &result,
        }),
    }
}

fn append_render_event(
    dir: &Path,
    kind: &str,
    actor: &str,
    data: Value,
) -> Result<(), HostError> {
    events::append_event(
        dir,
        kind,
        EventFields {
            actor: Some(actor.to_string()),
            data,
            ..Default::default()
        },
    )
    .map(|_| ())
}

/// Methods and the scopes they require. `None` means the method is unknown (the
/// dispatcher returns method-not-found).
fn required_scopes(method: &str, params: &Value) -> Option<Vec<Scope>> {
    let scopes = match method {
        "session.context" | "session.status" | "session.lock" | "project.inspect"
        | "timeline.inspect" | "snap.query" | "history.list" | "provenance.list"
        | "events.list" | "events.subscribe" | "approval.list" | "session.recovery"
        | "snapshot.list" | "render.presets" | "render.queue" | "render.status"
        | "media.proxies"
        | "project.templates" | "project.template.capture" => {
            vec![Scope::Observe]
        }
        "session.recover"
        | "session.autosave"
        | "snapshot.create"
        | "snapshot.restore"
        | "backup.restore"
        | "project.restore" => {
            vec![Scope::Edit]
        }
        "session.mode" => {
            if params.get("mode").is_some() {
                vec![Scope::Admin]
            } else {
                vec![Scope::Observe]
            }
        }
        "session.policy" => {
            if params
                .get("prompt_logging")
                .is_some_and(|value| !value.is_null())
            {
                vec![Scope::Admin]
            } else {
                vec![Scope::Observe]
            }
        }
        "token.create" | "token.list" | "token.revoke" | "approval.approve"
        | "approval.reject" => vec![Scope::Admin],
        "edit.propose" => vec![Scope::Observe],
        "edit.apply" | "edit.undo" | "edit.redo" => vec![Scope::Edit],
        "media.probe" | "media.peaks" | "media.analyze" | "media.scopes"
        | "style.analyze" | "style.templates" => vec![Scope::Observe],
        "style.apply" | "style.recut" => vec![Scope::Edit],
        "captions.export" | "edl.export" | "fcpxml.export" | "aaf.export" | "media.thumbnail" | "preview.frame"
        | "preview.contact_sheet" | "render.draft" | "preview.playback" | "media.proxy"
        | "media.proxy.delete" | "render.cancel" | "render.move" => {
            vec![Scope::Render]
        }
        "captions.import" | "edl.import" | "fcpxml.import" | "aaf.import" => vec![Scope::Edit],
        "render.start" | "render.enqueue" | "render.run_next" | "render.duplicate"
        | "render.update" => {
            vec![Scope::Render, Scope::Export]
        }
        "session.save" | "project.archive" => vec![Scope::Export],
        _ => return None,
    };
    Some(scopes)
}

/// Methods that write session files, control state, tokens or outputs.
fn method_locks_session(method: &str, params: &Value) -> bool {
    match method {
        "edit.apply" | "edit.undo" | "edit.redo" | "approval.approve" | "approval.reject"
        | "style.apply" | "style.recut" | "captions.export" | "captions.import" | "edl.export" | "edl.import" | "fcpxml.export" | "fcpxml.import" | "aaf.export" | "aaf.import"
        | "session.save"
        | "session.recover"
        | "session.autosave" | "snapshot.create"
        | "snapshot.restore" | "backup.restore" | "project.archive" | "project.restore"
        | "token.create" | "token.revoke" | "render.start"
        | "render.draft" | "preview.contact_sheet" | "media.thumbnail"
        | "preview.playback" | "media.proxy" | "media.proxy.delete" | "render.enqueue"
        | "render.duplicate" | "render.move" | "render.update" | "render.run_next" => true,
        // `render.cancel` is deliberately lock-free: cancelling a queued job
        // and cancelling a running job (marker file only) must not wait for a
        // `render.run_next` that holds the session lock while melt encodes.
        "session.mode" => params.get("mode").is_some(),
        "session.policy" => params
            .get("prompt_logging")
            .is_some_and(|value| !value.is_null()),
        _ => false,
    }
}

/// The `project_lock` block of `session.context`, taken from the real session
/// lock state: enforced, whether a live process holds it, and who.
fn lock_status_json(dir: &Path) -> Value {
    let status = crate::lock::lock_status(dir);
    json!({
        "enforced": status.enforced,
        "held": status.held,
        "stale": status.stale,
        "pid": status.pid,
        "since": status.since,
        "role": status.role,
        "label": status.label,
        "note": status.note,
    })
}

/// Resolve a bin resource to a file path the way `media_target` does:
/// absolute paths stay as-is; relative ones resolve against the original
/// project directory first, then the session directory.
fn resolve_bin_resource(source_dir: Option<&Path>, session_dir: &Path, resource: &str) -> PathBuf {
    let path = PathBuf::from(resource);
    if path.is_absolute() {
        return path;
    }
    if let Some(dir) = source_dir {
        let joined = dir.join(&path);
        if joined.exists() {
            return joined;
        }
        let in_session = session_dir.join(&path);
        if in_session.exists() {
            return in_session;
        }
        return joined;
    }
    session_dir.join(path)
}

fn float_param(value: &Value, name: &str) -> Result<f64, RpcError> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .ok_or_else(|| RpcError::invalid_params(format!("'{name}' must be a number")))
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn optional_positive_dimension(params: &Value, name: &str) -> Result<Option<u32>, RpcError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let n = int_param(value, name)?;
            if !(2..=8192).contains(&n) {
                return Err(RpcError::invalid_params(format!(
                    "'{name}' must be between 2 and 8192"
                )));
            }
            Ok(Some(n as u32))
        }
    }
}

fn even_round(value: f64) -> u32 {
    ((value / 2.0).round() as u32 * 2).max(2)
}

fn draft_dimensions(profile: &Profile, params: &Value) -> Result<(u32, u32), RpcError> {
    let width = optional_positive_dimension(params, "width")?;
    let height = optional_positive_dimension(params, "height")?;
    let (w, h) = match (width, height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (
            w,
            even_round(f64::from(w) * f64::from(profile.height) / f64::from(profile.width)),
        ),
        (None, Some(h)) => (
            even_round(f64::from(h) * f64::from(profile.width) / f64::from(profile.height)),
            h,
        ),
        (None, None) => {
            let w = even_round(f64::from(profile.width) / 2.0);
            let h = even_round(f64::from(w) * f64::from(profile.height) / f64::from(profile.width));
            (w, h)
        }
    };
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(RpcError::invalid_params("draft dimensions out of range"));
    }
    Ok((w, h))
}

fn contact_sheet_frames(params: &Value, duration: i64) -> Result<Vec<i64>, RpcError> {
    if let Some(value) = params.get("frames") {
        let list = value
            .as_array()
            .ok_or_else(|| RpcError::invalid_params("'frames' must be an array of frame numbers"))?;
        if list.is_empty() {
            return Err(RpcError::invalid_params("'frames' must not be empty"));
        }
        if list.len() > 64 {
            return Err(RpcError::invalid_params("at most 64 frames per contact sheet"));
        }
        let mut frames = Vec::with_capacity(list.len());
        for item in list {
            let frame = int_param(item, "frames")?;
            if frame < 0 {
                return Err(RpcError::invalid_params("frame numbers must be non-negative"));
            }
            if duration > 0 && frame >= duration {
                return Err(RpcError::invalid_params(format!(
                    "frame {frame} is outside the project duration ({duration} frames)"
                )));
            }
            frames.push(frame);
        }
        return Ok(frames);
    }
    let count = match params.get("count") {
        None | Some(Value::Null) => 6usize,
        Some(value) => {
            let n = int_param(value, "count")?;
            if !(1..=64).contains(&n) {
                return Err(RpcError::invalid_params("'count' must be between 1 and 64"));
            }
            n as usize
        }
    };
    let default_end = if duration > 0 { duration } else { 1 };
    let start = match params.get("start") {
        None | Some(Value::Null) => 0,
        Some(value) => int_param(value, "start")?,
    };
    let end = match params.get("end") {
        None | Some(Value::Null) => default_end,
        Some(value) => int_param(value, "end")?,
    };
    if start < 0 {
        return Err(RpcError::invalid_params("'start' must be non-negative"));
    }
    if end <= start {
        return Err(RpcError::invalid_params("'end' must be greater than 'start'"));
    }
    if duration > 0 && start >= duration {
        return Err(RpcError::invalid_params("'start' is at or beyond the project duration"));
    }
    let end = if duration > 0 { end.min(duration) } else { end };
    if end <= start {
        return Err(RpcError::invalid_params("'end' must be greater than 'start'"));
    }
    let mut frames: Vec<i64> = Vec::new();
    for i in 0..count {
        let frame = if count == 1 {
            start + (end - start) / 2
        } else {
            start + (i as i64 * (end - start - 1)) / (count as i64 - 1)
        };
        if !frames.contains(&frame) {
            frames.push(frame);
        }
    }
    Ok(frames)
}

fn required_str(params: &Value, name: &str, method: &str) -> Result<String, RpcError> {
    params
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| RpcError::invalid_params(format!("{method} requires a non-empty '{name}'")))
}

fn string_array_param(params: &Value, name: &str) -> Result<Option<Vec<String>>, RpcError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                let text = item
                    .as_str()
                    .ok_or_else(|| RpcError::invalid_params(format!("'{name}' must contain strings")))?;
                out.push(text.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(RpcError::invalid_params(format!(
            "'{name}' must be an array of strings"
        ))),
    }
}

fn int_param(value: &Value, name: &str) -> Result<i64, RpcError> {
    value
        .as_i64()
        .ok_or_else(|| RpcError::invalid_params(format!("'{name}' must be an integer")))
}

/// Parse an optional snap query from RPC params (`playhead`, `track_id`,
/// `exclude_clip_id`, `near`, `tolerance`).
fn snap_query_from_params(params: &Value) -> Result<SnapQuery, RpcError> {
    let mut query = SnapQuery::default();
    let frame = |name: &str| -> Result<Option<Frame>, RpcError> {
        match params.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => Ok(Some(Frame(int_param(value, name)?))),
        }
    };
    let text = |name: &str| -> Result<Option<String>, RpcError> {
        match params.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_str()
                .map(|s| Some(s.to_string()))
                .ok_or_else(|| RpcError::invalid_params(format!("'{name}' must be a string"))),
        }
    };
    query.playhead = frame("playhead")?;
    query.track_id = text("track_id")?;
    query.exclude_clip_id = text("exclude_clip_id")?;
    query.near = frame("near")?;
    query.tolerance = frame("tolerance")?;
    if query.tolerance.is_some_and(|tolerance| tolerance < Frame::ZERO) {
        return Err(RpcError::invalid_params("'tolerance' must be non-negative"));
    }
    Ok(query)
}

fn actor_param(params: &Value) -> String {
    params
        .get("actor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("rpc")
        .to_string()
}

fn parse_transaction(params: &Value) -> Result<Transaction, RpcError> {
    let tx = params
        .get("transaction")
        .ok_or_else(|| RpcError::invalid_params("missing 'transaction' object in params"))?;
    serde_json::from_value(tx.clone())
        .map_err(|err| RpcError::invalid_params(format!("invalid transaction: {err}")))
}

fn to_value<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|err| RpcError::application(err.to_string()))
}

/// Handle one JSON-RPC 2.0 request object. Returns `None` for notifications
/// (messages without an `id`).
pub fn handle_json_rpc(host: &Host, request: &Value) -> Option<Value> {
    let id = request.get("id").cloned();
    let response_id = id.clone().unwrap_or(Value::Null);
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": response_id,
            "error": { "code": -32600, "message": "invalid request: missing 'method'" }
        }));
    };
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let response = match host.call(method, params) {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": response_id, "result": result }),
        Err(err) => json!({
            "jsonrpc": "2.0",
            "id": response_id,
            "error": { "code": err.code, "message": err.message }
        }),
    };
    if id.is_none() {
        None
    } else {
        Some(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Session;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn init_session(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join("av.kdenlive");
        let dir = std::env::temp_dir().join(format!("widevideo-rpc-test-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Session::init(&project, &dir).unwrap();
        dir
    }

    fn ai_caller() -> Caller {
        Caller {
            actor: "agent:test".into(),
            origin: Origin::Ai,
            scopes: vec![
                Scope::Observe,
                Scope::Edit,
                Scope::Render,
                Scope::Export,
            ],
        }
    }

    fn melt_available() -> bool {
        Path::new(r"C:\Program Files\Kdenlive\bin\melt.exe").exists()
            || std::env::var("WIDEVIDEO_MELT")
                .map(|value| Path::new(&value).exists())
                .unwrap_or(false)
    }

    /// Width and height from a PNG's IHDR chunk (no image crate needed).
    fn png_dimensions(path: &Path) -> (u32, u32) {
        let bytes = fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        assert!(bytes.len() >= 24, "{} is not a PNG", path.display());
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        (
            u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
        )
    }

    /// Commit a `set_profile` edit changing the project resolution and return
    /// the new project revision.
    fn apply_profile_edit(host: &Host, width: u32, height: u32) -> u64 {
        let before = host.call("project.inspect", Value::Null).unwrap();
        let mut profile = before["profile"].clone();
        profile["width"] = json!(width);
        profile["height"] = json!(height);
        profile["description"] = json!(format!("{width}x{height}"));
        let tx = json!({
            "label": "project settings",
            "actor": "human",
            "base_revision": before["revision"],
            "operations": [{ "op": "set_profile", "profile": profile }]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        host.call("project.inspect", Value::Null)
            .unwrap()["revision"]
            .as_u64()
            .unwrap()
    }

    #[test]
    fn dispatches_inspect_propose_apply_undo() {
        let dir = init_session("flow");
        let host = Host::new(&dir).unwrap();

        let status = host.call("project.inspect", Value::Null).unwrap();
        assert_eq!(status["revision"], 0);
        assert_eq!(status["duration_frames"], 500);
        assert_eq!(status["tracks"].as_array().unwrap().len(), 4);
        assert_eq!(status["sources"][0]["id"], "s2");
        assert_eq!(status["sources"][0]["service"], "blipflash");
        assert_eq!(status["mode"], "co_edit");
        assert_eq!(status["pending_approvals"], 0);

        let tx = json!({
            "label": "split at 100",
            "actor": "agent",
            "base_revision": 0,
            "operations": [
                { "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }
            ]
        });

        // Propose is read-only.
        let proposal = host.call("edit.propose", json!({ "transaction": tx })).unwrap();
        assert_eq!(proposal["valid"], true, "{proposal}");
        assert_eq!(host.call("history.list", json!({})).unwrap().as_array().unwrap().len(), 0);

        let commit = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(commit["status"], "committed");
        assert_eq!(commit["entry"]["seq"], 1);
        assert_eq!(commit["entry"]["applied_revision"], 1);
        assert_eq!(commit["undo_depth"], 1);
        assert_eq!(commit["entry"]["actor"], "agent");
        // In-process owner is human, so provenance records origin human.
        assert_eq!(commit["entry"]["origin"], "human");
        assert_eq!(commit["entry"]["transaction_id"], "tx-000001");

        // Stale base_revision is an application error.
        let stale = host.call("edit.apply", json!({ "transaction": tx })).unwrap_err();
        assert_eq!(stale.code, -32000);
        assert!(stale.message.contains("revision conflict"), "{}", stale.message);

        // Invalid operation is rejected with the same code and no journal growth.
        let bad = host.call(
            "edit.apply",
            json!({ "transaction": {
                "label": "bad", "actor": "agent", "base_revision": 1,
                "operations": [{ "op": "remove_clip", "track_id": "v1", "clip_id": "missing" }]
            }}),
        );
        assert!(bad.is_err());
        assert_eq!(host.call("history.list", json!({})).unwrap().as_array().unwrap().len(), 1);

        let undone = host.call("edit.undo", json!({ "actor": "human" })).unwrap();
        assert_eq!(undone["entry"]["kind"], "undo");
        assert_eq!(undone["entry"]["applied_revision"], 2);
        assert_eq!(undone["undo_depth"], 0);
        assert_eq!(undone["redo_depth"], 1);
        let status = host.call("timeline.inspect", json!({})).unwrap();
        assert_eq!(status["revision"], 2);
        assert_eq!(status["tracks"][2]["clips"].as_array().unwrap().len(), 1);

        // Nothing left to undo (redo stack non-empty but undo empty).
        let err = host.call("edit.undo", json!({})).unwrap_err();
        assert!(err.message.contains("nothing to undo"), "{}", err.message);

        let redone = host.call("edit.redo", json!({})).unwrap();
        assert_eq!(redone["entry"]["kind"], "redo");
        assert_eq!(host.call("timeline.inspect", json!({})).unwrap()["tracks"][2]["clips"].as_array().unwrap().len(), 2);

        // Method/param errors use JSON-RPC codes.
        assert_eq!(host.call("nope", json!({})).unwrap_err().code, -32601);
        assert_eq!(host.call("edit.apply", json!({})).unwrap_err().code, -32602);
        assert_eq!(host.call("edit.apply", json!({ "transaction": { "label": "x" } })).unwrap_err().code, -32602);
        assert_eq!(host.call("render.start", json!({})).unwrap_err().code, -32602);
        assert_eq!(host.call("edit.apply", json!([])).unwrap_err().code, -32602);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_rpc_envelope_and_notifications() {
        let dir = init_session("envelope");
        let host = Host::new(&dir).unwrap();

        let response = handle_json_rpc(
            &host,
            &json!({ "jsonrpc": "2.0", "id": 7, "method": "project.inspect" }),
        )
        .unwrap();
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["id"], 7);
        assert_eq!(response["result"]["revision"], 0);

        // Notification (no id) produces no response.
        assert!(handle_json_rpc(
            &host,
            &json!({ "jsonrpc": "2.0", "method": "project.inspect" })
        )
        .is_none());

        let err = handle_json_rpc(&host, &json!({ "jsonrpc": "2.0", "id": "a" })).unwrap();
        assert_eq!(err["id"], "a");
        assert_eq!(err["error"]["code"], -32600);

        let missing = handle_json_rpc(
            &host,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "does.not.exist" }),
        )
        .unwrap();
        assert_eq!(missing["error"]["code"], -32601);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeline_inspect_and_snap_query_expose_core_snap_points() {
        let dir = init_session("snap");
        let host = Host::new(&dir).unwrap();

        // timeline.inspect keeps the status fields and adds snap_points.
        let status = host.call("timeline.inspect", json!({})).unwrap();
        assert_eq!(status["revision"], 0);
        assert_eq!(status["tracks"].as_array().unwrap().len(), 4);
        let points = status["snap_points"].as_array().unwrap();
        // zone start/end, clip starts/ends on a2 and v1 from av.kdenlive.
        let frames: Vec<i64> = points.iter().map(|p| p["frame"].as_i64().unwrap()).collect();
        assert!(frames.contains(&0) && frames.contains(&76) && frames.contains(&500));
        assert!(points.iter().any(|p| p["kind"] == "clip_start" && p["clip_id"] == "c2" && p["track_id"] == "a2"));
        assert!(points.iter().any(|p| p["kind"] == "zone_end" && p["frame"] == 76));
        assert!(status.get("nearest_snap").is_none());

        // The query params narrow the snap points and add nearest_snap.
        let narrowed = host
            .call(
                "timeline.inspect",
                json!({ "playhead": 50, "track_id": "v1", "near": 47, "tolerance": 5 }),
            )
            .unwrap();
        let narrowed_points = narrowed["snap_points"].as_array().unwrap();
        assert!(narrowed_points.iter().all(|p| p.get("track_id").is_none() || p["track_id"] == "v1"));
        assert!(narrowed_points.iter().any(|p| p["kind"] == "playhead" && p["frame"] == 50));
        assert_eq!(narrowed["nearest_snap"]["frame"], 50);
        assert_eq!(narrowed["nearest_snap"]["kind"], "playhead");

        // snap.query returns just {snap_points, nearest}.
        let snap = host
            .call("snap.query", json!({ "near": 3, "tolerance": 3 }))
            .unwrap();
        assert!(snap["snap_points"].as_array().unwrap().len() >= 3);
        assert_eq!(snap["nearest"]["frame"], 0);
        assert_eq!(snap["nearest"]["kind"], "zone_start");

        // Out of tolerance: nearest is null.
        let none = host
            .call("snap.query", json!({ "near": 300, "tolerance": 10 }))
            .unwrap();
        assert!(none["nearest"].is_null());

        // exclude_clip_id drops that clip's edges.
        let excluded = host
            .call("snap.query", json!({ "exclude_clip_id": "c2-2" }))
            .unwrap();
        assert!(excluded["snap_points"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["clip_id"] != "c2-2"));

        // Bad params are JSON-RPC invalid-params errors.
        assert_eq!(
            host.call("snap.query", json!({ "tolerance": -1 })).unwrap_err().code,
            -32602
        );
        assert_eq!(
            host.call("timeline.inspect", json!({ "playhead": "x" })).unwrap_err().code,
            -32602
        );

        // Edits that move the playhead-independent geometry are reflected.
        let commit = host
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "split v1",
                    "actor": "agent",
                    "base_revision": 0,
                    "operations": [{ "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }]
                }}),
            )
            .unwrap();
        assert_eq!(commit["entry"]["applied_revision"], 1);
        let after = host.call("snap.query", json!({ "track_id": "v1", "exclude_clip_id": "right" })).unwrap();
        assert!(after["snap_points"].as_array().unwrap().iter().any(|p| p["kind"] == "clip_end" && p["frame"] == 100));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ai_mode_approvals_and_provenance() {
        let dir = init_session("approval");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        let split = json!({
            "label": "split at 100",
            "actor": "agent:test",
            "base_revision": 0,
            "operations": [
                { "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }
            ]
        });
        let remove = |base: u64| {
            json!({
                "label": "remove right half",
                "actor": "agent:test",
                "base_revision": base,
                "idempotency_key": "agent-remove-1",
                "operations": [
                    { "op": "remove_clip", "track_id": "v1", "clip_id": "right" }
                ]
            })
        };

        // co_edit (default): non-destructive AI edit commits immediately and is
        // attributed to the AI origin.
        let committed = agent.call("edit.apply", json!({ "transaction": split })).unwrap();
        assert_eq!(committed["status"], "committed");
        assert_eq!(committed["entry"]["origin"], "ai");
        assert_eq!(committed["entry"]["transaction_id"], "tx-000001");
        assert!(committed["entry"].get("approval_id").is_none());

        // AI must pass base_revision.
        let no_base = agent
            .call("edit.apply", json!({ "transaction": {
                "label": "no base", "actor": "agent:test",
                "operations": [{ "op": "set_zone", "zone": null }]
            }}))
            .unwrap_err();
        assert!(no_base.message.contains("base_revision"), "{}", no_base.message);

        // Destructive AI edit in co_edit is queued, not committed.
        let pending = agent.call("edit.apply", json!({ "transaction": remove(1) })).unwrap();
        assert_eq!(pending["status"], "pending_approval");
        let approval_id = pending["approval"]["id"].as_str().unwrap().to_string();
        assert_eq!(approval_id, "apr-0001");
        assert_eq!(pending["approval"]["status"], "pending");
        assert!(pending["approval"]["reason"].as_str().unwrap().contains("destructive"));
        assert_eq!(agent.call("history.list", json!({})).unwrap().as_array().unwrap().len(), 1);
        assert_eq!(agent.call("project.inspect", json!({})).unwrap()["pending_approvals"], 1);

        // Retrying the same pending edit (same idempotency key and payload) dedupes.
        let again = agent.call("edit.apply", json!({ "transaction": remove(1) })).unwrap();
        assert_eq!(again["approval"]["id"], approval_id);

        // AI callers cannot approve their own requests, even with an edit token.
        let self_approve = agent
            .call("approval.approve", json!({ "id": approval_id }))
            .unwrap_err();
        assert_eq!(self_approve.code, -32003);

        // Owner approves: the transaction commits with AI origin and approval provenance.
        let approved = owner
            .call("approval.approve", json!({ "id": approval_id, "note": "fine" }))
            .unwrap();
        assert_eq!(approved["approval"]["status"], "committed");
        assert_eq!(approved["approval"]["decided_by"], "owner");
        assert_eq!(approved["approval"]["note"], "fine");
        assert_eq!(approved["commit"]["entry"]["seq"], 2);
        assert_eq!(approved["commit"]["entry"]["origin"], "ai");
        assert_eq!(approved["commit"]["entry"]["approval_id"], approval_id);
        assert_eq!(approved["commit"]["entry"]["approved_by"], "owner");
        assert_eq!(approved["approval"]["journal_seq"], 2);
        assert_eq!(approved["commit"]["entry"]["applied_revision"], 2);
        assert_eq!(agent.call("project.inspect", json!({})).unwrap()["pending_approvals"], 0);

        // Approving again fails cleanly.
        assert!(owner.call("approval.approve", json!({ "id": approval_id })).is_err());

        // A retry of the approved, keyed transaction replays the recorded commit.
        let replay = agent.call("edit.apply", json!({ "transaction": remove(1) })).unwrap();
        assert_eq!(replay["status"], "committed");
        assert_eq!(replay["idempotent_replay"], true);
        assert_eq!(replay["entry"]["seq"], 2);

        // Stale AI transactions are rejected before an approval is created.
        let stale = agent
            .call("edit.apply", json!({ "transaction": {
                "label": "stale remove", "actor": "agent:test", "base_revision": 1,
                "operations": [{ "op": "remove_clip", "track_id": "v1", "clip_id": "right" }]
            }}))
            .unwrap_err();
        assert!(stale.message.contains("revision conflict"), "{}", stale.message);
        assert_eq!(agent.call("approval.list", json!({ "status": "pending" })).unwrap()["pending"], 0);

        // Switching to suggest_only queues even non-destructive edits and blocks AI undo.
        let mode = owner
            .call("session.mode", json!({ "mode": "suggest_only" }))
            .unwrap();
        assert_eq!(mode["previous"], "co_edit");
        assert_eq!(mode["mode"], "suggest_only");
        let suggestion = agent
            .call("edit.apply", json!({ "transaction": {
                "label": "zone suggestion", "actor": "agent:test", "base_revision": 2,
                "operations": [{ "op": "set_zone", "zone": { "start": 0, "duration": 10 } }]
            }}))
            .unwrap();
        assert_eq!(suggestion["status"], "pending_approval");
        assert!(suggestion["approval"]["reason"].as_str().unwrap().contains("suggest-only"));
        let blocked_undo = agent.call("edit.undo", json!({})).unwrap_err();
        assert!(blocked_undo.message.contains("suggest-only"), "{}", blocked_undo.message);
        // Owner rejects it; nothing changed.
        let rejected = owner
            .call("approval.reject", json!({ "id": suggestion["approval"]["id"], "note": "not now" }))
            .unwrap();
        assert_eq!(rejected["approval"]["status"], "rejected");

        // Autonomous mode lets a destructive AI edit commit directly.
        let autonomous = owner
            .call("session.mode", json!({ "mode": "autonomous" }))
            .unwrap();
        assert_eq!(autonomous["mode"], "autonomous");
        let direct = agent.call("edit.apply", json!({ "transaction": {
            "label": "remove left half (autonomous)", "actor": "agent:test", "base_revision": 2,
            "operations": [{ "op": "remove_clip", "track_id": "v1", "clip_id": "c2-2" }]
        }}))
        .unwrap();
        assert_eq!(direct["status"], "committed");
        assert_eq!(direct["entry"]["origin"], "ai");

        // Provenance queries filter the journal by origin/actor/approval.
        let ai_entries = owner.call("provenance.list", json!({ "origin": "ai" })).unwrap();
        let ai_entries = ai_entries.as_array().unwrap();
        assert_eq!(ai_entries.len(), 3);
        assert!(ai_entries.iter().all(|entry| entry["origin"] == "ai"));
        let approved_entries = owner
            .call("provenance.list", json!({ "approval_id": approval_id }))
            .unwrap();
        assert_eq!(approved_entries.as_array().unwrap().len(), 1);
        assert_eq!(approved_entries[0]["approved_by"], "owner");

        // The event log recorded mode changes, approvals and project changes.
        let events = owner.call("events.list", json!({})).unwrap();
        let kinds: Vec<&str> = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["kind"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"project.changed"));
        assert!(kinds.contains(&"approval.requested"));
        assert!(kinds.contains(&"approval.approved"));
        assert!(kinds.contains(&"approval.rejected"));
        assert!(kinds.contains(&"session.mode_changed"));
        let project_events = owner
            .call("events.list", json!({ "kinds": ["project.changed"], "since": 0, "limit": 2 }))
            .unwrap();
        assert_eq!(project_events["events"].as_array().unwrap().len(), 2);
        assert!(project_events["next_since"].as_u64().unwrap() <= project_events["latest_seq"].as_u64().unwrap());

        let context = agent.call("session.context", json!({})).unwrap();
        assert_eq!(context["actor"], "agent:test");
        assert_eq!(context["origin"], "ai");
        assert_eq!(context["project_lock"]["enforced"], true);
        assert_eq!(context["project_lock"]["held"], false);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prompt_metadata_is_opt_in() {
        let dir = init_session("prompt");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        let tx = |base: u64| {
            json!({
                "transaction": {
                    "label": "trim with prompt", "actor": "agent:test", "base_revision": base,
                    "metadata": { "prompt_hash": "sha256:deadbeef", "model": "test" },
                    "operations": [{ "op": "set_zone", "zone": { "start": 0, "duration": 10 } }]
                }
            })
        };
        // Disabled by default: prompt keys are rejected without side effects.
        let blocked = agent.call("edit.apply", tx(0)).unwrap_err();
        assert!(blocked.message.contains("prompt metadata"), "{}", blocked.message);
        assert!(blocked.message.contains("session.policy"), "{}", blocked.message);
        assert_eq!(owner.call("history.list", json!({})).unwrap().as_array().unwrap().len(), 0);

        // Default policy is visible.
        assert_eq!(owner.call("session.policy", json!({})).unwrap()["prompt_logging"], false);
        // Enabling requires admin.
        let admin_err = agent.call("session.policy", json!({ "prompt_logging": true })).unwrap_err();
        assert_eq!(admin_err.code, -32003);

        let enabled = owner.call("session.policy", json!({ "prompt_logging": true })).unwrap();
        assert_eq!(enabled["prompt_logging"], true);
        assert_eq!(enabled["changed"], true);
        assert_eq!(agent.call("session.context", json!({})).unwrap()["prompt_logging"], true);

        // Now the metadata is stored in the journal and visible in provenance.
        let committed = agent.call("edit.apply", tx(0)).unwrap();
        assert_eq!(committed["status"], "committed");
        assert_eq!(committed["entry"]["metadata"]["prompt_hash"], "sha256:deadbeef");
        assert_eq!(committed["entry"]["metadata"]["model"], "test");
        let provenance = owner
            .call("provenance.list", json!({ "transaction_id": "tx-000001" }))
            .unwrap();
        assert_eq!(provenance[0]["metadata"]["prompt_hash"], "sha256:deadbeef");

        // Events recorded the policy change.
        let events = owner.call("events.list", json!({ "kinds": ["session.policy_changed"] })).unwrap();
        assert_eq!(events["events"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scopes_are_enforced_per_caller_and_tokens_roundtrip() {
        let dir = init_session("scopes");
        let owner = Host::new(&dir).unwrap();

        let created = owner
            .call("token.create", json!({ "actor": "observer", "scopes": ["observe"], "origin": "human" }))
            .unwrap();
        assert_eq!(created["id"], "tok-0001");
        let secret = created["token"].as_str().unwrap().to_string();
        assert_eq!(secret.len(), 64);
        let list = owner.call("token.list", json!({})).unwrap();
        assert_eq!(list["tokens"].as_array().unwrap().len(), 1);
        assert!(list["tokens"][0].get("token").is_none());

        let caller = control::caller_for_token(&dir, &secret).unwrap().unwrap();
        let observer = Host::with_caller(&dir, caller).unwrap();
        assert_eq!(observer.call("project.inspect", json!({})).unwrap()["revision"], 0);
        let forbidden = observer
            .call("edit.apply", json!({ "transaction": {
                "label": "x", "actor": "observer", "base_revision": 0,
                "operations": [{ "op": "set_zone", "zone": null }]
            }}))
            .unwrap_err();
        assert_eq!(forbidden.code, -32003);
        assert!(forbidden.message.contains("edit"), "{}", forbidden.message);
        assert_eq!(observer.call("token.list", json!({})).unwrap_err().code, -32003);
        assert_eq!(observer.call("render.start", json!({ "out": "x.mp4" })).unwrap_err().code, -32003);

        // Revoking invalidates the token immediately.
        let revoked = owner.call("token.revoke", json!({ "id": "tok-0001" })).unwrap();
        assert_eq!(revoked["revoked"]["id"], "tok-0001");
        assert!(control::caller_for_token(&dir, &secret).unwrap().is_none());

        // AI callers cannot write outside the session directory.
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();
        let escape = agent
            .call("session.save", json!({ "out": "../escape.kdenlive" }))
            .unwrap_err();
        assert_eq!(escape.code, -32003);
        assert!(escape.message.contains("access denied"), "{}", escape.message);
        let inside = agent
            .call("session.save", json!({ "out": "exports/inside.kdenlive" }))
            .unwrap();
        assert_eq!(inside["revision"], 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn draft_render_and_contact_sheet_use_real_media() {
        if !melt_available() {
            eprintln!("skipping draft/contact-sheet test: no melt binary found");
            return;
        }
        let dir = init_session("media");
        let owner = Host::new(&dir).unwrap();

        // Draft: small, fast and low resolution.
        let draft = owner
            .call(
                "render.draft",
                json!({ "out": "drafts/small.mp4", "start": 0, "frames": 5, "width": 320 }),
            )
            .unwrap();
        assert_eq!(draft["status"], "completed");
        assert_eq!(draft["draft"], true);
        assert_eq!(draft["width"], 320);
        assert_eq!(draft["height"], 180);
        assert_eq!(draft["frames"], 5);
        assert!(draft["output_bytes"].as_u64().unwrap() > 0);
        let video = &draft["profile_summary"]["video"];
        assert_eq!(video["width"], 320);
        assert_eq!(video["height"], 180);
        assert_eq!(video["nb_frames"], 5);
        assert!(draft["profile_summary"]["audio"].is_null());

        // Default draft output path lives under <session>/drafts and uses
        // half the profile width.
        let default_draft = owner
            .call("render.draft", json!({ "frames": 2 }))
            .unwrap();
        assert_eq!(default_draft["width"], 960);
        assert_eq!(default_draft["height"], 540);
        let default_out = PathBuf::from(default_draft["output"].as_str().unwrap());
        assert!(default_out.starts_with(&dir));
        assert_eq!(default_draft["profile_summary"]["video"]["width"], 960);

        // Contact sheet: 3 frames, 2 columns, 160px tiles -> 320x180 PNG.
        let sheet = owner
            .call(
                "preview.contact_sheet",
                json!({ "frames": [0, 12, 24], "columns": 2, "tile_width": 160, "out": "sheets/sheet.png" }),
            )
            .unwrap();
        assert_eq!(sheet["frames"], json!([0, 12, 24]));
        assert_eq!(sheet["columns"], 2);
        assert_eq!(sheet["rows"], 2);
        assert_eq!(sheet["tile_width"], 160);
        assert_eq!(sheet["tile_height"], 90);
        assert_eq!(sheet["sheet_width"], 320);
        assert_eq!(sheet["sheet_height"], 180);
        let sheet_path = PathBuf::from(sheet["output"].as_str().unwrap());
        assert!(sheet_path.exists());
        assert!(fs::metadata(&sheet_path).unwrap().len() > 0);

        // Even sampling plus validation.
        let sampled = owner
            .call("preview.contact_sheet", json!({ "count": 4, "columns": 4, "tile_width": 96, "out": "sheets/sampled.png" }))
            .unwrap();
        assert_eq!(sampled["frames"].as_array().unwrap().len(), 4);
        assert_eq!(sampled["columns"], 4);
        assert_eq!(sampled["rows"], 1);
        let bad = owner
            .call("preview.contact_sheet", json!({ "frames": [9999] }))
            .unwrap_err();
        assert_eq!(bad.code, -32602);
        assert!(bad.message.contains("outside the project duration"), "{}", bad.message);

        // Render events were recorded; the project revision did not change.
        let events = owner.call("events.list", json!({ "kinds": ["render.started", "render.finished"] })).unwrap();
        assert!(events["events"].as_array().unwrap().len() >= 4);
        assert_eq!(owner.call("project.inspect", json!({})).unwrap()["revision"], 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn overwriting_an_ai_export_needs_approval_and_executes_on_approve() {
        if !melt_available() {
            eprintln!("skipping overwrite-approval test: no melt binary found");
            return;
        }
        let dir = init_session("overwrite");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // First render to a fresh path inside the session commits directly.
        let first = agent
            .call("render.draft", json!({ "out": "drafts/out.mp4", "frames": 2, "width": 160 }))
            .unwrap();
        assert_eq!(first["status"], "completed");

        // Second render to the same path is queued for approval.
        let pending = agent
            .call("render.draft", json!({ "out": "drafts/out.mp4", "frames": 2, "width": 160 }))
            .unwrap();
        assert_eq!(pending["status"], "pending_approval");
        let approval_id = pending["approval"]["id"].as_str().unwrap().to_string();
        assert_eq!(pending["approval"]["action"]["kind"], "render");
        assert!(pending["approval"]["reason"].as_str().unwrap().contains("overwriting"));

        // A second identical request dedupes onto the same pending approval.
        let again = agent
            .call("render.draft", json!({ "out": "drafts/out.mp4", "frames": 2, "width": 160 }))
            .unwrap();
        assert_eq!(again["approval"]["id"], approval_id);

        // Owner approves: the overwrite executes and the approval is committed.
        let approved = owner
            .call("approval.approve", json!({ "id": approval_id }))
            .unwrap();
        assert_eq!(approved["approval"]["status"], "committed");
        assert_eq!(approved["render"]["status"], "completed");
        assert_eq!(approved["render"]["frames"], 2);
        assert!(Path::new(approved["render"]["output"].as_str().unwrap()).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    fn synth_av_clip(ffmpeg: &Path, out: &Path) -> bool {
        std::process::Command::new(ffmpeg)
            .args(["-y", "-v", "error"])
            .args(["-f", "lavfi", "-i", "color=red:s=160x120:d=1"])
            .args(["-f", "lavfi", "-i", "color=blue:s=160x120:d=1"])
            .args(["-f", "lavfi", "-i", "color=green:s=160x120:d=1"])
            .args([
                "-filter_complex",
                "[0:v][1:v][2:v]concat=n=3:v=1:a=0,format=yuv420p[v];sine=f=440:d=3,volume=enable='between(t,1,2)':volume=0[a]",
            ])
            .args(["-map", "[v]", "-map", "[a]", "-r", "25", "-c:v", "libx264", "-preset", "ultrafast"])
            .arg(out)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn media_probe_peaks_analyze_source_ops_and_scope() {
        let ffmpeg = resolve_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
        let ffprobe = resolve_tool(None, "WIDEVIDEO_FFPROBE", "ffprobe.exe", "ffprobe.exe");
        if !ffmpeg.exists() || !ffprobe.exists() {
            eprintln!("skipping media rpc test: no ffmpeg/ffprobe binary found");
            return;
        }
        let dir = init_session("media");
        let clip_path = dir.join("synth.mp4");
        assert!(synth_av_clip(&ffmpeg, &clip_path), "failed to synthesise test clip");
        let host = Host::new(&dir).unwrap();

        // Import the clip into the bin (relative resource resolves in the session dir).
        let commit = host
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "import synth", "actor": "human", "base_revision": 0,
                    "operations": [{ "op": "add_source", "source": {
                        "id": "s-synth", "service": "avformat-novalidate", "resource": "synth.mp4",
                        "length": 75, "caption": "Synth"
                    }}]
                }}),
            )
            .unwrap();
        assert_eq!(commit["status"], "committed", "{commit}");
        assert_eq!(commit["entry"]["inverse_ops"][0]["op"], "remove_source");
        let status = host.call("project.inspect", json!({})).unwrap();
        let sources = status["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 4);
        assert_eq!(sources[3]["id"], "s-synth");
        assert_eq!(sources[3]["caption"], "Synth");
        assert_eq!(sources[3]["length"], 75);

        // Probe by source id and by path.
        let probe = host.call("media.probe", json!({ "source_id": "s-synth" })).unwrap();
        assert_eq!(probe["length_frames"], 75, "{probe}");
        assert_eq!(probe["fps"], 25.0);
        assert_eq!(probe["video"]["width"], 160);
        assert_eq!(probe["video"]["height"], 120);
        assert_eq!(probe["audio"]["codec"], "aac");
        assert!(probe["summary_line"].as_str().unwrap().contains("h264"));
        let by_path = host.call("media.probe", json!({ "path": "synth.mp4" })).unwrap();
        assert_eq!(by_path["length_frames"], 75);

        // Peaks: 6 buckets, audio at start and end, silent middle.
        let peaks = host
            .call("media.peaks", json!({ "source_id": "s-synth", "buckets": 6 }))
            .unwrap();
        let values: Vec<f64> = peaks["peaks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(values.len(), 6);
        assert!(peaks["peak"].as_f64().unwrap() > 0.05, "{peaks}");
        assert!(values[3] < 0.001, "{values:?}");
        assert!(values[0] > 0.05, "{values:?}");
        let bad_buckets = host
            .call("media.peaks", json!({ "source_id": "s-synth", "buckets": 0 }))
            .unwrap_err();
        assert_eq!(bad_buckets.code, -32602);

        // Analyze: one silent second, two scene cuts; overrides are honoured.
        let analysis = host
            .call("media.analyze", json!({ "source_id": "s-synth" }))
            .unwrap();
        assert_eq!(analysis["length_frames"], 75);
        let silence = analysis["silence"]["intervals"].as_array().unwrap();
        assert_eq!(silence.len(), 1, "{analysis}");
        assert!((silence[0]["start_s"].as_f64().unwrap() - 1.0).abs() < 0.15);
        let cuts = analysis["scenes"]["cuts"].as_array().unwrap();
        assert_eq!(cuts.len(), 2, "{analysis}");
        let quiet = host
            .call(
                "media.analyze",
                json!({ "source_id": "s-synth", "silence_min_s": 2.0, "scene_threshold": 0.9 }),
            )
            .unwrap();
        assert!(quiet["silence"]["intervals"].as_array().unwrap().is_empty());
        assert!(quiet["scenes"]["cuts"].as_array().unwrap().is_empty());
        let bad_db = host
            .call("media.analyze", json!({ "source_id": "s-synth", "silence_db": 5.0 }))
            .unwrap_err();
        assert_eq!(bad_db.code, -32602);

        // Thumbnail lands in the session thumbs directory.
        let thumb = host
            .call(
                "media.thumbnail",
                json!({ "source_id": "s-synth", "at_s": 0.5, "max_width": 64 }),
            )
            .unwrap();
        let thumb_path = PathBuf::from(thumb["output"].as_str().unwrap());
        assert!(thumb_path.exists());
        assert!(thumb_path.starts_with(dir.join("thumbs")));
        assert!(thumb["bytes"].as_u64().unwrap() > 0);
        let events = host.call("events.list", json!({ "kinds": ["media.thumbnail"] })).unwrap();
        assert_eq!(events["events"].as_array().unwrap().len(), 1);

        // Generator sources and malformed requests are rejected.
        assert_eq!(
            host.call("media.probe", json!({ "source_id": "s2" })).unwrap_err().code,
            -32602
        );
        assert_eq!(
            host.call("media.probe", json!({ "source_id": "nope" })).unwrap_err().code,
            -32602
        );
        assert_eq!(
            host.call("media.probe", json!({})).unwrap_err().code,
            -32602
        );
        assert_eq!(
            host.call(
                "media.probe",
                json!({ "source_id": "s-synth", "path": "synth.mp4" })
            )
            .unwrap_err()
            .code,
            -32602
        );
        assert_eq!(
            host.call("media.probe", json!({ "path": "missing.mp4" })).unwrap_err().code,
            -32000
        );

        // Place a clip from the imported source, then prove removal is blocked
        // until the clip is gone; save materialises the new producer/chain.
        let placed = host
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "place synth", "actor": "human", "base_revision": 1,
                    "operations": [{ "op": "add_clip", "track_id": "v2", "clip": {
                        "id": "c-synth", "source_id": "s-synth", "start": 200, "duration": 75,
                        "source_in": 0, "speed": 1.0, "effects": []
                    }}]
                }}),
            )
            .unwrap();
        assert_eq!(placed["status"], "committed", "{placed}");
        let blocked = host
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "drop source", "actor": "human", "base_revision": 2,
                    "operations": [{ "op": "remove_source", "source_id": "s-synth" }]
                }}),
            )
            .unwrap_err();
        assert!(blocked.message.contains("in use by clip c-synth"), "{}", blocked.message);
        let saved = host.call("session.save", json!({ "out": "out.kdenlive" })).unwrap();
        assert!(saved["bytes"].as_u64().unwrap() > 0);
        let xml = fs::read_to_string(dir.join("out.kdenlive")).unwrap();
        assert!(xml.contains("synth.mp4"));
        assert!(xml.contains("avformat-novalidate"));

        // Undo the clip, remove the source, save again: producer and bin entry vanish.
        host.call("edit.undo", json!({})).unwrap();
        let removed = host
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "drop source", "actor": "human", "base_revision": 3,
                    "operations": [{ "op": "remove_source", "source_id": "s-synth" }]
                }}),
            )
            .unwrap();
        assert_eq!(removed["status"], "committed", "{removed}");
        host.call("session.save", json!({ "out": "out.kdenlive" })).unwrap();
        let xml = fs::read_to_string(dir.join("out.kdenlive")).unwrap();
        assert!(!xml.contains("synth.mp4"));
        host.call("edit.undo", json!({})).unwrap();
        host.call("session.save", json!({ "out": "out.kdenlive" })).unwrap();
        assert!(fs::read_to_string(dir.join("out.kdenlive")).unwrap().contains("synth.mp4"));

        // AI callers may read media inside the session dir (or the original
        // project dir) but not arbitrary files; scopes gate analysis as Observe.
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();
        let agent_probe = agent.call("media.probe", json!({ "source_id": "s-synth" })).unwrap();
        assert_eq!(agent_probe["length_frames"], 75);
        let outside = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let denied = agent
            .call("media.probe", json!({ "path": outside.display().to_string() }))
            .unwrap_err();
        assert_eq!(denied.code, -32003, "{}", denied.message);
        let mut no_observe = ai_caller();
        no_observe.scopes.retain(|s| *s != Scope::Observe);
        let blind = Host::with_caller(&dir, no_observe).unwrap();
        assert_eq!(
            blind.call("media.probe", json!({ "source_id": "s-synth" })).unwrap_err().code,
            -32003
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_lock_autosave_and_recover_are_exposed_over_rpc() {
        let dir = init_session("durability");
        let host = Host::new(&dir).unwrap();

        // Fresh session: the lock is enforced but neither held nor stale.
        let lock = host.call("session.lock", json!({})).unwrap();
        assert_eq!(lock["enforced"], true, "{lock}");
        assert_eq!(lock["held"], false, "{lock}");
        assert_eq!(lock["stale"], false, "{lock}");
        assert_eq!(lock["pid"], Value::Null, "{lock}");

        // Autosave writes once per revision; a second call is a no-op.
        let first = host.call("session.autosave", json!({})).unwrap();
        assert_eq!(first["written"], true, "{first}");
        assert_eq!(first["revision"], 0, "{first}");
        let second = host.call("session.autosave", json!({})).unwrap();
        assert_eq!(second["written"], false, "{second}");
        assert_eq!(second["timestamp"], first["timestamp"]);
        // The lock file left by the write is reported as stale, not held.
        let lock = host.call("session.lock", json!({})).unwrap();
        assert_eq!(lock["held"], false, "{lock}");
        assert_eq!(lock["stale"], true, "{lock}");

        // Recovery archives the leftover autosave and a repeat is a no-op.
        let recover = host.call("session.recover", json!({})).unwrap();
        assert_eq!(recover["recovered"], true, "{recover}");
        assert_eq!(recover["autosave_revision"], 0, "{recover}");
        assert!(recover["autosave_archived"].as_str().is_some(), "{recover}");
        let clean = host.call("session.recover", json!({})).unwrap();
        assert_eq!(clean["recovered"], false, "{clean}");

        // Autosave/recover need Edit scope; lock status only needs Observe.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert_eq!(
            observer.call("session.autosave", json!({})).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer.call("session.recover", json!({})).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer.call("session.lock", json!({})).unwrap()["enforced"],
            true
        );

        // Both calls are recorded in the durable event log.
        let events = host.call("events.list", json!({})).unwrap();
        let text = events.to_string();
        assert!(text.contains("session.autosaved"), "{text}");
        assert!(text.contains("session.recovered"), "{text}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_profile_operation_changes_profile_and_undoes() {
        let dir = init_session("profile");
        let host = Host::new(&dir).unwrap();
        let before = host.call("project.inspect", Value::Null).unwrap();
        let original = before["profile"].clone();
        let mut profile = original.clone();
        profile["width"] = json!(1280);
        profile["height"] = json!(720);
        profile["frame_rate"] = json!({ "num": 30, "den": 1 });
        profile["display_aspect_num"] = json!(16);
        profile["display_aspect_den"] = json!(9);
        profile["description"] = json!("1280x720 @ 30/1 fps");
        let tx = json!({
            "label": "project settings",
            "actor": "human",
            "base_revision": before["revision"],
            "operations": [{ "op": "set_profile", "profile": profile }]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed");
        let after = host.call("timeline.inspect", json!({})).unwrap();
        assert_eq!(after["profile"]["width"], 1280);
        assert_eq!(after["profile"]["height"], 720);
        assert_eq!(after["profile"]["frame_rate"]["num"], 30);
        assert_eq!(after["profile"]["frame_rate"]["den"], 1);

        let undone = host.call("edit.undo", json!({})).unwrap();
        assert_eq!(undone["entry"]["kind"], "undo");
        let reverted = host.call("timeline.inspect", json!({})).unwrap();
        assert_eq!(reverted["profile"], original);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshots_create_list_restore_and_recovery_reports_state() {
        let dir = init_session("snapshots");
        let host = Host::new(&dir).unwrap();

        // A fresh session is clean and has neither backups nor snapshots yet.
        let recovery = host.call("session.recovery", json!({})).unwrap();
        assert_eq!(recovery["pending"], false, "{recovery}");
        assert_eq!(recovery["revision"], 0, "{recovery}");
        assert!(recovery["backups"].as_array().unwrap().is_empty(), "{recovery}");
        assert!(recovery["snapshots"].as_array().unwrap().is_empty(), "{recovery}");
        assert!(recovery["journal_entries"].as_u64().is_some(), "{recovery}");
        assert!(recovery.get("lock").is_some(), "{recovery}");

        // Split the V1 clip, then name that state.
        let tx = json!({
            "label": "split",
            "actor": "human",
            "base_revision": 0,
            "operations": [
                { "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }
            ]
        });
        host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        let created = host
            .call("snapshot.create", json!({ "name": "rough-cut v1", "note": "first pass" }))
            .unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["name"], "rough-cut v1", "{created}");
        assert_eq!(created["note"], "first pass", "{created}");
        assert_eq!(created["revision"], 1, "{created}");
        assert!(Path::new(created["path"].as_str().unwrap()).exists(), "{created}");
        assert_eq!(
            host.call("snapshot.create", json!({ "name": "   " })).unwrap_err().code,
            -32602
        );
        assert_eq!(
            host.call("snapshot.restore", json!({ "id": id })).unwrap_err().code,
            -32602
        );

        let listed = host.call("snapshot.list", json!({})).unwrap();
        assert_eq!(listed["snapshots"].as_array().unwrap().len(), 1, "{listed}");
        assert_eq!(listed["snapshots"][0]["id"], id.as_str());

        // Undo the live edit: the snapshot keeps the split state.
        host.call("edit.undo", json!({})).unwrap();
        let out = dir.with_file_name(format!(
            "widevideo-rpc-test-restore-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&out);
        let restored = host
            .call("snapshot.restore", json!({ "id": id, "out": out.display().to_string() }))
            .unwrap();
        assert_eq!(restored["session"], out.display().to_string(), "{restored}");
        assert_eq!(restored["status"]["revision"], 1, "{restored}");
        assert_eq!(
            restored["status"]["tracks"][2]["clips"].as_array().unwrap().len(),
            2,
            "{restored}"
        );

        // The restored copy is an ordinary, independently editable session.
        let restored_host = Host::new(&out).unwrap();
        assert_eq!(
            restored_host.call("timeline.inspect", json!({})).unwrap()["tracks"][2]["clips"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            host.call(
                "snapshot.restore",
                json!({ "id": "nope", "out": out.display().to_string() })
            )
            .is_err()
        );

        // Recovery now reports the snapshot, still with nothing to repair.
        let recovery = host.call("session.recovery", json!({})).unwrap();
        assert_eq!(recovery["pending"], false, "{recovery}");
        assert_eq!(recovery["snapshots"].as_array().unwrap().len(), 1, "{recovery}");

        // Scopes: snapshots are edits; listing and recovery are observations.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert_eq!(
            observer.call("snapshot.create", json!({ "name": "x" })).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer
                .call("snapshot.restore", json!({ "id": id, "out": out.display().to_string() }))
                .unwrap_err()
                .code,
            -32003
        );
        assert!(observer.call("snapshot.list", json!({})).is_ok());
        assert!(observer.call("session.recovery", json!({})).is_ok());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn backup_restore_reopens_archived_autosave_and_rejects_bad_names() {
        let dir = init_session("backups");
        let host = Host::new(&dir).unwrap();

        // Autosave, then recover: the leftover autosave is archived under backups/.
        assert_eq!(host.call("session.autosave", json!({})).unwrap()["written"], true);
        let recover = host.call("session.recover", json!({})).unwrap();
        let archived = recover["autosave_archived"].as_str().unwrap().to_string();
        assert!(archived.contains("autosave-rev-0"), "{recover}");
        let name = Path::new(&archived).file_name().unwrap().to_string_lossy().into_owned();
        let recovery = host.call("session.recovery", json!({})).unwrap();
        assert_eq!(recovery["backups"], json!([name]), "{recovery}");

        // Missing parameters, traversal names and unknown files are refused.
        assert_eq!(
            host.call("backup.restore", json!({ "name": "   ", "out": "x" })).unwrap_err().code,
            -32602
        );
        assert_eq!(
            host.call("backup.restore", json!({ "name": name })).unwrap_err().code,
            -32602
        );
        for bad in ["../journal.jsonl", "sub/x.kdenlive", "..\\x.kdenlive", "C:x"] {
            let err = host.call("backup.restore", json!({ "name": bad, "out": "x" })).unwrap_err();
            assert!(err.message.contains("invalid backup name"), "{bad}: {err:?}");
        }
        let err = host
            .call("backup.restore", json!({ "name": "missing.kdenlive", "out": "x" }))
            .unwrap_err();
        assert!(err.message.contains("not found"), "{err:?}");

        // The archived autosave reopens as a fresh, independent session copy.
        let out = dir.with_file_name(format!(
            "widevideo-rpc-test-restore-backup-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&out);
        let restored = host
            .call("backup.restore", json!({ "name": name, "out": out.display().to_string() }))
            .unwrap();
        assert_eq!(restored["session"], out.display().to_string(), "{restored}");
        assert_eq!(restored["name"], name.as_str(), "{restored}");
        assert_eq!(restored["status"]["revision"], 0, "{restored}");
        let original = host.call("timeline.inspect", json!({})).unwrap();
        let restored_host = Host::new(&out).unwrap();
        let copy = restored_host.call("timeline.inspect", json!({})).unwrap();
        assert_eq!(copy["profile"], original["profile"]);
        assert_eq!(copy["tracks"], original["tracks"]);
        assert_eq!(copy["sources"], original["sources"]);
        assert!(out.join("journal.jsonl").is_file());

        // A second recovery of the same revision never overwrites the first
        // archived autosave.
        assert_eq!(host.call("session.autosave", json!({})).unwrap()["written"], true);
        let recover2 = host.call("session.recover", json!({})).unwrap();
        let archived2 = recover2["autosave_archived"].as_str().unwrap().to_string();
        assert_ne!(archived2, archived);
        assert!(Path::new(&archived).exists() && Path::new(&archived2).exists());

        // Restoring a backup needs Edit scope; listing stays Observe.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert_eq!(
            observer
                .call("backup.restore", json!({ "name": name, "out": "x" }))
                .unwrap_err()
                .code,
            -32003
        );
        assert!(observer.call("session.recovery", json!({})).is_ok());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn project_archive_roundtrip_scopes_and_ai_containment() {
        let dir = init_session("archive");
        let host = Host::new(&dir).unwrap();
        let work = dir.with_file_name(format!(
            "widevideo-rpc-archive-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&work);
        let media_src = work.join("media-src");
        fs::create_dir_all(&media_src).unwrap();
        let blue = media_src.join("blue.mp4");
        fs::copy(corpus_file("blue.mp4"), &blue).unwrap();
        let blue_text = blue.display().to_string();

        let tx = json!({
            "label": "import blue and clip",
            "actor": "human",
            "base_revision": 0,
            "operations": [
                {
                    "op": "add_source",
                    "source": {
                        "id": "s-blue",
                        "service": "avformat-novalidate",
                        "resource": blue_text,
                        "length": 5
                    }
                },
                {
                    "op": "add_clip",
                    "track_id": "v1",
                    "clip": {
                        "id": "c-blue",
                        "source_id": "s-blue",
                        "start": 600,
                        "duration": 5,
                        "source_in": 0,
                        "speed": 1.0,
                        "effects": []
                    }
                }
            ]
        });
        assert_eq!(
            host.call("edit.apply", json!({ "transaction": tx })).unwrap()["status"],
            "committed"
        );

        // Missing output parameter is rejected as invalid params.
        assert_eq!(
            host.call("project.archive", json!({})).unwrap_err().code,
            -32602
        );
        let archive = work.join("rpc-bundle.widearchive");
        let archived = host
            .call(
                "project.archive",
                json!({ "out": archive.display().to_string() }),
            )
            .unwrap();
        assert_eq!(archived["format"], crate::archive::ARCHIVE_FORMAT);
        assert_eq!(archived["revision"], 1, "{archived}");
        assert_eq!(archived["journal_entries"], 1, "{archived}");
        assert_eq!(archived["media"], 1, "{archived}");
        assert_eq!(archived["missing_media"], json!([]), "{archived}");
        assert!(archive.is_file());

        // Delete the original media, then restore the archive as a copy.
        fs::remove_dir_all(&media_src).unwrap();
        let restored_dir = work.join("restored");
        assert_eq!(
            host.call(
                "project.restore",
                json!({ "path": archive.display().to_string() })
            )
            .unwrap_err()
            .code,
            -32602
        );
        let restored = host
            .call(
                "project.restore",
                json!({
                    "archive": archive.display().to_string(),
                    "out": restored_dir.display().to_string()
                }),
            )
            .unwrap();
        assert_eq!(restored["session"], restored_dir.display().to_string());
        assert_eq!(restored["revision"], 1, "{restored}");
        assert_eq!(restored["status"]["revision"], 1, "{restored}");
        assert_eq!(restored["status"]["journal_entries"], 1, "{restored}");
        assert_eq!(restored["media"], 1, "{restored}");
        assert!(restored_dir.join("media/blue.mp4").is_file());

        let restored_host = Host::new(&restored_dir).unwrap();
        let inspect = restored_host.call("timeline.inspect", json!({})).unwrap();
        let source = inspect["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|source| source["id"] == "s-blue")
            .expect("restored source");
        assert_eq!(source["resource"], "media/blue.mp4");
        // The restored session is independently editable.
        let post = json!({
            "label": "post restore",
            "actor": "human",
            "base_revision": 1,
            "operations": [{
                "op": "add_clip",
                "track_id": "v1",
                "clip": {
                    "id": "c-restored",
                    "source_id": "s-blue",
                    "start": 2000,
                    "duration": 5,
                    "source_in": 0,
                    "speed": 1.0,
                    "effects": []
                }
            }]
        });
        assert_eq!(
            restored_host
                .call("edit.apply", json!({ "transaction": post }))
                .unwrap()["status"],
            "committed"
        );
        assert_eq!(
            restored_host.call("session.status", json!({})).unwrap()["revision"],
            2
        );

        // Scopes: archiving needs Export, restoring needs Edit.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert_eq!(
            observer
                .call("project.archive", json!({ "out": "x.widearchive" }))
                .unwrap_err()
                .code,
            -32003
        );
        assert_eq!(
            observer
                .call(
                    "project.restore",
                    json!({ "path": "x.widearchive", "out": "x" })
                )
                .unwrap_err()
                .code,
            -32003
        );

        // AI callers may only read archives inside the session and write
        // archives/sessions inside the session directory.
        let ai_host = Host::with_caller(&dir, ai_caller()).unwrap();
        let err = ai_host
            .call(
                "project.restore",
                json!({ "path": archive.display().to_string(), "out": "restored-ai" }),
            )
            .unwrap_err();
        assert!(err.message.contains("access denied"), "{err:?}");
        let inside = dir.join("inside.widearchive");
        fs::copy(&archive, &inside).unwrap();
        let ai_restored = ai_host
            .call(
                "project.restore",
                json!({ "path": "inside.widearchive", "out": "restored-ai" }),
            )
            .unwrap();
        assert_eq!(ai_restored["status"]["revision"], 1, "{ai_restored}");
        assert!(dir.join("restored-ai").is_dir());
        let err = ai_host
            .call(
                "project.archive",
                json!({ "out": work.join("outside.widearchive").display().to_string() }),
            )
            .unwrap_err();
        assert!(err.message.contains("access denied"), "{err:?}");
        let ai_archive = ai_host
            .call("project.archive", json!({ "out": "inside-out.widearchive" }))
            .unwrap();
        // The original media was deleted above, so the AI archive still
        // succeeds and reports the missing source instead of bundling it.
        assert_eq!(ai_archive["media"], 0, "{ai_archive}");
        assert_eq!(
            ai_archive["missing_media"].as_array().unwrap().len(),
            1,
            "{ai_archive}"
        );
        assert!(ai_archive["missing_media"][0]
            .as_str()
            .unwrap()
            .ends_with("blue.mp4"));
        assert!(dir.join("inside-out.widearchive").is_file());

        let _ = fs::remove_dir_all(&work);
        let _ = fs::remove_dir_all(&dir);
    }

    // ---- Slice 8: proxies, playback preview and the render queue ----------

    fn tool_available(env_key: &str, name: &str) -> bool {
        let tool = resolve_tool(None, env_key, name, name);
        tool.components().count() == 1 || tool.exists()
    }

    fn ffmpeg_available() -> bool {
        tool_available("WIDEVIDEO_FFMPEG", "ffmpeg.exe") && tool_available("WIDEVIDEO_FFPROBE", "ffprobe.exe")
    }

    fn corpus_file(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join(name)
    }

    fn import_blue(host: &Host, dir: &Path) -> String {
        let blue = corpus_file("blue.mp4");
        let tx = json!({
            "label": "import blue",
            "actor": "human",
            "base_revision": host.call("project.inspect", json!({})).unwrap()["revision"],
            "operations": [{
                "op": "add_source",
                "source": {
                    "id": "s-blue",
                    "service": "avformat-novalidate",
                    "resource": blue.display().to_string(),
                    "length": 5,
                }
            }]
        });
        let outcome = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(outcome["status"], "committed", "{outcome}");
        let _ = dir;
        "s-blue".to_string()
    }

    #[test]
    fn proxy_rpc_builds_reuses_and_swaps_for_playback() {
        if !ffmpeg_available() {
            eprintln!("skipping proxy test: no ffmpeg/ffprobe found");
            return;
        }
        let dir = init_session("proxy");
        let owner = Host::new(&dir).unwrap();
        let source_id = import_blue(&owner, &dir);

        // Before any proxy: one candidate (blue.mp4), ready 0.
        let before = owner.call("media.proxies", json!({})).unwrap();
        assert_eq!(before["ready"], 0, "{before}");
        assert!(before["proxy_dir"].as_str().unwrap().ends_with("proxies"));
        let entry = before["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["source_id"] == source_id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(entry["candidate"], true, "{entry}");
        assert_eq!(entry["exists"], true, "{entry}");
        assert_eq!(entry["proxy_ready"], false, "{entry}");
        // The blipflash generator in the fixture is never a proxy candidate.
        let generator = before["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["source_id"] == "s2")
            .cloned()
            .unwrap();
        assert_eq!(generator["candidate"], false, "{generator}");

        // Build: 720x576 source -> 480p proxy with even width (600).
        let built = owner
            .call("media.proxy", json!({ "source_id": source_id }))
            .unwrap();
        assert_eq!(built["height"], 480, "{built}");
        assert_eq!(built["width"], 600, "{built}");
        assert_eq!(built["target_height"], 480, "{built}");
        assert_eq!(built["reused"], false);
        let proxy_path = PathBuf::from(built["proxy"].as_str().unwrap());
        assert!(proxy_path.starts_with(dir.join("proxies")));
        assert!(fs::metadata(&proxy_path).unwrap().len() > 0);

        // Second call reuses the existing file.
        let again = owner
            .call("media.proxy", json!({ "source_id": source_id }))
            .unwrap();
        assert_eq!(again["reused"], true, "{again}");
        assert_eq!(again["proxy"], built["proxy"]);

        // An explicit height is honoured (and clamped by the source height).
        let small = owner
            .call("media.proxy", json!({ "source_id": source_id, "height": 240 }))
            .unwrap();
        assert_eq!(small["height"], 240, "{small}");
        assert_eq!(small["reused"], false, "{small}");
        let tall = owner
            .call("media.proxy", json!({ "source_id": source_id, "height": 2160 }))
            .unwrap();
        assert_eq!(tall["height"], 576, "{tall}");

        let after = owner.call("media.proxies", json!({})).unwrap();
        assert_eq!(after["ready"], 1, "{after}");
        assert_eq!(after["stale"], 0, "{after}");
        assert_eq!(after["missing"], 0, "{after}");
        assert_eq!(after["proxies"].as_array().unwrap().len(), 1);
        let fresh_entry = after["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["source_id"] == source_id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(fresh_entry["proxy_fresh"], true, "{fresh_entry}");
        assert_eq!(fresh_entry["proxy_stale"], false, "{fresh_entry}");
        assert_eq!(fresh_entry["proxy_status"], "ready", "{fresh_entry}");
        assert_eq!(fresh_entry["proxy_ready"], true, "{fresh_entry}");

        // Freshness: simulate a modified original by changing the fingerprint
        // recorded in the proxy index. media.proxies reports the proxy stale
        // and a rebuild restores it (without `force`).
        let mut records = crate::proxies::load_index(&dir);
        assert_eq!(records.len(), 1);
        assert!(records[0].original_mtime_ns.is_some(), "{records:?}");
        records[0].original_bytes += 1;
        crate::proxies::save_index(&dir, &records).unwrap();
        let stale = owner.call("media.proxies", json!({})).unwrap();
        assert_eq!(stale["ready"], 0, "{stale}");
        assert_eq!(stale["stale"], 1, "{stale}");
        assert_eq!(stale["missing"], 0, "{stale}");
        let stale_entry = stale["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["source_id"] == source_id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(stale_entry["proxy_stale"], true, "{stale_entry}");
        assert_eq!(stale_entry["proxy_status"], "stale", "{stale_entry}");
        assert_eq!(stale_entry["proxy_ready"], true, "{stale_entry}");
        let refreshed = owner
            .call("media.proxy", json!({ "source_id": source_id, "height": 2160 }))
            .unwrap();
        assert_eq!(refreshed["reused"], false, "{refreshed}");
        assert_eq!(refreshed["replaced"], true, "{refreshed}");
        assert_eq!(refreshed["proxy"], tall["proxy"]);
        let fresh_again = owner.call("media.proxies", json!({})).unwrap();
        assert_eq!(fresh_again["ready"], 1, "{fresh_again}");
        assert_eq!(fresh_again["stale"], 0, "{fresh_again}");

        // The original project and working copy still reference the original
        // media: proxies never rewrite the project model.
        let working = fs::read_to_string(dir.join("working.kdenlive")).unwrap();
        assert!(working.contains("blue.mp4"), "working copy lost the original resource");
        assert!(!working.contains("proxies"), "working copy was rewritten with proxy paths");

        // Errors: unknown source, generator source.
        assert_eq!(
            owner.call("media.proxy", json!({ "source_id": "nope" })).unwrap_err().code,
            -32602
        );

        // Put the proxied source on the timeline so previews (which render
        // only the chains active in their window) actually reach it.
        let revision = owner.call("project.inspect", json!({})).unwrap()["revision"].clone();
        let placed = owner
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "place blue", "actor": "human", "base_revision": revision,
                    "operations": [{ "op": "add_clip", "track_id": "v2", "clip": {
                        "id": "c-blue", "source_id": source_id, "start": 0, "duration": 5,
                        "source_in": 0, "speed": 1.0, "effects": []
                    }}]
                }}),
            )
            .unwrap();
        assert_eq!(placed["status"], "committed", "{placed}");

        if melt_available() {
            // Stills and playback prefer the proxy-swapped project; `proxies:
            // false` opts out for both.
            let still = owner
                .call("preview.frame", json!({ "frame": 0, "out": "preview/still-proxy.png" }))
                .unwrap();
            assert_eq!(still["used_proxies"], true, "{still}");
            let still_plain = owner
                .call(
                    "preview.frame",
                    json!({ "frame": 0, "out": "preview/still-plain.png", "proxies": false }),
                )
                .unwrap();
            assert_eq!(still_plain["used_proxies"], false, "{still_plain}");
            let playback_plain = owner
                .call(
                    "preview.playback",
                    json!({ "start": 0, "frames": 1, "width": 160, "height": 90, "proxies": false }),
                )
                .unwrap();
            assert_eq!(playback_plain["used_proxies"], false, "{playback_plain}");

            // Preview playback prefers the proxy-swapped project.
            let playback = owner
                .call(
                    "preview.playback",
                    json!({ "start": 0, "frames": 3, "width": 160, "height": 90 }),
                )
                .unwrap();
            assert_eq!(playback["used_proxies"], true, "{playback}");
            assert!(playback["swapped_resources"].as_u64().unwrap() >= 1, "{playback}");
            assert_eq!(playback["frames"], 3);
            assert_eq!(playback["width"], 160);
            assert_eq!(playback["duration_ms"], 120);
            // Audio meters: the returned clip carries 24 stereo peak/RMS
            // buckets; the fixture has an audible opening, so some bucket
            // must be above the noise floor.
            let levels = &playback["audio_levels"];
            assert_eq!(levels["buckets"], 24, "{playback}");
            let peak_max = levels["peak"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|pair| pair.as_array().unwrap())
                .filter_map(Value::as_f64)
                .fold(0.0f64, f64::max);
            let rms_max = levels["rms"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|pair| pair.as_array().unwrap())
                .filter_map(Value::as_f64)
                .fold(0.0f64, f64::max);
            assert!(peak_max > 0.01 && peak_max <= 1.0, "{peak_max} {levels}");
            assert!(rms_max > 0.005 && rms_max <= peak_max, "{rms_max} {levels}");
            let clip = PathBuf::from(playback["output"].as_str().unwrap());
            assert!(clip.exists());
            assert!(fs::metadata(&clip).unwrap().len() > 0);
            let swapped = fs::read_to_string(dir.join("preview").join("playback.kdenlive")).unwrap();
            assert!(swapped.contains("proxies"), "proxy project was not swapped");
        }

        // Scopes: proxy state is observable; building proxies needs Render.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert!(observer.call("media.proxies", json!({})).is_ok());
        assert_eq!(
            observer.call("media.proxy", json!({ "source_id": source_id })).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer.call("preview.playback", json!({ "frames": 1 })).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer
                .call("media.proxy.delete", json!({ "source_id": source_id }))
                .unwrap_err()
                .code,
            -32003
        );

        // Per-source delete: removes every proxy file and index record for the
        // source (including orphans from earlier heights), nothing else.
        assert_eq!(
            owner
                .call("media.proxy.delete", json!({ "source_id": "nope" }))
                .unwrap_err()
                .code,
            -32602
        );
        let removed = owner
            .call("media.proxy.delete", json!({ "source_id": source_id }))
            .unwrap();
        assert_eq!(removed["deleted"], true, "{removed}");
        assert_eq!(removed["removed_records"], 1, "{removed}");
        assert!(
            removed["removed_files"].as_array().unwrap().len() >= 2,
            "expected the indexed 576p file and orphaned heights: {removed}"
        );
        assert!(removed["freed_bytes"].as_u64().unwrap() > 0, "{removed}");
        assert!(!proxy_path.exists(), "indexed proxy file was not removed");
        let deleted_state = owner.call("media.proxies", json!({})).unwrap();
        assert_eq!(deleted_state["ready"], 0, "{deleted_state}");
        assert_eq!(deleted_state["stale"], 0, "{deleted_state}");
        assert_eq!(deleted_state["missing"], 1, "{deleted_state}");
        assert!(deleted_state["proxies"].as_array().unwrap().is_empty());
        let deleted_entry = deleted_state["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["source_id"] == source_id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(deleted_entry["proxy"], Value::Null, "{deleted_entry}");
        assert_eq!(deleted_entry["proxy_ready"], false, "{deleted_entry}");
        assert_eq!(deleted_entry["proxy_status"], "missing", "{deleted_entry}");
        let events = owner.call("events.list", json!({})).unwrap();
        assert!(
            events.to_string().contains("media.proxy_deleted"),
            "delete was not journaled: {events}"
        );
        // Deleting again is a quiet no-op.
        let again_delete = owner
            .call("media.proxy.delete", json!({ "source_id": source_id }))
            .unwrap();
        assert_eq!(again_delete["deleted"], false, "{again_delete}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn playback_preview_without_proxies_uses_the_project_directly() {
        if !melt_available() {
            eprintln!("skipping playback preview test: no melt binary found");
            return;
        }
        let dir = init_session("playback");
        let owner = Host::new(&dir).unwrap();
        let playback = owner
            .call(
                "preview.playback",
                json!({ "start": 10, "frames": 4, "width": 160, "height": 90, "audio": false }),
            )
            .unwrap();
        assert_eq!(playback["used_proxies"], false, "{playback}");
        assert_eq!(playback["swapped_resources"], 0);
        assert_eq!(playback["start"], 10);
        assert_eq!(playback["frames"], 4);
        assert_eq!(playback["end_inclusive"], 13);
        assert_eq!(playback["audio"], false);
        assert!(playback["audio_levels"].is_null(), "{playback}");
        assert_eq!(playback["duration_ms"], 160);
        assert_eq!(playback["fps_num"], 25);
        assert_eq!(playback["fps_den"], 1);
        assert!(playback["output_bytes"].as_u64().unwrap() > 0);
        let clip = PathBuf::from(playback["output"].as_str().unwrap());
        assert!(clip.exists());

        // Validation: start beyond the end, zero frames, unknown format is not
        // relevant here; a bogus start is rejected.
        let err = owner
            .call("preview.playback", json!({ "start": 99999, "frames": 1 }))
            .unwrap_err();
        assert_eq!(err.code, -32602, "{}", err.message);
        let err = owner
            .call("preview.playback", json!({ "frames": 0 }))
            .unwrap_err();
        assert_eq!(err.code, -32602, "{}", err.message);

        let events = owner.call("events.list", json!({ "kinds": ["preview.playback"] })).unwrap();
        assert_eq!(events["events"].as_array().unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_presets_and_queue_lifecycle() {
        let dir = init_session("queue");
        let owner = Host::new(&dir).unwrap();

        let presets = owner.call("render.presets", json!({})).unwrap();
        let ids: Vec<&str> = presets["presets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"mp4_h264_master"), "{ids:?}");
        assert!(ids.contains(&"mp4_h264_high"), "{ids:?}");
        assert!(ids.contains(&"png_sequence"), "{ids:?}");

        // Enqueue with a named preset: preset values fill in unset fields.
        let first = owner
            .call(
                "render.enqueue",
                json!({ "out": "out/q.mp4", "preset_id": "mp4_h264_high", "start": 10, "frames": 2 }),
            )
            .unwrap();
        assert_eq!(first["status"], "queued", "{first}");
        let job = &first["job"];
        assert_eq!(job["id"], "job-1");
        assert_eq!(job["status"], "queued");
        assert_eq!(job["format"], "mp4");
        assert_eq!(job["preset_id"], "mp4_h264_high");
        assert_eq!(job["start"], 10);
        assert_eq!(job["frames"], 2);
        assert_eq!(job["label"], "q.mp4 (10+2)");
        assert_eq!(job["params"]["preset"], "medium");
        assert_eq!(job["params"]["crf"], 20);
        assert_eq!(job["params"]["no_audio"], false);
        assert_eq!(first["counts"]["queued"], 1);

        // Explicit fields override the preset; image sequences force no audio.
        let second = owner
            .call(
                "render.enqueue",
                json!({
                    "out": "out/seq/frame-%05d.png",
                    "format": "png_sequence",
                    "frames": 2,
                    "crf": 35,
                    "label": "PNG stills"
                }),
            )
            .unwrap();
        let job2 = &second["job"];
        assert_eq!(job2["id"], "job-2");
        assert_eq!(job2["format"], "png_sequence");
        assert_eq!(job2["label"], "PNG stills");
        assert_eq!(job2["params"]["no_audio"], true);
        assert_eq!(job2["params"]["crf"], 35);
        assert_eq!(second["counts"]["queued"], 2);

        // Unknown preset / unknown format / empty out / missing frames are rejected.
        assert_eq!(
            owner
                .call("render.enqueue", json!({ "out": "out/x.mp4", "preset_id": "nope" }))
                .unwrap_err()
                .code,
            -32602
        );
        assert_eq!(
            owner
                .call("render.enqueue", json!({ "out": "out/x.mp4", "format": "avi" }))
                .unwrap_err()
                .code,
            -32602
        );
        assert_eq!(
            owner.call("render.enqueue", json!({ "out": "" })).unwrap_err().code,
            -32602
        );

        let listed = owner.call("render.queue", json!({})).unwrap();
        assert_eq!(listed["jobs"].as_array().unwrap().len(), 2);
        assert_eq!(listed["counts"]["queued"], 2);
        assert_eq!(listed["running"], false);
        assert_eq!(
            owner.call("render.queue", json!({ "status": "cancelled" })).unwrap()["jobs"]
                .as_array()
                .unwrap()
                .len(),
            0
        );

        // Cancel the first job; it cannot be cancelled twice.
        let cancelled = owner.call("render.cancel", json!({ "id": "job-1" })).unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["job"]["status"], "cancelled");
        assert_eq!(cancelled["counts"]["cancelled"], 1);
        assert_eq!(cancelled["counts"]["queued"], 1);
        assert!(owner.call("render.cancel", json!({ "id": "job-1" })).is_err());
        assert!(owner.call("render.cancel", json!({ "id": "job-404" })).is_err());

        // `render.status` returns one job by id, or the queue summary.
        let one = owner.call("render.status", json!({ "id": "job-1" })).unwrap();
        assert_eq!(one["job"]["id"], "job-1");
        assert_eq!(one["job"]["status"], "cancelled");
        assert_eq!(one["counts"]["cancelled"], 1);
        assert_eq!(one["running"], false);
        assert!(one.get("jobs").is_none());
        let all_status = owner.call("render.status", json!({})).unwrap();
        assert_eq!(all_status["jobs"].as_array().unwrap().len(), 2);
        assert_eq!(all_status["counts"]["queued"], 1);
        assert!(owner.call("render.status", json!({ "id": "job-404" })).is_err());

        // Scopes: queue state is observable; enqueue/run/cancel need scopes.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert!(observer.call("render.presets", json!({})).is_ok());
        assert!(observer.call("render.queue", json!({})).is_ok());
        assert!(observer.call("render.status", json!({})).is_ok());
        assert!(observer
            .call("render.status", json!({ "id": "job-2" }))
            .is_ok());
        assert_eq!(
            observer.call("render.enqueue", json!({ "out": "out/z.mp4", "frames": 1 })).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer.call("render.cancel", json!({ "id": "job-2" })).unwrap_err().code,
            -32003
        );
        assert_eq!(observer.call("render.run_next", json!({})).unwrap_err().code, -32003);

        if melt_available() {
            // run_next renders job-2 (a 2-frame PNG sequence) and reports done.
            let ran = owner.call("render.run_next", json!({})).unwrap();
            assert_eq!(ran["ran"], true, "{ran}");
            let finished = &ran["job"];
            assert_eq!(finished["id"], "job-2");
            assert_eq!(finished["status"], "completed", "{ran}");
            assert_eq!(finished["result"]["format"], "png_sequence");
            assert_eq!(finished["result"]["outputs"], 2);
            let seq_dir = dir.join("out").join("seq");
            let pngs: Vec<_> = fs::read_dir(&seq_dir)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".png"))
                .collect();
            assert_eq!(pngs.len(), 2, "{pngs:?}");

            // Nothing queued any more.
            let idle = owner.call("render.run_next", json!({})).unwrap();
            assert_eq!(idle["ran"], false, "{idle}");

            // A queued MP4 job with a preset renders through the same path.
            let third = owner
                .call(
                    "render.enqueue",
                    json!({ "out": "out/third.mp4", "preset_id": "mp4_h264_draft", "frames": 2 }),
                )
                .unwrap();
            assert_eq!(third["job"]["id"], "job-3");
            let ran = owner.call("render.run_next", json!({})).unwrap();
            assert_eq!(ran["job"]["status"], "completed", "{ran}");
            assert_eq!(ran["job"]["result"]["outputs"], 1);
            assert_eq!(ran["job"]["result"]["profile_summary"]["video"]["nb_frames"], 2);
            assert!(ran["job"]["result"]["profile_summary"]["audio"].is_object());
            assert!(dir.join("out").join("third.mp4").exists());
        }

        let events = owner
            .call(
                "events.list",
                json!({ "kinds": ["render.enqueued", "render.cancelled", "render.job_started", "render.job_finished"] }),
            )
            .unwrap();
        let kinds: Vec<&str> = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["kind"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"render.enqueued"), "{kinds:?}");
        assert!(kinds.contains(&"render.cancelled"), "{kinds:?}");
        if melt_available() {
            assert!(kinds.contains(&"render.job_started"), "{kinds:?}");
            assert!(kinds.contains(&"render.job_finished"), "{kinds:?}");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_jobs_duplicate_reorder_and_update() {
        let dir = init_session("queue-edit");
        let owner = Host::new(&dir).unwrap();
        let first = owner
            .call(
                "render.enqueue",
                json!({ "out": "out/a.mp4", "preset_id": "mp4_h264_draft", "frames": 2 }),
            )
            .unwrap();
        let second = owner
            .call(
                "render.enqueue",
                json!({ "out": "out/b.mp4", "preset_id": "mp4_h264_draft", "frames": 2, "start": 2 }),
            )
            .unwrap();
        assert_eq!(first["job"]["id"], "job-1");
        assert_eq!(second["job"]["id"], "job-2");
        let first_out = first["job"]["out"].as_str().unwrap().to_string();
        let first_snapshot = first["job"]["snapshot"].as_str().unwrap().to_string();

        // Duplicate copies the snapshot and picks a fresh output path.
        let copy = owner.call("render.duplicate", json!({ "id": "job-1" })).unwrap();
        assert_eq!(copy["status"], "queued", "{copy}");
        assert_eq!(copy["job"]["id"], "job-3");
        assert_eq!(copy["counts"]["queued"], 3);
        let copy_out = copy["job"]["out"].as_str().unwrap().to_string();
        assert!(copy_out.ends_with("a-copy.mp4"), "{copy_out}");
        assert_ne!(copy_out, first_out);
        assert_eq!(copy["job"]["params"]["out"], copy_out);
        assert_eq!(copy["job"]["plan"]["out"], copy_out);
        let copy_snapshot = copy["job"]["snapshot"].as_str().unwrap().to_string();
        assert_ne!(copy_snapshot, first_snapshot);
        assert!(dir.join(&copy_snapshot).is_file());

        // Reorder the duplicate to the front and back again.
        let moved = owner.call("render.move", json!({ "id": "job-3", "to_index": 0 })).unwrap();
        assert_eq!(moved["job"]["id"], "job-3");
        let listing = owner.call("render.queue", json!({})).unwrap();
        let ids: Vec<&str> = listing["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["job-3", "job-1", "job-2"]);
        owner.call("render.move", json!({ "id": "job-3", "to_index": 2 })).unwrap();
        let listing = owner.call("render.queue", json!({})).unwrap();
        let ids: Vec<&str> = listing["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["job-1", "job-2", "job-3"]);
        assert!(owner.call("render.move", json!({ "id": "job-1", "to_index": -1 })).is_err());
        assert!(owner.call("render.move", json!({ "id": "job-404", "to_index": 0 })).is_err());

        // Update re-pins job-2 in place, keeping its id and position.
        let old_snapshot = second["job"]["snapshot"].as_str().unwrap().to_string();
        let updated = owner
            .call(
                "render.update",
                json!({
                    "id": "job-2",
                    "out": "out/c.mp4",
                    "preset_id": "mp4_h264_high",
                    "start": 0,
                    "frames": 3
                }),
            )
            .unwrap();
        assert_eq!(updated["job"]["id"], "job-2", "{updated}");
        assert_eq!(updated["job"]["label"], "c.mp4 (0+3)");
        assert_eq!(updated["job"]["frames"], 3);
        assert_eq!(updated["job"]["params"]["crf"], 20);
        let new_snapshot = updated["job"]["snapshot"].as_str().unwrap().to_string();
        assert_ne!(new_snapshot, old_snapshot);
        assert!(dir.join(&new_snapshot).is_file());
        assert!(!dir.join(&old_snapshot).exists());
        let listing = owner.call("render.queue", json!({})).unwrap();
        let ids: Vec<&str> = listing["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["job-1", "job-2", "job-3"]);

        // Observers cannot duplicate, reorder or edit the queue.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert_eq!(
            observer.call("render.duplicate", json!({ "id": "job-1" })).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer.call("render.move", json!({ "id": "job-1", "to_index": 0 })).unwrap_err().code,
            -32003
        );
        assert_eq!(
            observer
                .call("render.update", json!({ "id": "job-1", "out": "out/x.mp4", "frames": 1 }))
                .unwrap_err()
                .code,
            -32003
        );

        let events = owner
            .call(
                "events.list",
                json!({ "kinds": ["render.duplicated", "render.reordered", "render.updated"] }),
            )
            .unwrap();
        let kinds: Vec<&str> = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["kind"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"render.duplicated"), "{kinds:?}");
        assert!(kinds.contains(&"render.reordered"), "{kinds:?}");
        assert!(kinds.contains(&"render.updated"), "{kinds:?}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn running_job_cancel_request_and_status() {
        let dir = init_session("queue-cancel-running");
        let owner = Host::new(&dir).unwrap();
        let enqueued = owner
            .call(
                "render.enqueue",
                json!({ "out": "out/running.mp4", "preset_id": "mp4_h264_draft", "frames": 2 }),
            )
            .unwrap();
        let id = enqueued["job"]["id"].as_str().unwrap().to_string();
        // Simulate the worker having claimed the job (melt would be encoding):
        // hold the worker lock for the duration so the job is not mistaken for
        // one abandoned by a dead worker.
        let worker = jobs::try_acquire_worker(&dir)
            .unwrap()
            .expect("worker slot should be free");
        let claimed = jobs::claim_next(&dir).unwrap().unwrap();
        assert_eq!(claimed.id, id);
        jobs::update_progress(
            &dir,
            &id,
            jobs::JobProgress {
                frames_done: 1,
                frames_total: 2,
                percent: 50,
                updated_at: 1,
            },
        )
        .unwrap();

        let status = owner.call("render.status", json!({ "id": id })).unwrap();
        assert_eq!(status["job"]["status"], "running");
        assert_eq!(status["job"]["progress"]["percent"], 50);
        assert_eq!(status["running"], true);

        // Cancelling a running job only writes a marker and reports cancelling.
        let cancel = owner.call("render.cancel", json!({ "id": id })).unwrap();
        assert_eq!(cancel["status"], "cancelling", "{cancel}");
        assert_eq!(cancel["job"]["status"], "running");
        assert_eq!(cancel["job"]["cancel_requested"], true);
        assert!(jobs::cancel_requested(&dir, &id));
        assert!(dir.join(format!("render-cancel-{id}.flag")).is_file());
        let status = owner.call("render.status", json!({ "id": id })).unwrap();
        assert_eq!(status["job"]["cancel_requested"], true);
        let queue = owner.call("render.queue", json!({})).unwrap();
        assert_eq!(queue["running"], true);
        assert_eq!(queue["jobs"][0]["cancel_requested"], true);

        // Scope: observing render.status needs only Observe, cancelling needs Render.
        let mut observe_only = ai_caller();
        observe_only.scopes = vec![Scope::Observe];
        let observer = Host::with_caller(&dir, observe_only).unwrap();
        assert_eq!(
            observer.call("render.status", json!({ "id": id })).unwrap()["job"]["status"],
            "running"
        );
        assert_eq!(
            observer.call("render.cancel", json!({ "id": id })).unwrap_err().code,
            -32003
        );

        // The worker acknowledges the marker by marking the job cancelled.
        assert!(jobs::cancel_requested(&dir, &id));
        let cancelled = jobs::mark_cancelled(&dir, &id).unwrap().unwrap();
        assert_eq!(cancelled.status, "cancelled");
        let status = owner.call("render.status", json!({ "id": id })).unwrap();
        assert_eq!(status["job"]["status"], "cancelled");
        assert_eq!(status["running"], false);
        drop(worker);

        let events = owner
            .call("events.list", json!({ "kinds": ["render.cancel_requested"] }))
            .unwrap();
        assert_eq!(events["events"].as_array().unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_running_job_is_failed_and_its_snapshot_removed() {
        let dir = init_session("queue-stale-worker");
        let owner = Host::new(&dir).unwrap();
        let enqueued = owner
            .call(
                "render.enqueue",
                json!({ "out": "out/stale.mp4", "preset_id": "mp4_h264_draft", "frames": 2 }),
            )
            .unwrap();
        let id = enqueued["job"]["id"].as_str().unwrap().to_string();
        let snapshot = enqueued["job"]["snapshot"].as_str().unwrap().to_string();
        let snapshot_path = dir.join(&snapshot);
        assert!(snapshot_path.is_file(), "missing {}", snapshot_path.display());

        // Claim the job outside any live worker guard: this is exactly what a
        // worker that died mid-encode leaves behind on disk.
        let claimed = jobs::claim_next(&dir).unwrap().unwrap();
        assert_eq!(claimed.id, id);
        jobs::update_progress(
            &dir,
            &id,
            jobs::JobProgress {
                frames_done: 1,
                frames_total: 2,
                percent: 50,
                updated_at: 1,
            },
        )
        .unwrap();
        assert!(!jobs::worker_active(&dir));

        // Any queue observation fails the phantom running job once.
        let queue = owner.call("render.queue", json!({})).unwrap();
        assert_eq!(queue["running"], false, "{queue}");
        assert_eq!(queue["counts"]["failed"], 1, "{queue}");
        let job = &queue["jobs"][0];
        assert_eq!(job["status"], "failed", "{queue}");
        assert_eq!(job["progress"], Value::Null, "{queue}");
        assert_eq!(job["cancel_requested"], false, "{queue}");
        assert!(
            job["error"]
                .as_str()
                .unwrap_or("")
                .contains("render worker stopped before the job finished"),
            "{queue}"
        );
        assert_eq!(job["snapshot"], snapshot.as_str(), "{queue}");
        assert!(
            !snapshot_path.exists(),
            "stale job left its snapshot behind: {}",
            snapshot_path.display()
        );

        let status = owner.call("render.status", json!({ "id": id })).unwrap();
        assert_eq!(status["job"]["status"], "failed", "{status}");
        assert_eq!(status["running"], false, "{status}");

        let events = owner
            .call("events.list", json!({ "kinds": ["render.job_failed"] }))
            .unwrap();
        let failed_events = events["events"].as_array().unwrap();
        assert_eq!(failed_events.len(), 1, "{events}");
        assert_eq!(failed_events[0]["data"]["job"], id.as_str(), "{events}");
        assert_eq!(
            failed_events[0]["data"]["revision"],
            enqueued["job"]["revision"],
            "{events}"
        );

        // A second observation does not emit another failure event.
        let again = owner.call("render.status", json!({ "id": id })).unwrap();
        assert_eq!(again["job"]["status"], "failed", "{again}");
        let events = owner
            .call("events.list", json!({ "kinds": ["render.job_failed"] }))
            .unwrap();
        assert_eq!(events["events"].as_array().unwrap().len(), 1, "{events}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_frame_validates_frame_width_height_and_proxy_params() {
        let dir = init_session("preview-params");
        let owner = Host::new(&dir).unwrap();
        let invalid = |params: Value| {
            let err = owner.call("preview.frame", params).unwrap_err();
            assert_eq!(err.code, -32602, "{}", err.message);
        };
        invalid(json!({}));
        invalid(json!({ "frame": -1 }));
        invalid(json!({ "frame": 0, "width": 8 }));
        invalid(json!({ "frame": 0, "width": 4000 }));
        invalid(json!({ "frame": 0, "height": 8 }));
        invalid(json!({ "frame": 0, "height": 4000 }));
        invalid(json!({ "frame": 0, "width": "wide" }));
        invalid(json!({ "frame": 0, "proxies": "yes" }));

        // Parameter validation (including the AI write containment for `out`)
        // happens before any render, so these hold without melt installed.
        let mut ai = ai_caller();
        ai.scopes = vec![Scope::Render];
        let ai_host = Host::with_caller(&dir, ai).unwrap();
        let err = ai_host
            .call(
                "preview.frame",
                json!({ "frame": 0, "out": "../outside.png" }),
            )
            .unwrap_err();
        assert_eq!(err.code, -32003, "{}", err.message);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_lock_blocks_a_second_worker_until_released() {
        let dir = init_session("queue-worker-lock");
        let guard = jobs::try_acquire_worker(&dir).unwrap().expect("first worker");
        assert!(jobs::worker_active(&dir));
        assert!(dir.join(jobs::WORKER_PID_FILE).is_file());
        assert!(
            jobs::try_acquire_worker(&dir).unwrap().is_none(),
            "second worker acquired the same session"
        );
        let host = Host::new(&dir).unwrap();
        let err = host.call("render.run_next", json!({})).unwrap_err();
        assert!(
            err.message.contains("another render worker"),
            "{}",
            err.message
        );
        drop(guard);
        assert!(!jobs::worker_active(&dir));
        assert!(!dir.join(jobs::WORKER_PID_FILE).exists());
        // With the slot free, run_next reports an empty queue.
        let ran = host.call("render.run_next", json!({})).unwrap();
        assert_eq!(ran["ran"], false, "{ran}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_job_renders_the_revision_it_was_enqueued_at() {
        if !melt_available() {
            eprintln!("skipping queue revision test: no melt binary found");
            return;
        }
        let dir = init_session("queue-rev");
        let owner = Host::new(&dir).unwrap();
        let before = owner.call("project.inspect", json!({})).unwrap();
        let base_revision = before["revision"].as_u64().unwrap();
        let base_width = before["profile"]["width"].as_u64().unwrap() as u32;
        let base_height = before["profile"]["height"].as_u64().unwrap() as u32;
        assert_eq!((base_width, base_height), (1920, 1080), "{before}");

        // Enqueue a one-frame PNG at revision 0: the job records the revision
        // and writes an immutable snapshot next to working.kdenlive.
        let enqueued = owner
            .call(
                "render.enqueue",
                json!({
                    "out": "out/at-enqueue/frame-%05d.png",
                    "format": "png_sequence",
                    "start": 0,
                    "frames": 1,
                    "label": "at enqueue"
                }),
            )
            .unwrap();
        let job = &enqueued["job"];
        assert_eq!(job["status"], "queued", "{enqueued}");
        assert_eq!(job["revision"], base_revision, "{enqueued}");
        let snapshot_name = job["snapshot"].as_str().expect("snapshot recorded").to_string();
        assert!(snapshot_name.starts_with("render-snapshot-r"), "{snapshot_name}");
        let snapshot_path = dir.join(&snapshot_name);
        assert!(snapshot_path.is_file(), "missing {}", snapshot_path.display());
        let snapshot_before = fs::read(&snapshot_path).unwrap();
        let snapshot_text = String::from_utf8(snapshot_before.clone()).unwrap();
        assert!(snapshot_text.contains("width=\"1920\""), "snapshot lost enqueue-time profile");
        // The event log names the revision and snapshot too.
        let events = owner
            .call("events.list", json!({ "kinds": ["render.enqueued"] }))
            .unwrap();
        let enqueued_event = &events["events"][0]["data"];
        assert_eq!(enqueued_event["revision"], base_revision, "{events}");
        assert_eq!(enqueued_event["snapshot"], snapshot_name.as_str(), "{events}");

        // Edit after enqueue: change the project resolution and add a second
        // revision so the current project is no longer revision 0.
        let edited_revision = apply_profile_edit(&owner, 640, 360);
        assert_eq!(edited_revision, base_revision + 1);
        let current = owner.call("project.inspect", json!({})).unwrap();
        assert_eq!(current["profile"]["width"], 640, "{current}");
        // The snapshot is untouched by later edits.
        assert_eq!(fs::read(&snapshot_path).unwrap(), snapshot_before);

        // Run the job: it must render the enqueue-time profile (1920x1080),
        // not the edited one (640x360).
        let ran = owner.call("render.run_next", json!({})).unwrap();
        assert_eq!(ran["ran"], true, "{ran}");
        let finished = &ran["job"];
        assert_eq!(finished["status"], "completed", "{ran}");
        assert_eq!(finished["revision"], base_revision, "{ran}");
        assert_eq!(finished["snapshot"], snapshot_name.as_str(), "{ran}");
        assert_eq!(finished["result"]["revision"], base_revision, "{ran}");
        assert_eq!(finished["result"]["outputs"], 1, "{ran}");
        let queued_png = dir.join("out").join("at-enqueue").join("frame-00001.png");
        assert_eq!(png_dimensions(&queued_png), (1920, 1080));
        // Reaching a terminal state releases the job's snapshot file; the job
        // record keeps the snapshot name for audit.
        assert!(
            !snapshot_path.exists(),
            "completed job left its snapshot behind: {}",
            snapshot_path.display()
        );

        // An immediate render of the current project really does use the
        // edited profile, so the difference above is the snapshot at work.
        let immediate = owner
            .call(
                "render.start",
                json!({
                    "out": "out/current/frame-%05d.png",
                    "format": "png_sequence",
                    "start": 0,
                    "frames": 1
                }),
            )
            .unwrap();
        assert_eq!(immediate["status"], "completed", "{immediate}");
        assert_eq!(immediate["revision"], edited_revision, "{immediate}");
        let current_png = dir.join("out").join("current").join("frame-00001.png");
        assert_eq!(png_dimensions(&current_png), (640, 360));

        // Rendering the queue did not move the project revision or undo/redo.
        let after = owner.call("project.inspect", json!({})).unwrap();
        assert_eq!(after["revision"], edited_revision);
        assert_eq!(after["profile"]["width"], 640);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_snapshot_survives_a_restart_and_ignores_later_edits() {
        if !melt_available() {
            eprintln!("skipping queue restart test: no melt binary found");
            return;
        }
        let dir = init_session("queue-restart");
        {
            let host = Host::new(&dir).unwrap();
            let enqueued = host
                .call(
                    "render.enqueue",
                    json!({
                        "out": "out/restart/frame-%05d.png",
                        "format": "png_sequence",
                        "start": 0,
                        "frames": 1
                    }),
                )
                .unwrap();
            assert_eq!(enqueued["job"]["revision"], 0, "{enqueued}");
            // Edit after enqueue, then drop the host (process restart stand-in).
            assert_eq!(apply_profile_edit(&host, 320, 180), 1);
        }

        // A fresh host reopens the session from disk: the queue record, its
        // revision and the snapshot file are all still there.
        let reopened = Host::new(&dir).unwrap();
        let listed = reopened.call("render.queue", json!({})).unwrap();
        let job = &listed["jobs"][0];
        assert_eq!(job["id"], "job-1", "{listed}");
        assert_eq!(job["revision"], 0, "{listed}");
        let snapshot = job["snapshot"].as_str().expect("snapshot persisted").to_string();
        assert!(dir.join(&snapshot).is_file(), "snapshot lost across restart");
        assert_eq!(reopened.call("project.inspect", json!({})).unwrap()["profile"]["width"], 320);

        let ran = reopened.call("render.run_next", json!({})).unwrap();
        assert_eq!(ran["job"]["status"], "completed", "{ran}");
        assert_eq!(ran["job"]["result"]["revision"], 0, "{ran}");
        let png = dir.join("out").join("restart").join("frame-00001.png");
        assert_eq!(png_dimensions(&png), (1920, 1080));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_job_replays_enqueue_time_plan_and_profile_after_live_changes() {
        let dir = init_session("queue-pinned-plan");
        let owner = Host::new(&dir).unwrap();

        // Put a distinctive yellow title on V2 at frame 0 (revision 1).
        let tx = json!({
            "label": "add queued title",
            "actor": "human",
            "base_revision": 0,
            "operations": [
                {
                    "op": "add_source",
                    "source": {
                        "id": "title-1",
                        "service": "kdenlivetitle",
                        "resource": "",
                        "length": 50,
                        "caption": "QUEUED",
                        "hash": null,
                        "extra": {},
                        "title": { "text": "QUEUED", "font_size": 160, "color": "#ffdc28" }
                    }
                },
                {
                    "op": "add_clip",
                    "track_id": "v2",
                    "clip": {
                        "id": "title-clip-1",
                        "source_id": "title-1",
                        "resource": null,
                        "start": 0,
                        "duration": 50,
                        "source_in": 0,
                        "speed": 1.0,
                        "effects": [],
                        "label": null,
                        "color": null
                    }
                }
            ]
        });
        let applied = owner.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        let enqueue_rev = applied["entry"]["applied_revision"].as_u64().unwrap();

        // Enqueue a 2-frame PNG at the default 1920x1080 profile. The job
        // records the planned request and project profile with the snapshot.
        let enqueued = owner
            .call(
                "render.enqueue",
                json!({
                    "out": "out/pinned/frame-%05d.png",
                    "format": "png_sequence",
                    "start": 0,
                    "frames": 2,
                    "no_audio": true,
                    "preset": "ultrafast",
                    "crf": 18,
                    "faststart": false,
                    "label": "pinned plan"
                }),
            )
            .unwrap();
        let job = &enqueued["job"];
        assert_eq!(job["status"], "queued", "{enqueued}");
        assert_eq!(job["revision"], enqueue_rev, "{enqueued}");
        let plan_out = PathBuf::from(job["plan"]["out"].as_str().unwrap());
        assert!(plan_out.is_absolute(), "{enqueued}");
        assert_eq!(
            plan_out.file_name().and_then(|name| name.to_str()),
            Some("frame-%05d.png"),
            "{enqueued}"
        );
        assert_eq!(job["plan"]["format"], "png_sequence", "{enqueued}");
        assert_eq!(job["plan"]["start"], 0, "{enqueued}");
        assert_eq!(job["plan"]["frames"], 2, "{enqueued}");
        assert_eq!(job["plan"]["preset"], "ultrafast", "{enqueued}");
        assert_eq!(job["plan"]["crf"], 18, "{enqueued}");
        assert_eq!(job["plan"]["no_audio"], true, "{enqueued}");
        assert_eq!(job["plan"]["faststart"], false, "{enqueued}");
        assert_eq!(job["profile"]["width"], 1920, "{enqueued}");
        assert_eq!(job["profile"]["height"], 1080, "{enqueued}");
        let snapshot_name = job["snapshot"].as_str().expect("snapshot recorded").to_string();
        let snapshot_path = dir.join(&snapshot_name);
        let snapshot_before = fs::read(&snapshot_path).unwrap();
        let snapshot_text = String::from_utf8(snapshot_before.clone()).unwrap();
        assert!(
            snapshot_text.contains("width=\"1920\""),
            "snapshot lost enqueue-time profile"
        );
        assert!(
            snapshot_text.contains("kdenlivetitle") && snapshot_text.contains("QUEUED"),
            "snapshot lost the enqueue-time title"
        );

        // Live changes after enqueue: recolour the title green and change the
        // project profile to 640x360.
        let status = owner.call("timeline.inspect", json!({})).unwrap();
        let tx = json!({
            "label": "recolour title after enqueue",
            "actor": "human",
            "base_revision": status["revision"],
            "operations": [{
                "op": "update_title",
                "source_id": "title-1",
                "title": { "text": "LATER", "font_size": 160, "color": "#00ff88" }
            }]
        });
        let applied = owner.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        assert_eq!(apply_profile_edit(&owner, 640, 360), enqueue_rev + 2);
        assert_eq!(fs::read(&snapshot_path).unwrap(), snapshot_before);

        if !(melt_available() && ffmpeg_available()) {
            eprintln!("skipping queue plan render assertions: melt/ffmpeg not found");
            let _ = fs::remove_dir_all(&dir);
            return;
        }

        // Run the queued job: the pinned plan, profile and snapshot win over
        // the later live profile/timeline changes.
        let ran = owner.call("render.run_next", json!({})).unwrap();
        assert_eq!(ran["ran"], true, "{ran}");
        let finished = &ran["job"];
        assert_eq!(finished["status"], "completed", "{ran}");
        assert_eq!(finished["revision"], enqueue_rev, "{ran}");
        assert_eq!(finished["result"]["revision"], enqueue_rev, "{ran}");
        assert_eq!(finished["result"]["format"], "png_sequence", "{ran}");
        assert_eq!(finished["result"]["start"], 0, "{ran}");
        assert_eq!(finished["result"]["frames"], 2, "{ran}");
        assert_eq!(finished["result"]["outputs"], 2, "{ran}");
        let out_dir = dir.join("out").join("pinned");
        let first = out_dir.join("frame-00001.png");
        let second = out_dir.join("frame-00002.png");
        assert!(
            first.is_file() && second.is_file(),
            "missing queued frames in {}",
            out_dir.display()
        );
        assert_eq!(png_dimensions(&first), (1920, 1080));
        assert_eq!(png_dimensions(&second), (1920, 1080));
        assert!(
            png_has_color(&first, |r, g, b| r > 200 && g > 170 && b < 110),
            "queued frame lost the enqueue-time yellow title"
        );
        assert!(
            !snapshot_path.exists(),
            "completed job left its snapshot behind: {}",
            snapshot_path.display()
        );

        // The live project really did change: an immediate render uses the
        // edited 640x360 profile and the green replacement title.
        let immediate = owner
            .call(
                "render.start",
                json!({
                    "out": "out/live/frame-%05d.png",
                    "format": "png_sequence",
                    "start": 0,
                    "frames": 1
                }),
            )
            .unwrap();
        assert_eq!(immediate["status"], "completed", "{immediate}");
        let live_png = dir.join("out").join("live").join("frame-00001.png");
        assert_eq!(png_dimensions(&live_png), (640, 360));
        assert!(
            png_has_color(&live_png, |r, g, b| r < 90 && g > 180 && b > 80 && b < 210),
            "live frame lost the post-enqueue green title"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_job_without_pinned_plan_is_refused_even_with_a_snapshot() {
        let dir = init_session("queue-no-plan");
        let owner = Host::new(&dir).unwrap();
        // A real snapshot file exists, so only the missing pinned plan/profile
        // can be the refusal reason.
        let snapshot_name = "render-snapshot-r000000-test.kdenlive";
        fs::write(dir.join(snapshot_name), b"<mlt/>").unwrap();
        let queue = json!({
            "version": 2,
            "next_id": 2,
            "jobs": [{
                "id": "job-1",
                "status": "queued",
                "method": "render.start",
                "label": "old queued job",
                "params": {
                    "out": "out/old.mp4",
                    "format": "mp4",
                    "start": 0,
                    "frames": 1,
                    "preset": "ultrafast",
                    "crf": 28,
                    "no_audio": true,
                    "faststart": true
                },
                "out": "out/old.mp4",
                "format": "mp4",
                "preset_id": null,
                "start": 0,
                "frames": 1,
                "revision": 0,
                "snapshot": snapshot_name,
                "created_at": 1700000000,
                "started_at": null,
                "finished_at": null,
                "error": null,
                "result": null
            }]
        });
        fs::write(
            dir.join(jobs::QUEUE_FILE),
            serde_json::to_string_pretty(&queue).unwrap(),
        )
        .unwrap();

        let ran = owner.call("render.run_next", json!({})).unwrap();
        assert_eq!(ran["ran"], true, "{ran}");
        assert_eq!(ran["job"]["id"], "job-1", "{ran}");
        assert_eq!(ran["job"]["status"], "failed", "{ran}");
        let error = ran["job"]["error"].as_str().unwrap();
        assert!(
            error.contains("no pinned render plan/profile") && error.contains("refusing"),
            "{error}"
        );
        assert!(!dir.join("out").join("old.mp4").exists());
        let after = owner.call("render.queue", json!({})).unwrap();
        assert_eq!(after["counts"]["queued"], 0, "{after}");
        assert_eq!(after["counts"]["failed"], 1, "{after}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn approval_gated_enqueue_pins_plan_profile_and_snapshot_at_approval_time() {
        let dir = init_session("queue-approval-pin");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();
        // An existing export target puts an AI enqueue behind approval.
        fs::create_dir_all(dir.join("out")).unwrap();
        fs::write(dir.join("out").join("existing.png"), b"already here").unwrap();
        let pending = agent
            .call(
                "render.enqueue",
                json!({
                    "out": "out/existing.png",
                    "format": "png_sequence",
                    "start": 0,
                    "frames": 2,
                    "label": "needs approval"
                }),
            )
            .unwrap();
        assert_eq!(pending["status"], "pending_approval", "{pending}");
        let approval_id = pending["approval"]["id"].as_str().unwrap().to_string();
        // Nothing is queued or pinned until the human approves.
        let listed = owner.call("render.queue", json!({})).unwrap();
        assert_eq!(listed["jobs"].as_array().unwrap().len(), 0, "{listed}");

        // Edit the profile after the request but before approval: approval-time
        // pinning captures the project as it is when approved.
        let approval_rev = apply_profile_edit(&owner, 640, 360);
        let approved = owner
            .call("approval.approve", json!({ "id": approval_id }))
            .unwrap();
        assert_eq!(approved["approval"]["status"], "committed", "{approved}");
        assert_eq!(approved["render"]["status"], "queued", "{approved}");
        let job = &approved["render"]["job"];
        assert_eq!(job["revision"], approval_rev, "{approved}");
        assert_eq!(job["plan"]["format"], "png_sequence", "{approved}");
        assert_eq!(job["plan"]["start"], 0, "{approved}");
        assert_eq!(job["plan"]["frames"], 2, "{approved}");
        assert_eq!(job["plan"]["no_audio"], true, "{approved}");
        assert_eq!(job["profile"]["width"], 640, "{approved}");
        assert_eq!(job["profile"]["height"], 360, "{approved}");
        let snapshot_text = fs::read_to_string(dir.join(job["snapshot"].as_str().unwrap())).unwrap();
        assert!(
            snapshot_text.contains("width=\"640\""),
            "approval-time snapshot should carry the profile at approval, not request time"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_and_snapshotless_queue_jobs_are_refused_explicitly() {
        let dir = init_session("queue-legacy");
        let owner = Host::new(&dir).unwrap();
        // Hand-written queue file: one legacy queued job (version 1, no
        // revision/snapshot), one job whose snapshot file no longer exists,
        // one job with a path-escaping snapshot reference, and one legacy
        // completed record that must stay untouched.
        let queue = json!({
            "version": 1,
            "next_id": 5,
            "jobs": [
                {
                    "id": "job-1",
                    "status": "queued",
                    "method": "render.start",
                    "label": "legacy (0+1)",
                    "params": { "out": "out/legacy.mp4", "format": "mp4", "start": 0, "frames": 1 },
                    "out": "out/legacy.mp4",
                    "format": "mp4",
                    "preset_id": null,
                    "start": 0,
                    "frames": 1,
                    "created_at": 1700000000,
                    "started_at": null,
                    "finished_at": null,
                    "error": null,
                    "result": null
                },
                {
                    "id": "job-2",
                    "status": "queued",
                    "method": "render.start",
                    "label": "missing snapshot",
                    "params": { "out": "out/missing.mp4", "format": "mp4", "start": 0, "frames": 1 },
                    "out": "out/missing.mp4",
                    "format": "mp4",
                    "preset_id": null,
                    "start": 0,
                    "frames": 1,
                    "revision": 3,
                    "snapshot": "render-snapshot-r000003-gone.kdenlive",
                    "created_at": 1700000001,
                    "started_at": null,
                    "finished_at": null,
                    "error": null,
                    "result": null
                },
                {
                    "id": "job-3",
                    "status": "completed",
                    "method": "render.start",
                    "label": "old done",
                    "params": { "out": "out/done.mp4", "format": "mp4", "start": 0, "frames": 1 },
                    "out": "out/done.mp4",
                    "format": "mp4",
                    "preset_id": null,
                    "start": 0,
                    "frames": 1,
                    "created_at": 1700000002,
                    "started_at": 1700000003,
                    "finished_at": 1700000004,
                    "error": null,
                    "result": { "status": "completed" }
                },
                {
                    "id": "job-4",
                    "status": "queued",
                    "method": "render.start",
                    "label": "escaping snapshot",
                    "params": { "out": "out/escape.mp4", "format": "mp4", "start": 0, "frames": 1 },
                    "out": "out/escape.mp4",
                    "format": "mp4",
                    "preset_id": null,
                    "start": 0,
                    "frames": 1,
                    "revision": 4,
                    "snapshot": "../escape.kdenlive",
                    "created_at": 1700000005,
                    "started_at": null,
                    "finished_at": null,
                    "error": null,
                    "result": null
                }
            ]
        });
        fs::write(
            dir.join(jobs::QUEUE_FILE),
            serde_json::to_string_pretty(&queue).unwrap(),
        )
        .unwrap();

        // Existing records load and are listed with an explicit null revision.
        let listed = owner.call("render.queue", json!({})).unwrap();
        let listed_jobs = listed["jobs"].as_array().unwrap();
        assert_eq!(listed_jobs.len(), 4, "{listed}");
        assert!(listed_jobs[0]["revision"].is_null(), "{listed}");
        assert!(listed_jobs[0]["snapshot"].is_null(), "{listed}");
        assert_eq!(listed_jobs[2]["status"], "completed", "{listed}");
        assert_eq!(listed["counts"]["completed"], 1, "{listed}");

        // Legacy job: refused and failed, nothing rendered, no fallback to the
        // current project revision.
        let legacy = owner.call("render.run_next", json!({})).unwrap();
        assert_eq!(legacy["ran"], true, "{legacy}");
        assert_eq!(legacy["job"]["id"], "job-1", "{legacy}");
        assert_eq!(legacy["job"]["status"], "failed", "{legacy}");
        let legacy_error = legacy["job"]["error"].as_str().unwrap();
        assert!(
            legacy_error.contains("before project revision snapshots") && legacy_error.contains("refusing"),
            "{legacy_error}"
        );
        assert!(!dir.join("out").join("legacy.mp4").exists());

        // Missing snapshot: refused with the revision name, nothing rendered.
        let missing = owner.call("render.run_next", json!({})).unwrap();
        assert_eq!(missing["job"]["id"], "job-2", "{missing}");
        assert_eq!(missing["job"]["status"], "failed", "{missing}");
        let missing_error = missing["job"]["error"].as_str().unwrap();
        assert!(
            missing_error.contains("revision 3") && missing_error.contains("missing") && missing_error.contains("refusing"),
            "{missing_error}"
        );
        assert_eq!(missing["job"]["revision"], 3, "{missing}");
        assert!(!dir.join("out").join("missing.mp4").exists());

        // Snapshot references must stay plain file names inside the session.
        let escaping = owner.call("render.run_next", json!({})).unwrap();
        assert_eq!(escaping["job"]["id"], "job-4", "{escaping}");
        assert_eq!(escaping["job"]["status"], "failed", "{escaping}");
        let escaping_error = escaping["job"]["error"].as_str().unwrap();
        assert!(escaping_error.contains("not a plain file name"), "{escaping_error}");
        assert!(!dir.join("out").join("escape.mp4").exists());

        // The completed legacy record is untouched and nothing is left queued.
        let after = owner.call("render.queue", json!({})).unwrap();
        let jobs_after = after["jobs"].as_array().unwrap();
        assert_eq!(jobs_after[2]["id"], "job-3", "{after}");
        assert_eq!(jobs_after[2]["status"], "completed", "{after}");
        assert_eq!(jobs_after[2]["result"]["status"], "completed", "{after}");
        assert_eq!(after["counts"]["completed"], 1, "{after}");
        assert_eq!(after["counts"]["failed"], 3, "{after}");
        assert_eq!(after["counts"]["queued"], 0, "{after}");
        let idle = owner.call("render.run_next", json!({})).unwrap();
        assert_eq!(idle["ran"], false, "{idle}");

        // Failed refusals are visible in the event log with the job id and
        // revision, so the UI/history can explain what happened.
        let events = owner
            .call(
                "events.list",
                json!({ "kinds": ["render.job_failed"] }),
            )
            .unwrap();
        let failures = events["events"].as_array().unwrap();
        assert_eq!(failures.len(), 3, "{events}");
        assert!(failures.iter().any(|e| e["data"]["job"] == "job-2" && e["data"]["revision"] == 3));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_presets_and_png_sequence_work_on_immediate_renders() {
        if !melt_available() {
            eprintln!("skipping preset render test: no melt binary found");
            return;
        }
        let dir = init_session("presets");
        let owner = Host::new(&dir).unwrap();

        // Named preset, no explicit crf/preset: values come from the preset.
        let rendered = owner
            .call(
                "render.start",
                json!({ "out": "out/high.mp4", "preset_id": "mp4_h264_high", "frames": 2 }),
            )
            .unwrap();
        assert_eq!(rendered["status"], "completed", "{rendered}");
        assert_eq!(rendered["preset_id"], "mp4_h264_high");
        assert_eq!(rendered["format"], "mp4");
        assert_eq!(rendered["outputs"], 1);
        assert_eq!(rendered["profile_summary"]["video"]["nb_frames"], 2);
        assert!(rendered["profile_summary"]["audio"].is_object());

        // PNG image sequence: numbered files, no audio stream, count returned.
        let seq = owner
            .call(
                "render.start",
                json!({ "out": "out/frames/frame-%04d.png", "format": "png_sequence", "frames": 3 }),
            )
            .unwrap();
        assert_eq!(seq["format"], "png_sequence", "{seq}");
        assert_eq!(seq["outputs"], 3, "{seq}");
        assert_eq!(seq["frames"], 3);
        assert!(seq["profile_summary"].is_null());
        // MLT's image2 consumer numbers output frames from 1.
        for n in 1..=3 {
            let file = dir.join("out").join("frames").join(format!("frame-{n:04}.png"));
            assert!(file.exists(), "missing {}", file.display());
            assert!(fs::metadata(&file).unwrap().len() > 0);
        }

        // A sequence pattern without a %0Nd placeholder is rejected clearly.
        let bad = owner
            .call(
                "render.start",
                json!({ "out": "out/frames/plain.png", "format": "png_sequence", "frames": 1 }),
            )
            .unwrap_err();
        assert!(bad.message.contains("frame-%05d.png"), "{}", bad.message);

        // Event log records the format on finished renders.
        let events = owner
            .call("events.list", json!({ "kinds": ["render.finished"] }))
            .unwrap();
        let finished = events["events"].as_array().unwrap();
        assert_eq!(finished.len(), 2);
        assert!(finished.iter().any(|e| e["data"]["format"] == "png_sequence"));

        let _ = fs::remove_dir_all(&dir);
    }

    /// Decode a PNG with ffmpeg to raw RGB and test whether any pixel matches
    /// the predicate. Used to prove that title text really reaches the frame.
    fn png_has_color(path: &Path, predicate: impl Fn(u8, u8, u8) -> bool) -> bool {
        let ffmpeg = resolve_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
        let output = std::process::Command::new(&ffmpeg)
            .arg("-v")
            .arg("error")
            .arg("-i")
            .arg(path)
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap_or_else(|err| panic!("run {}: {err}", ffmpeg.display()));
        assert!(
            output.status.success(),
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout.chunks_exact(3).any(|px| predicate(px[0], px[1], px[2]))
    }

    #[test]
    fn media_scopes_measure_a_rendered_title_frame() {
        let dir = init_session("scopes");
        let host = Host::new(&dir).unwrap();
        let before = host.call("project.inspect", Value::Null).unwrap();
        let base_revision = before["revision"].as_u64().unwrap();
        let tx = json!({
            "label": "red title for scopes",
            "actor": "human",
            "base_revision": base_revision,
            "operations": [
                {
                    "op": "add_source",
                    "source": {
                        "id": "scope-title",
                        "service": "kdenlivetitle",
                        "resource": "",
                        "length": 50,
                        "caption": "SCOPES",
                        "hash": null,
                        "extra": {},
                        "title": { "text": "SCOPES", "font_size": 200, "color": "#ff0000" }
                    }
                },
                {
                    "op": "add_clip",
                    "track_id": "v2",
                    "clip": {
                        "id": "scope-title-clip",
                        "source_id": "scope-title",
                        "resource": null,
                        "start": 0,
                        "duration": 50,
                        "source_in": 0,
                        "speed": 1.0,
                        "effects": [],
                        "label": null,
                        "color": null
                    }
                }
            ]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");

        // Parameter validation happens before any render.
        let err = host
            .call("media.scopes", json!({ "frame": 99999 }))
            .unwrap_err();
        assert!(err.message.contains("outside the project"), "{}", err.message);
        let err = host
            .call("media.scopes", json!({ "frame": 0, "width": 10 }))
            .unwrap_err();
        assert!(err.message.contains("between 64 and 1920"), "{}", err.message);

        if !(melt_available() && ffmpeg_available()) {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        let report = host
            .call("media.scopes", json!({ "frame": 0, "width": 320 }))
            .unwrap();
        assert_eq!(report["frame"], 0);
        assert_eq!(report["width"], 320);
        assert_eq!(report["height"], 180);
        let pixels = 320u64 * 180;
        assert_eq!(report["pixels"], pixels);
        let sum = |values: &Value| -> u64 {
            values
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap())
                .sum()
        };
        let hist = &report["histogram"];
        assert_eq!(hist["r"].as_array().unwrap().len(), 64);
        assert_eq!(sum(&hist["r"]), pixels);
        assert_eq!(sum(&hist["g"]), pixels);
        assert_eq!(sum(&hist["b"]), pixels);
        assert_eq!(sum(&hist["luma"]), pixels);
        // The pure-red title text replaces green/blue with zero while red
        // stays saturated, so the red channel has more full-brightness pixels
        // than green and a higher mean.
        let r = hist["r"].as_array().unwrap();
        let g = hist["g"].as_array().unwrap();
        assert!(
            r[63].as_u64().unwrap() > g[63].as_u64().unwrap(),
            "red title text missing from histogram: {hist}"
        );
        let waveform = &report["waveform"];
        assert_eq!(waveform["columns"], 64);
        assert_eq!(waveform["levels"], 32);
        assert_eq!(sum(&waveform["counts"]), pixels);
        let vectorscope = &report["vectorscope"];
        assert_eq!(vectorscope["grid"], 16);
        assert_eq!(sum(&vectorscope["counts"]), pixels);
        assert!(vectorscope["max"].as_u64().unwrap() >= 1);
        assert!(report["mean_luma"].as_f64().unwrap() > 0.0);
        assert_eq!(report["min_luma"], 0);
        assert!(report["max_luma"].as_u64().unwrap() > 100);
        let mean_rgb = report["mean_rgb"].as_array().unwrap();
        assert!(mean_rgb[0].as_f64().unwrap() > 0.0);
        assert!(
            mean_rgb[0].as_f64().unwrap() > mean_rgb[1].as_f64().unwrap(),
            "red mean should exceed green: {mean_rgb:?}"
        );
        let still = PathBuf::from(report["output"].as_str().unwrap());
        assert!(still.exists(), "scope still missing at {}", still.display());
        assert!(dir.join("preview").join("scopes-frame.png").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_title_add_edit_undo_save_reopen_locked_and_render() {
        let dir = init_session("titles");
        let host = Host::new(&dir).unwrap();
        let before = host.call("project.inspect", Value::Null).unwrap();
        let base_revision = before["revision"].as_u64().unwrap();

        // Add a title clip on the empty v2 track at the playhead (frame 0):
        // one transaction carries the title source and the timeline clip.
        let title_text = "Héllo Ω — 世界";
        let tx = json!({
            "label": "add title at playhead",
            "actor": "human",
            "base_revision": base_revision,
            "operations": [
                {
                    "op": "add_source",
                    "source": {
                        "id": "title-1",
                        "service": "kdenlivetitle",
                        "resource": "",
                        "length": 50,
                        "caption": title_text,
                        "hash": null,
                        "extra": {},
                        "title": { "text": title_text, "font_size": 72, "color": "#ffdc28" }
                    }
                },
                {
                    "op": "add_clip",
                    "track_id": "v2",
                    "clip": {
                        "id": "title-clip-1",
                        "source_id": "title-1",
                        "resource": null,
                        "start": 0,
                        "duration": 50,
                        "source_in": 0,
                        "speed": 1.0,
                        "effects": [],
                        "label": null,
                        "color": null
                    }
                }
            ]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");

        let status = host.call("timeline.inspect", json!({ "playhead": 0 })).unwrap();
        let source = status["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "title-1")
            .cloned()
            .expect("title source in status");
        assert_eq!(source["service"], "kdenlivetitle");
        assert_eq!(source["title"]["text"], title_text);
        assert_eq!(source["title"]["font_size"], 72);
        assert_eq!(source["title"]["color"], "#ffdc28");
        let clip = status["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v2")
            .and_then(|t| t["clips"].as_array())
            .and_then(|clips| clips.iter().find(|c| c["id"] == "title-clip-1"))
            .cloned()
            .expect("title clip in status");
        assert_eq!(clip["source_id"], "title-1");
        assert_eq!(clip["start"], 0);
        assert_eq!(clip["duration"], 50);

        // Render the title to a still when the toolchain is present: the
        // foreground colour must actually appear in the frame.
        let can_render = melt_available() && ffmpeg_available();
        if can_render {
            let still = host
                .call("preview.frame", json!({ "frame": 0, "out": "preview/title-yellow.png" }))
                .unwrap();
            let png = PathBuf::from(still["output"].as_str().unwrap());
            // Preview stills render at preview resolution (960 px wide by
            // default) instead of the full project profile.
            assert_eq!(png_dimensions(&png), (960, 540));
            assert!(
                png_has_color(&png, |r, g, b| r > 200 && g > 170 && b < 110),
                "yellow title text did not render into {}",
                png.display()
            );
        }

        // Edit text, size and colour; Unicode must survive the round trip.
        let updated_text = "Nuevo título Ω 世界";
        let tx = json!({
            "label": "edit title",
            "actor": "human",
            "base_revision": status["revision"],
            "operations": [{
                "op": "update_title",
                "source_id": "title-1",
                "title": { "text": updated_text, "font_size": 96, "color": "#00FF88" }
            }]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        let status = host.call("timeline.inspect", json!({ "playhead": 0 })).unwrap();
        let source = status["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "title-1")
            .unwrap();
        assert_eq!(source["title"]["text"], updated_text);
        assert_eq!(source["title"]["font_size"], 96);
        assert_eq!(source["title"]["color"], "#00ff88");
        if can_render {
            let still = host
                .call("preview.frame", json!({ "frame": 0, "out": "preview/title-green.png" }))
                .unwrap();
            let png = PathBuf::from(still["output"].as_str().unwrap());
            assert!(
                png_has_color(&png, |r, g, b| r < 90 && g > 180 && b > 80 && b < 210),
                "green title text did not render into {}",
                png.display()
            );
            assert!(
                !png_has_color(&png, |r, g, b| r > 200 && g > 170 && b < 110),
                "the old yellow title colour is still visible in {}",
                png.display()
            );
        }

        // Undo/redo of the title edit.
        host.call("edit.undo", json!({ "actor": "human" })).unwrap();
        let after_undo = host.call("timeline.inspect", json!({ "playhead": 0 })).unwrap();
        let source = after_undo["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "title-1")
            .unwrap();
        assert_eq!(source["title"]["text"], title_text);
        assert_eq!(source["title"]["font_size"], 72);
        assert_eq!(source["title"]["color"], "#ffdc28");
        host.call("edit.redo", json!({ "actor": "human" })).unwrap();
        let after_redo = host.call("timeline.inspect", json!({ "playhead": 0 })).unwrap();
        let source = after_redo["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "title-1")
            .unwrap();
        assert_eq!(source["title"]["text"], updated_text);
        assert_eq!(source["title"]["font_size"], 96);

        // Locked tracks refuse both adding and editing titles.
        let tx = json!({
            "label": "lock v2",
            "actor": "human",
            "base_revision": after_redo["revision"],
            "operations": [{ "op": "set_track_state", "track_id": "v2", "locked": true }]
        });
        host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        let locked_status = host.call("project.inspect", Value::Null).unwrap();
        let locked_update = host.call(
            "edit.apply",
            json!({ "transaction": {
                "label": "edit title on locked track",
                "actor": "human",
                "base_revision": locked_status["revision"],
                "operations": [{
                    "op": "update_title",
                    "source_id": "title-1",
                    "title": { "text": "Nope", "font_size": 96, "color": "#00ff88" }
                }]
            }}),
        )
        .unwrap_err();
        assert!(locked_update.message.contains("locked"), "{}", locked_update.message);
        let locked_add = host.call(
            "edit.apply",
            json!({ "transaction": {
                "label": "add title on locked track",
                "actor": "human",
                "base_revision": locked_status["revision"],
                "operations": [
                    {
                        "op": "add_source",
                        "source": {
                            "id": "title-locked",
                            "service": "kdenlivetitle",
                            "resource": "",
                            "length": 25,
                            "title": { "text": "Locked", "font_size": 48, "color": "#ffffff" }
                        }
                    },
                    {
                        "op": "add_clip",
                        "track_id": "v2",
                        "clip": {
                            "id": "title-clip-locked",
                            "source_id": "title-locked",
                            "start": 100,
                            "duration": 25,
                            "source_in": 0,
                            "speed": 1.0
                        }
                    }
                ]
            }}),
        )
        .unwrap_err();
        assert!(locked_add.message.contains("locked"), "{}", locked_add.message);
        let after_locked = host.call("project.inspect", Value::Null).unwrap();
        assert!(!after_locked["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "title-locked"));

        // Save through the bridge and reopen in a fresh session: the title
        // producer (embedded xmldata) and its Unicode content survive.
        let saved = host
            .call("session.save", json!({ "out": "saved-titles.kdenlive" }))
            .unwrap();
        let saved_path = PathBuf::from(saved["output"].as_str().unwrap());
        assert!(saved_path.exists(), "{}", saved_path.display());
        let xml = fs::read_to_string(&saved_path).unwrap();
        assert!(xml.contains("kdenlivetitle"));
        assert!(xml.contains("kdenlive:clip_type"));
        assert!(xml.contains("<property name=\"resource\"/>"));
        assert!(xml.contains(updated_text));

        let reopen_dir = std::env::temp_dir().join(format!(
            "widevideo-rpc-test-titles-reopen-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&reopen_dir);
        Session::init(&saved_path, &reopen_dir).unwrap();
        let reopened = Host::new(&reopen_dir).unwrap();
        let status = reopened.call("timeline.inspect", json!({ "playhead": 0 })).unwrap();
        let source = status["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "title-1")
            .cloned()
            .expect("title source after reopen");
        assert_eq!(source["service"], "kdenlivetitle");
        assert_eq!(source["title"]["text"], updated_text);
        assert_eq!(source["title"]["font_size"], 96);
        assert_eq!(source["title"]["color"], "#00ff88");
        assert_eq!(source["resource"], "");
        let clip = status["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v2")
            .and_then(|t| t["clips"].as_array())
            .and_then(|clips| clips.iter().find(|c| c["id"] == "title-clip-1"))
            .cloned()
            .expect("title clip after reopen");
        assert_eq!(clip["source_id"], "title-1");
        if can_render {
            let still = reopened
                .call("preview.frame", json!({ "frame": 0, "out": "preview/title-reopen.png" }))
                .unwrap();
            let png = PathBuf::from(still["output"].as_str().unwrap());
            assert!(
                png_has_color(&png, |r, g, b| r < 90 && g > 180 && b > 80 && b < 210),
                "reopened title did not render green in {}",
                png.display()
            );
        }

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&reopen_dir);
    }

    #[test]
    fn edl_export_writes_cmx3600_cut_list_and_contains_ai_outputs() {
        let dir = init_session("edl");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // AI callers may not write outside the session directory.
        let err = agent
            .call("edl.export", json!({ "out": "../outside.edl" }))
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);

        // Default output path and the av fixture's two clips (a2/c2 and v1/c2-2).
        let exported = owner.call("edl.export", Value::Null).unwrap();
        assert_eq!(exported["events"], 2, "{exported}");
        assert_eq!(exported["fps"], 25, "{exported}");
        assert_eq!(exported["title"], "Untitled", "{exported}");
        let out_path = PathBuf::from(exported["output"].as_str().unwrap());
        assert_eq!(out_path, dir.join("timeline.edl"));
        let text = fs::read_to_string(&out_path).unwrap();
        assert_eq!(exported["bytes"].as_u64().unwrap() as usize, text.len());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "TITLE: Untitled");
        assert_eq!(lines[1], "FCM: NON-DROP FRAME");
        assert_eq!(lines[2], "");
        // Video event first on the record-in tie, audio second.
        assert!(
            lines[3].starts_with("001  ") && lines[3].contains(" V     C        "),
            "{:?}",
            lines[3]
        );
        assert!(
            lines[3].ends_with("00:00:00:00 00:00:20:00 00:00:00:00 00:00:20:00"),
            "{:?}",
            lines[3]
        );
        assert!(lines[4].starts_with("* FROM CLIP NAME: "), "{:?}", lines[4]);
        let audio = lines.iter().find(|l| l.contains(" A2    C        ")).expect("audio event");
        assert!(audio.starts_with("00"), "{audio}");
        assert!(audio.ends_with("00:00:00:00 00:00:20:00 00:00:00:00 00:00:20:00"), "{audio}");
        assert_eq!(
            text.matches("* FROM CLIP NAME:").count(),
            2,
            "{text}"
        );
        assert!(exported["warnings"].is_array());
        assert_eq!(owner.call("project.inspect", Value::Null).unwrap()["revision"], 0);

        // Explicit output path and title override.
        let exported = owner
            .call("edl.export", json!({ "out": "exports/cut.edl", "title": "Cut 1\nDraft" }))
            .unwrap();
        assert_eq!(exported["title"], "Cut 1 Draft");
        let custom = PathBuf::from(exported["output"].as_str().unwrap());
        assert_eq!(custom, dir.join("exports").join("cut.edl"));
        assert!(fs::read_to_string(&custom).unwrap().starts_with("TITLE: Cut 1 Draft\n"));

        // Unscoped callers cannot reach the Export method without the Render
        // scope (the owner has every scope).
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("edl.export", json!({ "out": "observe.edl" }))
            .unwrap_err();
        assert!(err.message.contains("scope"), "{}", err.message);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn edl_import_adds_sources_tracks_and_contains_ai_inputs() {
        let dir = init_session("edl-import");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // AI callers may not read EDL files outside the session directory.
        let outside = std::env::temp_dir().join(format!(
            "widevideo-outside-import-{}.edl",
            std::process::id()
        ));
        fs::write(&outside, "FCM: NON-DROP FRAME\n").unwrap();
        let err = agent
            .call("edl.import", json!({ "path": outside.display().to_string() }))
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);

        // A real media file next to the EDL, referenced by a relative
        // SOURCE FILE comment, on a video channel the project does not have.
        let media_dir = dir.join("media");
        fs::create_dir_all(&media_dir).unwrap();
        fs::write(media_dir.join("shot one.mp4"), b"bytes").unwrap();
        let base = owner.call("project.inspect", Value::Null).unwrap();
        let video_tracks = base["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["kind"] == "video")
            .count();
        let channel = format!("V{}", video_tracks + 1);
        let new_track_id = format!("v{}", video_tracks + 1);
        let edl = format!(
            "TITLE: RPC Import\nFCM: NON-DROP FRAME\n\n001  TAPE1    {channel:<5} C        00:00:00:10 00:00:01:10 00:00:40:00 00:00:41:00\n* FROM CLIP NAME: Shot One\n* SOURCE FILE: media/shot one.mp4\n002  AX       V     C        00:00:00:00 00:00:01:00 00:00:42:00 00:00:43:00\n"
        );
        let edl_path = dir.join("cut.edl");
        fs::write(&edl_path, &edl).unwrap();

        // Missing file and observe-only scope leave the project untouched.
        let err = owner
            .call("edl.import", json!({ "path": "nope.edl" }))
            .unwrap_err();
        assert!(err.message.contains("cannot read"), "{}", err.message);
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("edl.import", json!({ "path": "cut.edl" }))
            .unwrap_err();
        assert!(err.message.contains("scope"), "{}", err.message);
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            0
        );

        // AI callers import through the edit path (base_revision is filled in
        // automatically) and relative paths resolve inside the session.
        let imported = agent
            .call(
                "edl.import",
                json!({ "path": "cut.edl", "label": "import cut" }),
            )
            .unwrap();
        assert_eq!(imported["status"], "committed", "{imported}");
        assert_eq!(imported["title"], "RPC Import", "{imported}");
        assert_eq!(imported["fps"], 25);
        assert_eq!(imported["events"], 1);
        assert_eq!(imported["skipped"], 1);
        assert_eq!(imported["sources_created"], 1);
        assert_eq!(imported["tracks_created"], 1);
        assert_eq!(PathBuf::from(imported["edl"].as_str().unwrap()), edl_path);
        let warnings = imported["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains("reel AX"));

        let status = owner.call("timeline.inspect", json!({})).unwrap();
        let track = status["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == new_track_id.as_str())
            .expect("created video track");
        let clips = track["clips"].as_array().unwrap();
        assert_eq!(clips.len(), 1, "{track}");
        assert_eq!(clips[0]["id"], "edl-001");
        assert_eq!(clips[0]["source_id"], "edl-src-1");
        assert_eq!(clips[0]["start"], 1000);
        assert_eq!(clips[0]["duration"], 25);
        assert_eq!(clips[0]["source_in"], 10);
        assert_eq!(clips[0]["label"], "Shot One");
        let source = status["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "edl-src-1")
            .expect("added source");
        assert_eq!(source["service"], "avformat-novalidate");
        assert_eq!(source["caption"], "Shot One");
        assert_eq!(source["length"], 35);
        assert_eq!(
            PathBuf::from(source["resource"].as_str().unwrap()),
            media_dir.join("shot one.mp4")
        );

        // Importing the same EDL again overlaps the placed clip and is
        // refused without touching the revision.
        let err = owner
            .call("edl.import", json!({ "path": "cut.edl" }))
            .unwrap_err();
        assert!(
            err.message.contains("overlaps existing clip 'edl-001'"),
            "{}",
            err.message
        );
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            1
        );

        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fcpxml_import_reads_spine_lanes_and_contains_ai_inputs() {
        let dir = init_session("fcpxml-import");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // AI callers may not read FCPXML files outside the session directory.
        let outside = std::env::temp_dir().join(format!(
            "widevideo-outside-import-{}.fcpxml",
            std::process::id()
        ));
        fs::write(&outside, "<fcpxml version=\"1.10\"/>").unwrap();
        let err = agent
            .call("fcpxml.import", json!({ "path": outside.display().to_string() }))
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);

        // A real media file next to the FCPXML, referenced by a relative
        // file URL, on video and audio lanes the project does not have yet.
        let media_dir = dir.join("media");
        fs::create_dir_all(&media_dir).unwrap();
        fs::write(media_dir.join("shot one.mp4"), b"bytes").unwrap();
        let base = owner.call("project.inspect", Value::Null).unwrap();
        let tracks = base["tracks"].as_array().unwrap();
        let video_tracks = tracks.iter().filter(|t| t["kind"] == "video").count();
        let audio_tracks = tracks.iter().filter(|t| t["kind"] == "audio").count();
        let video_lane = video_tracks;
        let new_video_track_id = format!("v{}", video_tracks + 1);
        let audio_lane = -(audio_tracks as i32 + 1);
        let new_audio_track_id = format!("a{}", audio_tracks + 1);
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.10">
    <resources>
        <format id="r1" name="FFVideoFormat1080p25" frameDuration="1/25s" width="1920" height="1080"/>
        <asset id="r2" name="Shot One" start="0s" duration="2s" hasVideo="1" hasAudio="1">
            <media-rep kind="original-media" src="media/shot%20one.mp4"/>
        </asset>
    </resources>
    <library>
        <event name="RPC Event">
            <project name="RPC FCPXML">
                <sequence format="r1" duration="3s" tcStart="0s" tcFormat="NDF">
                    <spine>
                        <asset-clip ref="r2" offset="40s" name="Shot One" start="10/25s" duration="1s" format="r1">
                            <asset-clip ref="r2" lane="{video_lane}" offset="0s" name="Overlay" start="0s" duration="1/5s" format="r1"/>
                            <asset-clip ref="r2" lane="{audio_lane}" offset="10/25s" name="Audio" start="0s" duration="1s" audioRole="dialogue"/>
                        </asset-clip>
                        <title ref="r2" offset="41s" name="Lower Third" duration="1s"/>
                    </spine>
                </sequence>
            </project>
        </event>
    </library>
</fcpxml>
"#
        );
        let fcpxml_path = dir.join("edit.fcpxml");
        fs::write(&fcpxml_path, &document).unwrap();

        // Missing file and observe-only scope leave the project untouched.
        let err = owner
            .call("fcpxml.import", json!({ "path": "nope.fcpxml" }))
            .unwrap_err();
        assert!(err.message.contains("cannot read"), "{}", err.message);
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("fcpxml.import", json!({ "path": "edit.fcpxml" }))
            .unwrap_err();
        assert!(err.message.contains("scope"), "{}", err.message);
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            0
        );

        // AI callers import through the edit path (base_revision is filled in
        // automatically) and relative paths resolve inside the session.
        let imported = agent
            .call(
                "fcpxml.import",
                json!({ "path": "edit.fcpxml", "label": "import fcpxml" }),
            )
            .unwrap();
        assert_eq!(imported["status"], "committed", "{imported}");
        assert_eq!(imported["title"], "RPC FCPXML", "{imported}");
        assert_eq!(imported["fps"], 25);
        assert_eq!(imported["clips"], 3);
        assert_eq!(imported["skipped"], 1);
        assert_eq!(imported["sources_created"], 1);
        assert_eq!(imported["tracks_created"], 2);
        assert_eq!(
            PathBuf::from(imported["fcpxml"].as_str().unwrap()),
            fcpxml_path
        );
        let warnings = imported["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains("<title> 'Lower Third'"));

        let status = owner.call("timeline.inspect", json!({})).unwrap();
        let track = |id: &str| -> Value {
            status["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == id)
                .cloned()
                .unwrap_or_else(|| panic!("missing track {id}: {status}"))
        };
        let v1 = track("v1");
        // The fixture already has one clip on v1; the spine clip lands after it.
        let v1_clips = v1["clips"].as_array().unwrap();
        assert_eq!(v1_clips.len(), 2, "{v1}");
        let spine = v1_clips
            .iter()
            .find(|c| c["id"] == "fcpxml-001")
            .expect("imported spine clip");
        assert_eq!(spine["source_id"], "fcpxml-src-1");
        assert_eq!(spine["start"], 1000);
        assert_eq!(spine["duration"], 25);
        assert_eq!(spine["source_in"], 10);
        assert_eq!(spine["label"], "Shot One");

        let overlay = track(&new_video_track_id);
        let overlay_clips = overlay["clips"].as_array().unwrap();
        assert_eq!(overlay_clips.len(), 1, "{overlay}");
        assert_eq!(overlay_clips[0]["id"], "fcpxml-002");
        assert_eq!(overlay_clips[0]["start"], 1000);
        // 1/5s is five frames at 25 fps.
        assert_eq!(overlay_clips[0]["duration"], 5);
        assert_eq!(overlay_clips[0]["label"], "Overlay");

        let audio = track(&new_audio_track_id);
        let audio_clips = audio["clips"].as_array().unwrap();
        assert_eq!(audio_clips.len(), 1, "{audio}");
        assert_eq!(audio_clips[0]["id"], "fcpxml-003");
        assert_eq!(audio_clips[0]["start"], 1010);
        assert_eq!(audio_clips[0]["duration"], 25);
        assert_eq!(audio_clips[0]["source_in"], 0);
        assert_eq!(audio_clips[0]["label"], "Audio");

        let source = status["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "fcpxml-src-1")
            .expect("added source");
        assert_eq!(source["service"], "avformat-novalidate");
        assert_eq!(source["caption"], "Shot One");
        assert_eq!(source["length"], 50);
        assert_eq!(
            PathBuf::from(source["resource"].as_str().unwrap()),
            media_dir.join("shot one.mp4")
        );

        // Importing the same document again overlaps the placed clip and is
        // refused without touching the revision.
        let err = owner
            .call("fcpxml.import", json!({ "path": "edit.fcpxml" }))
            .unwrap_err();
        assert!(
            err.message.contains("overlaps existing clip 'fcpxml-001'"),
            "{}",
            err.message
        );
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            1
        );

        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn fcpxml_export_writes_spine_document_and_contains_ai_outputs() {
        let dir = init_session("fcpxml");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // AI callers may not write outside the session directory.
        let err = agent
            .call("fcpxml.export", json!({ "out": "../outside.fcpxml" }))
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);

        // Default output path. The av fixture's clips are blipflash
        // generators (no media file), so they are skipped with warnings and
        // the spine is one gap covering the timeline.
        let exported = owner.call("fcpxml.export", Value::Null).unwrap();
        assert_eq!(exported["title"], "Untitled", "{exported}");
        assert_eq!(exported["format"], "FFVideoFormat1080p25", "{exported}");
        assert_eq!(exported["frame_rate"], json!({ "num": 25, "den": 1 }), "{exported}");
        assert_eq!(exported["duration_frames"], 500, "{exported}");
        assert_eq!(exported["clips"], 0, "{exported}");
        assert_eq!(exported["assets"], 0, "{exported}");
        let out_path = PathBuf::from(exported["output"].as_str().unwrap());
        assert_eq!(out_path, dir.join("timeline.fcpxml"));
        let text = fs::read_to_string(&out_path).unwrap();
        assert_eq!(exported["bytes"].as_u64().unwrap() as usize, text.len());
        assert!(text.starts_with(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">\n"
        ), "{text}");
        assert!(text.contains("<gap offset=\"0s\" duration=\"20s\"/>"), "{text}");
        assert!(!text.contains("<asset "), "{text}");
        let warnings = exported["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap_or("").contains("title or generator")), "{exported}");
        assert_eq!(owner.call("project.inspect", Value::Null).unwrap()["revision"], 0);

        // Add a real media clip on v2 and export with a title override.
        let tx = json!({
            "label": "add real media clip",
            "actor": "human",
            "base_revision": 0,
            "operations": [
                {
                    "op": "add_source",
                    "source": {
                        "id": "real-1",
                        "service": "avformat-novalidate",
                        "resource": "D:\\media\\Shot One.mp4",
                        "length": 500,
                        "caption": "Shot One",
                        "hash": null,
                        "extra": {}
                    }
                },
                {
                    "op": "add_clip",
                    "track_id": "v2",
                    "clip": {
                        "id": "real-clip-1",
                        "source_id": "real-1",
                        "resource": null,
                        "start": 50,
                        "duration": 100,
                        "source_in": 10,
                        "speed": 1.0,
                        "effects": [],
                        "label": null,
                        "color": null
                    }
                }
            ]
        });
        let applied = owner.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        let exported = owner
            .call(
                "fcpxml.export",
                json!({ "out": "exports/cut.fcpxml", "title": "Cut <1> & \"draft\"" }),
            )
            .unwrap();
        assert_eq!(exported["title"], "Cut <1> & \"draft\"");
        assert_eq!(exported["clips"], 1, "{exported}");
        assert_eq!(exported["assets"], 1, "{exported}");
        assert_eq!(exported["duration_frames"], 500, "{exported}");
        let custom = PathBuf::from(exported["output"].as_str().unwrap());
        assert_eq!(custom, dir.join("exports").join("cut.fcpxml"));
        let xml = fs::read_to_string(&custom).unwrap();
        assert!(xml.contains("<event name=\"Cut &lt;1&gt; &amp; &quot;draft&quot;\">"), "{xml}");
        assert!(xml.contains("<asset id=\"r2\" name=\"Shot One\""), "{xml}");
        assert!(xml.contains("src=\"file:///D:/media/Shot%20One.mp4\""), "{xml}");
        assert!(xml.contains(
            "<asset-clip ref=\"r2\" offset=\"2s\" name=\"Shot One\" start=\"2/5s\" duration=\"4s\" format=\"r1\" tcFormat=\"NDF\"/>"
        ), "{xml}");
        assert!(xml.contains("<gap offset=\"0s\" duration=\"2s\"/>"), "{xml}");
        assert!(xml.contains("<gap offset=\"6s\" duration=\"14s\"/>"), "{xml}");
        assert_eq!(owner.call("project.inspect", Value::Null).unwrap()["revision"], 1);

        // Unscoped callers cannot reach the Render method.
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("fcpxml.export", json!({ "out": "observe.fcpxml" }))
            .unwrap_err();
        assert!(err.message.contains("scope"), "{}", err.message);

        let _ = fs::remove_dir_all(&dir);
    }

    fn fixture_session(tag: &str, fixture: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join(fixture);
        let dir = std::env::temp_dir().join(format!("widevideo-rpc-test-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Session::init(&project, &dir).unwrap();
        dir
    }

    fn clear_clips_operations(host: &Host) -> Vec<Value> {
        let status = host.call("timeline.inspect", json!({})).unwrap();
        let mut ops = Vec::new();
        for track in status["tracks"].as_array().unwrap() {
            if let Some(clips) = track["clips"].as_array() {
                for clip in clips {
                    ops.push(json!({
                        "op": "remove_clip",
                        "track_id": track["id"],
                        "clip_id": clip["id"],
                    }));
                }
            }
        }
        ops
    }

    #[test]
    fn aaf_export_writes_compound_file_and_contains_ai_outputs() {
        let dir = fixture_session("aaf", "missing-proxy.kdenlive");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // AI callers may not write outside the session directory.
        let err = agent
            .call("aaf.export", json!({ "out": "../outside.aaf" }))
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);

        // Default output path: a real compound file with the timeline.
        let exported = owner.call("aaf.export", Value::Null).unwrap();
        assert_eq!(exported["title"], "Sequence 1", "{exported}");
        assert_eq!(exported["frame_rate"], json!({ "num": 25, "den": 1 }), "{exported}");
        assert_eq!(exported["duration_frames"], 11, "{exported}");
        assert_eq!(exported["clips"], 4, "{exported}");
        assert_eq!(exported["compositions"], 1, "{exported}");
        assert!(exported["tracks"].as_u64().unwrap() >= 2, "{exported}");
        assert!(exported["masters"].as_u64().unwrap() >= 1, "{exported}");
        let out_path = PathBuf::from(exported["output"].as_str().unwrap());
        assert_eq!(out_path, dir.join("timeline.aaf"));
        let bytes = fs::read(&out_path).unwrap();
        assert_eq!(exported["bytes"].as_u64().unwrap() as usize, bytes.len());
        assert!(bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]), "not a compound file");
        assert_eq!(owner.call("project.inspect", Value::Null).unwrap()["revision"], 0);

        // Custom output path and title override.
        let exported = owner
            .call(
                "aaf.export",
                json!({ "out": "exports/cut.aaf", "title": "Cut v1" }),
            )
            .unwrap();
        assert_eq!(exported["title"], "Cut v1");
        let custom = PathBuf::from(exported["output"].as_str().unwrap());
        assert_eq!(custom, dir.join("exports").join("cut.aaf"));
        assert!(fs::read(&custom).unwrap().starts_with(&[0xd0, 0xcf, 0x11, 0xe0]));

        // Unscoped callers cannot reach the Render method.
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("aaf.export", json!({ "out": "observe.aaf" }))
            .unwrap_err();
        assert!(err.message.contains("scope"), "{}", err.message);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aaf_import_reads_composition_and_contains_ai_inputs() {
        // Source session: a single real media clip on a video track, exported
        // to an AAF file whose locator points at the media file on disk.
        let source_dir = init_session("aaf-source");
        let source_owner = Host::new(&source_dir).unwrap();
        let media_dir = source_dir.join("media");
        fs::create_dir_all(&media_dir).unwrap();
        let media_file = media_dir.join("shot one.mp4");
        fs::write(&media_file, b"bytes").unwrap();
        let base = source_owner.call("timeline.inspect", json!({})).unwrap();
        let video_track = base["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["kind"] == "video")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let mut ops = clear_clips_operations(&source_owner);
        ops.push(json!({
            "op": "add_source",
            "source": {
                "id": "real-1",
                "service": "avformat-novalidate",
                "resource": media_file.display().to_string(),
                "length": 500,
                "caption": "Shot One",
                "hash": null,
                "extra": {}
            }
        }));
        ops.push(json!({
            "op": "add_clip",
            "track_id": video_track,
            "clip": {
                "id": "real-clip-1",
                "source_id": "real-1",
                "resource": null,
                "start": 10,
                "duration": 20,
                "source_in": 5,
                "speed": 1.0,
                "effects": [],
                "label": "Real Clip",
                "color": null
            }
        }));
        let revision = source_owner.call("project.inspect", Value::Null).unwrap()["revision"].clone();
        let tx = json!({
            "label": "place real clip",
            "actor": "human",
            "base_revision": revision,
            "operations": ops,
        });
        let applied = source_owner
            .call("edit.apply", json!({ "transaction": tx }))
            .unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        let exported = source_owner
            .call("aaf.export", json!({ "out": "cut.aaf" }))
            .unwrap();
        assert_eq!(exported["clips"], 1, "{exported}");
        assert_eq!(exported["duration_frames"], 30, "{exported}");
        let title = exported["title"].as_str().unwrap().to_string();
        let aaf_bytes = fs::read(&exported["output"].as_str().unwrap()).unwrap();

        // Target session: the same fixture with its clips cleared, plus the
        // exported AAF file inside the session directory.
        let dir = init_session("aaf-import");
        let owner = Host::new(&dir).unwrap();
        let ops = clear_clips_operations(&owner);
        let revision = owner.call("project.inspect", Value::Null).unwrap()["revision"].clone();
        let tx = json!({
            "label": "clear clips",
            "actor": "human",
            "base_revision": revision,
            "operations": ops,
        });
        owner.call("edit.apply", json!({ "transaction": tx })).unwrap();
        let cleared_revision = owner.call("project.inspect", Value::Null).unwrap()["revision"].clone();
        let aaf_path = dir.join("cut.aaf");
        fs::write(&aaf_path, &aaf_bytes).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // AI callers may not read AAF files outside the session directory.
        let outside = std::env::temp_dir().join(format!(
            "widevideo-outside-import-{}.aaf",
            std::process::id()
        ));
        fs::write(&outside, &aaf_bytes).unwrap();
        let err = agent
            .call("aaf.import", json!({ "path": outside.display().to_string() }))
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);

        // Missing and malformed files are refused without touching the project.
        let err = owner
            .call("aaf.import", json!({ "path": "nope.aaf" }))
            .unwrap_err();
        assert!(err.message.contains("cannot read"), "{}", err.message);
        fs::write(dir.join("bad.aaf"), b"not an aaf file").unwrap();
        let err = owner
            .call("aaf.import", json!({ "path": "bad.aaf" }))
            .unwrap_err();
        assert!(err.message.contains("not a valid AAF file"), "{}", err.message);
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("aaf.import", json!({ "path": "cut.aaf" }))
            .unwrap_err();
        assert!(err.message.contains("scope"), "{}", err.message);
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            cleared_revision
        );

        // AI callers import through the edit path; the media file exists at
        // its absolute locator path, so it is added to the bin.
        let imported = agent
            .call(
                "aaf.import",
                json!({ "path": "cut.aaf", "label": "import aaf" }),
            )
            .unwrap();
        assert_eq!(imported["status"], "committed", "{imported}");
        assert_eq!(imported["title"], title, "{imported}");
        assert_eq!(imported["clips"], 1, "{imported}");
        assert_eq!(imported["skipped"], 0, "{imported}");
        assert_eq!(imported["sources_created"], 1, "{imported}");
        assert_eq!(PathBuf::from(imported["aaf"].as_str().unwrap()), aaf_path);

        let status = owner.call("timeline.inspect", json!({})).unwrap();
        let clip = status["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|track| track["clips"].as_array().unwrap())
            .find(|clip| clip["id"] == "aaf-001")
            .unwrap_or_else(|| panic!("missing imported clip: {status}"));
        assert_eq!(clip["start"], 10, "{clip}");
        assert_eq!(clip["duration"], 20, "{clip}");
        assert_eq!(clip["source_in"], 5, "{clip}");
        assert_eq!(clip["label"], "Shot One", "{clip}");
        assert_eq!(clip["source_id"], "aaf-src-1", "{clip}");
        let source = status["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "aaf-src-1")
            .expect("added source");
        assert_eq!(source["caption"], "Shot One");
        assert_eq!(source["length"], 25);
        assert_eq!(
            PathBuf::from(source["resource"].as_str().unwrap()),
            media_file
        );

        // Importing the same file again overlaps the placed clip and is
        // refused without touching the revision.
        let revision_after = owner.call("project.inspect", Value::Null).unwrap()["revision"].clone();
        let err = owner
            .call("aaf.import", json!({ "path": "cut.aaf" }))
            .unwrap_err();
        assert!(
            err.message.contains("overlaps existing clip 'aaf-001'"),
            "{}",
            err.message
        );
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            revision_after
        );

        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&source_dir);
    }

    #[test]
    fn style_analyze_measures_the_session_and_a_reference_project() {
        let dir = init_session("style");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // The untouched av fixture: one 500-frame video shot at 25 fps (20 s),
        // no cuts, slow rhythm, nothing graded.
        let profile = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(profile["source"], "session", "{profile}");
        assert_eq!(profile["name"], "Untitled", "{profile}");
        assert_eq!(profile["width"], 1920);
        assert_eq!(profile["height"], 1080);
        assert_eq!(profile["frame_rate"]["num"], 25);
        assert_eq!(profile["frame_rate"]["den"], 1);
        assert_eq!(profile["duration_frames"], 500);
        assert_eq!(profile["duration_seconds"], 20.0);
        assert_eq!(profile["video_tracks"], 2);
        assert_eq!(profile["audio_tracks"], 2);
        assert_eq!(profile["primary_video_track"], "v1");
        assert_eq!(profile["clip_count"], 1);
        assert_eq!(profile["peak_video_clips"], 1);
        assert_eq!(profile["shots"], 1);
        assert_eq!(profile["cuts"].as_array().unwrap().len(), 0);
        assert_eq!(profile["cuts_per_minute"], 0.0);
        assert_eq!(profile["shot_durations"], json!([500]));
        assert_eq!(profile["average_shot_frames"], 500.0);
        assert_eq!(profile["median_shot_frames"], 500.0);
        assert_eq!(profile["min_shot_frames"], 500);
        assert_eq!(profile["max_shot_frames"], 500);
        assert_eq!(profile["rhythm"], "slow");
        assert_eq!(profile["speed_changes"], 0);
        assert_eq!(profile["min_speed"], 1.0);
        assert_eq!(profile["max_speed"], 1.0);
        assert_eq!(profile["effects"], json!([]));
        assert_eq!(profile["transitions"], json!([]));
        assert_eq!(profile["graded_clips"], 0);
        assert_eq!(profile["lut_clips"], 0);
        assert_eq!(profile["luts"], json!([]));
        assert_eq!(profile["motion_clips"], 0);
        assert_eq!(profile["title_clips"], 0);
        assert_eq!(profile["text"]["title_clips"], 0, "{profile}");
        assert_eq!(profile["text"]["caption_clips"], 0, "{profile}");
        assert_eq!(profile["text"]["samples"], json!([]), "{profile}");
        assert_eq!(profile["text"]["dominant_color"], Value::Null, "{profile}");
        assert_eq!(profile["text"]["first_frame"], Value::Null, "{profile}");
        assert_eq!(profile["tags"], json!(["slow-cut"]));
        assert!(
            profile["summary"].as_str().unwrap().contains("1 shot(s)"),
            "{profile}"
        );

        // Grading and moving v1/c2-2 shows up in the session's own profile.
        owner
            .call(
                "edit.apply",
                json!({
                    "transaction": {
                        "label": "style look",
                        "actor": "human",
                        "operations": [
                            { "op": "set_clip_grade", "track_id": "v1", "clip_id": "c2-2",
                              "grade": { "lift": [0.02, 0.01, 0.0], "gamma": [1.02, 1.0, 0.97], "gain": [1.08, 1.03, 0.94] } },
                            { "op": "set_clip_motion", "track_id": "v1", "clip_id": "c2-2",
                              "motion": { "zoom": 1.6, "center_x": 0.5, "center_y": 0.5 } }
                        ]
                    }
                }),
            )
            .unwrap();
        let profile = owner.call("style.analyze", json!({})).unwrap();
        assert_eq!(profile["graded_clips"], 1, "{profile}");
        assert_eq!(profile["motion_clips"], 1, "{profile}");
        assert_eq!(
            profile["tags"],
            json!(["slow-cut", "graded", "motion"]),
            "{profile}"
        );
        assert_eq!(profile["effects"][0]["service"], "lift_gamma_gain", "{profile}");
        assert_eq!(profile["effects"][0]["count"], 1, "{profile}");
        assert_eq!(profile["effects"].as_array().unwrap().len(), 2, "{profile}");

        // Save that edited project and analyse it as a reference file: the
        // bridge round-trips both filters, so the reference matches.
        owner
            .call("session.save", json!({ "out": "ref.kdenlive" }))
            .unwrap();
        let reference = owner
            .call("style.analyze", json!({ "reference": "ref.kdenlive" }))
            .unwrap();
        let expected = Path::new(&dir)
            .join("ref.kdenlive")
            .display()
            .to_string();
        assert_eq!(reference["source"], expected, "{reference}");
        assert_eq!(reference["shots"], 1);
        assert_eq!(reference["graded_clips"], 1, "{reference}");
        assert_eq!(reference["motion_clips"], 1, "{reference}");
        assert_eq!(
            reference["tags"],
            json!(["slow-cut", "graded", "motion"]),
            "{reference}"
        );
        // The original fixture file can also be used directly as a reference.
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join("av.kdenlive");
        let plain = owner
            .call(
                "style.analyze",
                json!({ "reference": fixture.display().to_string() }),
            )
            .unwrap();
        assert_eq!(plain["graded_clips"], 0, "{plain}");
        assert_eq!(plain["tags"], json!(["slow-cut"]));

        // AI callers may not read reference projects outside the session dir,
        // but may read one saved inside it; Analyse needs only Observe scope.
        let err = agent
            .call("style.analyze", json!({ "reference": "../../outside.kdenlive" }))
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);
        let inside = agent
            .call("style.analyze", json!({ "reference": "ref.kdenlive" }))
            .unwrap();
        assert_eq!(inside["graded_clips"], 1, "{inside}");
        // Missing references and bad paths fail cleanly.
        let err = owner
            .call("style.analyze", json!({ "reference": "missing.kdenlive" }))
            .unwrap_err();
        assert!(err.message.contains("cannot read reference project"), "{}", err.message);
        fs::create_dir_all(dir.join("empty-dir")).unwrap();
        let err = owner
            .call("style.analyze", json!({ "reference": "empty-dir" }))
            .unwrap_err();
        assert!(
            err.message.contains("no working.kdenlive or base.kdenlive"),
            "{}",
            err.message
        );
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        assert!(Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("style.analyze", Value::Null)
            .is_ok());

        // Read-only: the revision and journal did not move.
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            1
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn style_analyze_reports_title_text_and_round_trips_it_through_a_reference() {
        let dir = init_session("style-text");
        let owner = Host::new(&dir).unwrap();
        let session = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(session["text"]["title_clips"], 0, "{session}");

        // Add a title on the empty v2 track: uppercase colour must be
        // canonicalised by the edit path and reported lowercase.
        let added = owner
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "add style title",
                    "actor": "human",
                    "base_revision": 0,
                    "operations": [
                        { "op": "add_source", "source": {
                            "id": "t-style",
                            "service": "kdenlivetitle",
                            "resource": "",
                            "length": 25,
                            "caption": "Hello style",
                            "title": { "text": "Hello style", "font_size": 64, "color": "#FFDC28" }
                        }},
                        { "op": "add_clip", "track_id": "v2", "clip": {
                            "id": "t-style-clip",
                            "source_id": "t-style",
                            "resource": null,
                            "start": 10,
                            "duration": 25,
                            "source_in": 0,
                            "speed": 1.0,
                            "effects": [],
                            "label": null,
                            "color": null
                        }}
                    ]
                }}),
            )
            .unwrap();
        assert_eq!(added["status"], "committed", "{added}");

        let session = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(session["title_clips"], 1, "{session}");
        assert_eq!(session["shots"], 1, "a title clip is not a shot: {session}");
        assert_eq!(
            session["text"],
            json!({
                "title_clips": 1,
                "caption_clips": 0,
                "title_seconds": 1.0,
                "caption_seconds": 0.0,
                "first_frame": 10,
                "last_frame": 35,
                "dominant_color": "#ffdc28",
                "colors": ["#ffdc28"],
                "dominant_font_size": 64,
                "font_sizes": [64],
                "samples": ["Hello style"]
            }),
            "{session}"
        );
        assert_eq!(session["tags"], json!(["slow-cut", "titles"]), "{session}");

        // Saving and analysing the file as a reference keeps the editable
        // title metadata and the measured text section identical.
        owner
            .call("session.save", json!({ "out": "text-ref.kdenlive" }))
            .unwrap();
        let reference = owner
            .call("style.analyze", json!({ "reference": "text-ref.kdenlive" }))
            .unwrap();
        assert_eq!(reference["text"], session["text"], "{reference}");
        assert_eq!(reference["title_clips"], 1, "{reference}");
        assert_eq!(reference["shots"], 1, "{reference}");
        assert_eq!(reference["tags"], json!(["slow-cut", "titles"]), "{reference}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn style_recut_lays_bin_footage_at_reference_and_template_pacing() {
        let dir = init_session("recut");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();
        let setup = owner
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "recut setup", "actor": "human", "base_revision": 0,
                    "operations": [
                        { "op": "add_source", "source": {
                            "id": "m1", "service": "avformat-novalidate", "resource": "C:/media/a.mp4",
                            "length": 60, "caption": "A"
                        }},
                        { "op": "add_source", "source": {
                            "id": "m2", "service": "avformat-novalidate", "resource": "C:/media/b.mp4",
                            "length": 30, "caption": "B"
                        }},
                        { "op": "add_track", "track": { "id": "v9", "kind": "video", "name": "Recut" } },
                        { "op": "add_track", "track": { "id": "v10", "kind": "video", "name": "Recut 2" } }
                    ]
                }}),
            )
            .unwrap();
        assert_eq!(setup["status"], "committed", "{setup}");

        // Dry run: 0.8 s shots at 25 fps = 20 frames. m1 (60) gets 3 shots of
        // 20, m2 (30) gets 20 + 10. social-fast also adds a grade and motion.
        let dry = owner
            .call(
                "style.recut",
                json!({ "template": "social-fast", "track_id": "v9", "dry_run": true }),
            )
            .unwrap();
        assert_eq!(dry["applied"], false, "{dry}");
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["source"], "template:social-fast");
        assert_eq!(dry["template"]["name"], "social-fast");
        assert_eq!(dry["track_id"], "v9");
        assert_eq!(dry["new_track"], false);
        assert_eq!(dry["pattern_frames"], json!([20]));
        assert_eq!(dry["shots"], 5, "{dry}");
        assert_eq!(dry["total_frames"], 90);
        assert_eq!(dry["sources_used"], 2);
        assert_eq!(dry["grades"], 5);
        assert_eq!(dry["motions"], 5);
        assert_eq!(dry["operation_count"], 15);
        assert_eq!(dry["operations"][0]["op"], "add_clip");
        assert_eq!(dry["operations"][0]["track_id"], "v9");
        assert_eq!(dry["operations"][0]["clip"]["id"], "recut-001");
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            1
        );

        // Apply writes the clips and their look in one transaction.
        let applied = owner
            .call(
                "style.recut",
                json!({ "template": "social-fast", "track_id": "v9" }),
            )
            .unwrap();
        assert_eq!(applied["applied"], true, "{applied}");
        assert_eq!(applied["outcome"]["status"], "committed", "{applied}");
        assert_eq!(applied["operation_count"], 15);
        let timeline = owner.call("timeline.inspect", json!({})).unwrap();
        let v9 = timeline["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v9")
            .unwrap();
        let clips = v9["clips"].as_array().unwrap();
        assert_eq!(clips.len(), 5, "{v9}");
        let layout: Vec<(&str, &str, i64, i64, i64)> = clips
            .iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap(),
                    c["source_id"].as_str().unwrap(),
                    c["start"].as_i64().unwrap(),
                    c["duration"].as_i64().unwrap(),
                    c["source_in"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            layout,
            vec![
                ("recut-001", "m1", 0, 20, 0),
                ("recut-002", "m1", 20, 20, 20),
                ("recut-003", "m1", 40, 20, 40),
                ("recut-004", "m2", 60, 20, 0),
                ("recut-005", "m2", 80, 10, 20),
            ]
        );
        for clip in clips {
            let effects: Vec<&str> = clip["effects"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|fx| fx["id"].as_str())
                .collect();
            // Effect ids are project-unique: the first clip gets the base id
            // and later clips get a suffixed variant.
            assert!(
                effects.iter().any(|id| *id == "grade-lgg" || id.starts_with("grade-lgg-")),
                "{effects:?}"
            );
            assert!(
                effects
                    .iter()
                    .any(|id| *id == "motion-qtblend" || id.starts_with("motion-qtblend-")),
                "{effects:?}"
            );
        }
        let profile = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(profile["shots"], 5, "{profile}");
        assert_eq!(profile["graded_clips"], 5, "{profile}");
        assert_eq!(profile["motion_clips"], 5, "{profile}");

        // The occupied track is refused; look: false plans pacing only.
        let err = owner
            .call(
                "style.recut",
                json!({ "template": "social-fast", "track_id": "v9" }),
            )
            .unwrap_err();
        assert!(err.message.contains("already has clips"), "{}", err.message);
        let plain = owner
            .call(
                "style.recut",
                json!({ "template": "social-fast", "track_id": "v10", "look": false, "dry_run": true }),
            )
            .unwrap();
        assert_eq!(plain["grades"], 0, "{plain}");
        assert_eq!(plain["motions"], 0, "{plain}");
        assert_eq!(plain["operation_count"], 5);

        // A reference project copies its own shot lengths (the fixture's v1
        // has one 500-frame shot) and its dominant look (none here).
        let reference = owner
            .call(
                "style.recut",
                json!({ "reference": "base.kdenlive", "track_id": "v10" }),
            )
            .unwrap();
        assert_eq!(reference["applied"], true, "{reference}");
        assert!(reference["source"].as_str().unwrap().ends_with("base.kdenlive"), "{reference}");
        assert_eq!(reference["pattern_frames"], json!([500]));
        assert_eq!(reference["shots"], 2, "{reference}");
        assert_eq!(reference["total_frames"], 90);
        assert_eq!(reference["grades"], 0);
        assert_eq!(reference["motions"], 0);
        let timeline = owner.call("timeline.inspect", json!({})).unwrap();
        let v10 = timeline["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v10")
            .unwrap();
        assert_eq!(v10["clips"].as_array().unwrap().len(), 2, "{v10}");
        assert_eq!(v10["clips"][0]["id"], "recut-006");
        assert_eq!(v10["clips"][0]["duration"], 60);
        assert_eq!(v10["clips"][1]["id"], "recut-007");
        assert_eq!(v10["clips"][1]["duration"], 30);

        // Refusals: both/neither source, unknown template, missing reference,
        // unknown track, Observe-only scope and AI references outside the session.
        for params in [
            json!({ "template": "clean", "reference": "base.kdenlive" }),
            json!({}),
            json!({ "template": "nope" }),
            json!({ "reference": "missing.kdenlive" }),
            json!({ "template": "clean", "track_id": "nope" }),
        ] {
            let err = owner.call("style.recut", params).unwrap_err();
            assert!(!err.message.is_empty());
        }
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("style.recut", json!({ "template": "clean", "track_id": "v10" }))
            .unwrap_err();
        assert!(err.message.contains("scope"), "{}", err.message);
        let outside = std::env::temp_dir().join(format!(
            "widevideo-outside-recut-{}.kdenlive",
            std::process::id()
        ));
        fs::write(&outside, "<mlt/>").unwrap();
        let err = agent
            .call(
                "style.recut",
                json!({ "reference": outside.display().to_string() }),
            )
            .unwrap_err();
        assert!(
            err.message.to_lowercase().contains("inside") || err.message.to_lowercase().contains("access"),
            "{}",
            err.message
        );
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            3
        );
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn style_templates_list_and_style_apply_writes_grade_and_motion() {
        let dir = init_session("styleapply");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();
        // Motion read back from the 3-decimal `rect` string drifts by < 1e-4.
        let approx = |value: &Value, expected: f64| {
            (value.as_f64().unwrap_or(f64::NAN) - expected).abs() < 1e-3
        };

        // Built-in templates are listed (Observe, read-only).
        let listed = owner.call("style.templates", Value::Null).unwrap();
        let templates = listed["templates"].as_array().unwrap();
        let names: Vec<&str> = templates
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["social-fast", "cinematic-slow", "vlog-warm", "clean"]);
        assert_eq!(templates[0]["label"], "Fast Social Cut");
        assert_eq!(templates[0]["rhythm"], "fast");
        assert!(approx(&templates[0]["grade"]["gain"][0], 1.1), "{listed}");
        assert!(approx(&templates[0]["motion"]["zoom"], 1.6), "{listed}");
        assert_eq!(templates[0]["tags"], json!(["fast-cut", "graded", "motion"]));
        assert_eq!(templates[3]["grade"], Value::Null, "{listed}");
        assert_eq!(templates[3]["motion"], Value::Null, "{listed}");

        // Dry run reports what would change without touching the session.
        let dry = owner
            .call(
                "style.apply",
                json!({ "template": "social-fast", "dry_run": true }),
            )
            .unwrap();
        assert_eq!(dry["applied"], false, "{dry}");
        assert_eq!(dry["dry_run"], true, "{dry}");
        assert_eq!(dry["source"], "template:social-fast");
        assert_eq!(dry["template"]["name"], "social-fast");
        assert_eq!(dry["operation_count"], 2, "{dry}");
        assert_eq!(dry["grades"], 1);
        assert_eq!(dry["motions"], 1);
        assert_eq!(dry["operations"][0]["op"], "set_clip_grade");
        assert_eq!(dry["operations"][0]["track_id"], "v1");
        assert_eq!(dry["operations"][0]["clip_id"], "c2-2");
        assert_eq!(dry["operations"][1]["op"], "set_clip_motion");
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            0
        );

        // Apply: one transaction sets both the grade and the motion on v1/c2-2.
        let applied = owner
            .call("style.apply", json!({ "template": "social-fast" }))
            .unwrap();
        assert_eq!(applied["applied"], true, "{applied}");
        assert_eq!(applied["dry_run"], false);
        assert_eq!(applied["outcome"]["status"], "committed", "{applied}");
        assert_eq!(applied["operation_count"], 2);
        assert_eq!(
            applied["outcome"]["entry"]["operations"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let profile = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(profile["graded_clips"], 1, "{profile}");
        assert_eq!(profile["motion_clips"], 1, "{profile}");
        assert!(approx(&profile["dominant_grade"]["gain"][0], 1.1), "{profile}");
        assert!(approx(&profile["dominant_motion"]["zoom"], 1.6), "{profile}");

        // Applying the same template again is a clean no-op error.
        let err = owner
            .call("style.apply", json!({ "template": "social-fast" }))
            .unwrap_err();
        assert!(err.message.contains("already matches every video clip"), "{}", err.message);

        // Undo removes both effects in one step.
        owner.call("edit.undo", json!({ "actor": "human" })).unwrap();
        let profile = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(profile["graded_clips"], 0, "{profile}");
        assert_eq!(profile["motion_clips"], 0, "{profile}");

        // Rejections: bad template, both/neither source, audio track, empty
        // video track, clean template with no look.
        let err = owner
            .call("style.apply", json!({ "template": "nope" }))
            .unwrap_err();
        assert!(err.message.contains("unknown style template 'nope'"), "{}", err.message);
        assert!(err.message.contains("'social-fast'"), "{}", err.message);
        let err = owner
            .call(
                "style.apply",
                json!({ "template": "social-fast", "reference": "x.kdenlive" }),
            )
            .unwrap_err();
        assert!(err.message.contains("not both"), "{}", err.message);
        let err = owner.call("style.apply", json!({})).unwrap_err();
        assert!(err.message.contains("requires 'template'"), "{}", err.message);
        let err = owner
            .call(
                "style.apply",
                json!({ "template": "social-fast", "track_id": "a2" }),
            )
            .unwrap_err();
        assert!(err.message.contains("not a video track"), "{}", err.message);
        let err = owner
            .call(
                "style.apply",
                json!({ "template": "social-fast", "track_id": "v2" }),
            )
            .unwrap_err();
        assert!(err.message.contains("no video clips"), "{}", err.message);
        let err = owner
            .call("style.apply", json!({ "template": "clean" }))
            .unwrap_err();
        assert!(err.message.contains("no grade or motion"), "{}", err.message);
        // None of the rejections changed the revision.
        assert_eq!(
            owner.call("project.inspect", Value::Null).unwrap()["revision"],
            2
        );

        // Derive a template from a reference project: warm grade + look-left.
        owner
            .call(
                "edit.apply",
                json!({
                    "transaction": {
                        "label": "reference look",
                        "actor": "human",
                        "operations": [
                            { "op": "set_clip_grade", "track_id": "v1", "clip_id": "c2-2",
                              "grade": { "lift": [0.02, 0.01, 0.0], "gamma": [1.02, 1.0, 0.97], "gain": [1.08, 1.03, 0.94] } },
                            { "op": "set_clip_motion", "track_id": "v1", "clip_id": "c2-2",
                              "motion": { "zoom": 1.4, "center_x": 0.42, "center_y": 0.5 } }
                        ]
                    }
                }),
            )
            .unwrap();
        owner
            .call(
                "session.save",
                json!({ "out": "exports/reference-look.kdenlive" }),
            )
            .unwrap();
        owner.call("edit.undo", json!({ "actor": "human" })).unwrap();
        let applied = owner
            .call(
                "style.apply",
                json!({ "reference": "exports/reference-look.kdenlive" }),
            )
            .unwrap();
        assert_eq!(applied["applied"], true, "{applied}");
        assert_eq!(applied["template"]["name"], "untitled", "{applied}");
        assert_eq!(applied["template"]["label"], "Untitled");
        assert_eq!(applied["template"]["rhythm"], "slow");
        assert!(approx(&applied["template"]["grade"]["gain"][0], 1.08), "{applied}");
        assert!(approx(&applied["template"]["motion"]["center_x"], 0.42), "{applied}");
        let expected_source = Path::new(&dir)
            .join("exports/reference-look.kdenlive")
            .display()
            .to_string();
        assert_eq!(applied["source"], expected_source, "{applied}");
        let profile = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(profile["graded_clips"], 1, "{profile}");
        assert_eq!(profile["motion_clips"], 1, "{profile}");
        assert!(approx(&profile["dominant_grade"]["gain"][0], 1.08), "{profile}");
        assert!(approx(&profile["dominant_motion"]["center_x"], 0.42), "{profile}");

        // AI callers need Edit scope and may only read references inside the
        // session directory; a non-destructive style apply commits with
        // base_revision filled in.
        let err = agent
            .call(
                "style.apply",
                json!({ "reference": "../../outside.kdenlive" }),
            )
            .unwrap_err();
        assert!(err.message.to_lowercase().contains("inside"), "{}", err.message);
        let observe_only = Caller {
            actor: "agent:observe".into(),
            origin: Origin::Ai,
            scopes: vec![Scope::Observe],
        };
        let err = Host::with_caller(&dir, observe_only)
            .unwrap()
            .call("style.apply", json!({ "template": "cinematic-slow" }))
            .unwrap_err();
        assert_eq!(err.code, -32003, "{}", err.message);
        owner.call("edit.undo", json!({ "actor": "human" })).unwrap();
        let from_agent = agent
            .call("style.apply", json!({ "template": "cinematic-slow" }))
            .unwrap();
        assert_eq!(from_agent["applied"], true, "{from_agent}");
        assert_eq!(from_agent["outcome"]["status"], "committed", "{from_agent}");
        assert_eq!(
            from_agent["outcome"]["entry"]["origin"], "ai",
            "{from_agent}"
        );
        let profile = owner.call("style.analyze", Value::Null).unwrap();
        assert_eq!(profile["graded_clips"], 1, "{profile}");
        assert_eq!(profile["motion_clips"], 0, "{profile}");
        assert!(approx(&profile["dominant_grade"]["gain"][0], 0.95), "{profile}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn srt_captions_import_export_render_and_ai_containment() {
        let dir = init_session("captions");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        // An SRT file inside the session directory.
        let srt_in = "1\n00:00:00,000 --> 00:00:01,000\nCAPTION ONE\n\n2\n00:00:02,000 --> 00:00:03,000\nSecond <i>cue</i>\n";
        fs::write(dir.join("captions-in.srt"), srt_in).unwrap();

        let base = owner.call("project.inspect", Value::Null).unwrap();
        let imported = owner
            .call(
                "captions.import",
                json!({
                    "path": "captions-in.srt",
                    "font_size": 72,
                    "color": "#ffdc28",
                    "base_revision": base["revision"]
                }),
            )
            .unwrap();
        assert_eq!(imported["status"], "committed", "{imported}");
        assert_eq!(imported["track_id"], "v2", "{imported}");
        assert_eq!(imported["cues"], 2, "{imported}");
        let status = owner.call("timeline.inspect", json!({ "playhead": 0 })).unwrap();
        let v2 = status["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v2")
            .unwrap();
        let clips = v2["clips"].as_array().unwrap();
        let caption_clips: Vec<&Value> = clips
            .iter()
            .filter(|c| c["id"].as_str().is_some_and(|id| id.starts_with("caption-clip-")))
            .collect();
        assert_eq!(caption_clips.len(), 2, "{v2}");
        assert_eq!(caption_clips[0]["start"], 0);
        assert_eq!(caption_clips[0]["duration"], 25);
        assert_eq!(caption_clips[1]["start"], 50);
        assert_eq!(caption_clips[1]["duration"], 25);
        let sources = status["sources"].as_array().unwrap();
        let cap1 = sources
            .iter()
            .find(|s| s["id"] == "caption-1")
            .expect("first caption source");
        assert_eq!(cap1["service"], "kdenlivetitle");
        assert_eq!(cap1["title"]["text"], "CAPTION ONE");
        assert_eq!(cap1["title"]["font_size"], 72);
        assert_eq!(cap1["title"]["color"], "#ffdc28");
        let cap2 = sources.iter().find(|s| s["id"] == "caption-2").unwrap();
        assert_eq!(cap2["title"]["text"], "Second cue");

        // Export: both cues written to SRT with the same text and timings.
        let exported = owner
            .call("captions.export", json!({ "out": "captions-out.srt" }))
            .unwrap();
        assert_eq!(exported["cues"], 2, "{exported}");
        let out_path = PathBuf::from(exported["output"].as_str().unwrap());
        let srt_out = fs::read_to_string(&out_path).unwrap();
        assert!(
            srt_out.contains("1\n00:00:00,000 --> 00:00:01,000\nCAPTION ONE\n"),
            "{srt_out}"
        );
        assert!(
            srt_out.contains("2\n00:00:02,000 --> 00:00:03,000\nSecond cue\n"),
            "{srt_out}"
        );

        // A second import on the same track refuses overlaps with the existing
        // caption clips instead of silently clobbering them.
        let overlap = owner
            .call(
                "captions.import",
                json!({ "path": "captions-in.srt", "track_id": "v2" }),
            )
            .unwrap_err();
        assert!(overlap.message.contains("overlaps clip"), "{}", overlap.message);
        // Export restricted to v1 (which only has media clips) writes an
        // empty SRT; restricted to v2 it writes the two caption cues.
        let v1_export = owner
            .call("captions.export", json!({ "out": "captions-v1.srt", "track_id": "v1" }))
            .unwrap();
        assert_eq!(v1_export["cues"], 0, "{v1_export}");
        assert_eq!(fs::read_to_string(dir.join("captions-v1.srt")).unwrap(), "");
        let v2_export = owner
            .call("captions.export", json!({ "out": "captions-v2.srt", "track_id": "v2" }))
            .unwrap();
        assert_eq!(v2_export["cues"], 2, "{v2_export}");
        assert_eq!(fs::read_to_string(dir.join("captions-v2.srt")).unwrap(), srt_out);

        if melt_available() && ffmpeg_available() {
            let yellow = |path: &Path| png_has_color(path, |r, g, b| r > 200 && g > 170 && b < 110);
            let still = |frame: u32, name: &str| -> PathBuf {
                let out = owner
                    .call("preview.frame", json!({ "frame": frame, "out": format!("preview/{name}.png") }))
                    .unwrap();
                PathBuf::from(out["output"].as_str().unwrap())
            };
            let inside = still(5, "caption-cue1");
            assert!(yellow(&inside), "caption cue 1 did not render in {}", inside.display());
            let gap = still(35, "caption-gap");
            assert!(
                !yellow(&gap),
                "caption rendered in the gap between cues in {}",
                gap.display()
            );
            let inside2 = still(55, "caption-cue2");
            assert!(yellow(&inside2), "caption cue 2 did not render in {}", inside2.display());
        }

        // AI callers cannot read caption files outside the session directory.
        let outside = std::env::temp_dir().join(format!("widevideo-outside-{}.srt", std::process::id()));
        fs::write(&outside, srt_in).unwrap();
        let denied = agent
            .call("captions.import", json!({ "path": outside.display().to_string() }))
            .unwrap_err();
        assert!(denied.message.contains("access denied"), "{}", denied.message);
        let _ = fs::remove_file(&outside);
        // Inside the session directory an AI import is a normal controlled edit
        // (committed in co_edit because adding captions is not destructive).
        fs::write(dir.join("ai-captions.srt"), "00:00:04,000 --> 00:00:05,000\nAI cue\n").unwrap();
        let ai_import = agent
            .call(
                "captions.import",
                json!({ "path": "ai-captions.srt", "actor": "agent:test" }),
            )
            .unwrap();
        assert_eq!(ai_import["status"], "committed", "{ai_import}");
        let after = owner.call("timeline.inspect", json!({})).unwrap();
        assert!(after["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["title"]["text"] == "AI cue"));

        // Exporting outside the session dir is likewise denied for AI callers.
        let denied_export = agent
            .call("captions.export", json!({ "out": "../escape.srt" }))
            .unwrap_err();
        assert!(denied_export.message.contains("access denied"), "{}", denied_export.message);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn title_clip_split_and_trim_render_only_inside_their_boundaries() {
        let dir = init_session("title-split-trim");
        let host = Host::new(&dir).unwrap();
        let base = host.call("project.inspect", Value::Null).unwrap();
        let tx = json!({
            "label": "add title",
            "actor": "human",
            "base_revision": base["revision"],
            "operations": [
                {
                    "op": "add_source",
                    "source": {
                        "id": "title-1",
                        "service": "kdenlivetitle",
                        "resource": "",
                        "length": 50,
                        "title": { "text": "TRIM", "font_size": 160, "color": "#ffdc28" }
                    }
                },
                {
                    "op": "add_clip",
                    "track_id": "v2",
                    "clip": {
                        "id": "t1",
                        "source_id": "title-1",
                        "start": 0,
                        "duration": 50,
                        "source_in": 0,
                        "speed": 1.0
                    }
                }
            ]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");

        // Split the 50-frame title at frame 20.
        let model = host.call("timeline.inspect", json!({})).unwrap();
        let tx = json!({
            "label": "split title",
            "actor": "human",
            "base_revision": model["revision"],
            "operations": [{
                "op": "split_clip",
                "track_id": "v2",
                "clip_id": "t1",
                "at": 20,
                "new_clip_id": "t1-right"
            }]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        let model = host.call("timeline.inspect", json!({})).unwrap();
        let clips = model["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v2")
            .unwrap()["clips"]
            .as_array()
            .unwrap()
            .clone();
        let left = clips.iter().find(|c| c["id"] == "t1").unwrap();
        assert_eq!(left["start"], 0);
        assert_eq!(left["duration"], 20);
        assert_eq!(left["source_in"], 0);
        let right = clips.iter().find(|c| c["id"] == "t1-right").unwrap();
        assert_eq!(right["start"], 20);
        assert_eq!(right["duration"], 30);
        assert_eq!(right["source_in"], 20);

        let can_render = melt_available() && ffmpeg_available();
        let yellow = |path: &Path| png_has_color(path, |r, g, b| r > 200 && g > 170 && b < 110);
        let still = |frame: u32, name: &str| -> PathBuf {
            let out = host
                .call("preview.frame", json!({ "frame": frame, "out": format!("preview/{name}.png") }))
                .unwrap();
            PathBuf::from(out["output"].as_str().unwrap())
        };
        if can_render {
            // After the split both halves still render the title: left half
            // at frame 5, right half (source_in 20) at frames 25 and 48.
            for (frame, name) in [(5, "split-left"), (25, "split-right-a"), (48, "split-right-b")] {
                let png = still(frame, name);
                assert_eq!(png_dimensions(&png), (960, 540));
                assert!(yellow(&png), "frame {frame} lost the split title in {}", png.display());
            }
        }

        // Trim the right half to start at frame 30 and keep 20 frames
        // (source_in 30) and trim the left half to 10 frames: a gap appears
        // at frames 10..30.
        let model = host.call("timeline.inspect", json!({})).unwrap();
        let tx = json!({
            "label": "trim title halves",
            "actor": "human",
            "base_revision": model["revision"],
            "operations": [
                {
                    "op": "trim_clip",
                    "track_id": "v2",
                    "clip_id": "t1",
                    "start": 0,
                    "duration": 10,
                    "source_in": 0
                },
                {
                    "op": "trim_clip",
                    "track_id": "v2",
                    "clip_id": "t1-right",
                    "start": 30,
                    "duration": 20,
                    "source_in": 30
                }
            ]
        });
        let applied = host.call("edit.apply", json!({ "transaction": tx })).unwrap();
        assert_eq!(applied["status"], "committed", "{applied}");
        let model = host.call("timeline.inspect", json!({})).unwrap();
        let clips = model["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v2")
            .unwrap()["clips"]
            .as_array()
            .unwrap()
            .clone();
        let left = clips.iter().find(|c| c["id"] == "t1").unwrap();
        assert_eq!(left["duration"], 10);
        let right = clips.iter().find(|c| c["id"] == "t1-right").unwrap();
        assert_eq!(right["start"], 30);
        assert_eq!(right["duration"], 20);
        assert_eq!(right["source_in"], 30);
        if can_render {
            let inside_left = still(5, "trim-left-in");
            assert!(yellow(&inside_left), "trimmed left half does not render");
            // Frames in the trimmed-away gap must not show the title.
            for (frame, name) in [(15, "trim-gap-a"), (25, "trim-gap-b")] {
                let png = still(frame, name);
                assert!(
                    !yellow(&png),
                    "frame {frame} is outside the trimmed title but still shows it in {}",
                    png.display()
                );
            }
            let inside_right = still(35, "trim-right-in");
            assert!(yellow(&inside_right), "trimmed right half does not render");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_templates_list_and_capture_the_session_layout() {
        let dir = init_session("project-templates");
        let owner = Host::new(&dir).unwrap();
        let agent = Host::with_caller(&dir, ai_caller()).unwrap();

        let listed = owner.call("project.templates", Value::Null).unwrap();
        let templates = listed["templates"].as_array().unwrap();
        let ids: Vec<&str> = templates.iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"vertical-1080p30"), "{ids:?}");
        assert!(ids.contains(&"cinematic-4k24"), "{ids:?}");
        assert!(ids.contains(&"podcast-1080p30"), "{ids:?}");
        let vertical = templates
            .iter()
            .find(|t| t["id"] == "vertical-1080p30")
            .unwrap();
        assert_eq!(vertical["profile"]["width"], 1080);
        assert_eq!(vertical["profile"]["height"], 1920);
        assert_eq!(vertical["profile"]["frame_rate"]["num"], 30);
        assert_eq!(vertical["render_preset"], "mp4_h264_web");
        assert_eq!(vertical["tracks"].as_array().unwrap().len(), 4);

        // Capture the av fixture's setup: 1920x1080 25 fps, a1/a2/v1/v2.
        let captured = owner
            .call(
                "project.template.capture",
                json!({ "id": "my-cut", "name": "My Cut", "description": "from av" }),
            )
            .unwrap();
        let template = &captured["template"];
        assert_eq!(template["id"], "my-cut");
        assert_eq!(template["name"], "My Cut");
        assert_eq!(template["description"], "from av");
        assert_eq!(template["profile"]["width"], 1920);
        assert_eq!(template["profile"]["frame_rate"]["num"], 25);
        let tracks = template["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 4);
        assert_eq!(tracks[0]["kind"], "audio");
        assert_eq!(tracks[0]["name"], "Audio 1");
        assert_eq!(tracks[2]["kind"], "video");
        assert_eq!(tracks[2]["name"], "Video 1");

        // Read-only: revision and journal are untouched; an AI caller with
        // Observe scope can list and capture too.
        assert_eq!(owner.call("project.inspect", Value::Null).unwrap()["revision"], 0);
        let observed = agent.call("project.templates", json!({})).unwrap();
        assert!(observed["templates"].as_array().unwrap().len() >= 5);
        let captured_again = agent
            .call("project.template.capture", json!({ "id": "agent-copy" }))
            .unwrap();
        assert_eq!(captured_again["template"]["name"], "agent-copy");
        assert_eq!(owner.call("project.inspect", Value::Null).unwrap()["revision"], 0);

        // Refusals: missing or malformed id.
        let err = owner.call("project.template.capture", json!({})).unwrap_err();
        assert!(err.message.contains("'id' is required"), "{}", err.message);
        let err = owner
            .call("project.template.capture", json!({ "id": "has space" }))
            .unwrap_err();
        assert!(err.message.contains("ASCII letters"), "{}", err.message);
        let _ = fs::remove_dir_all(&dir);
    }}
