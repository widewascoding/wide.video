//! MCP (Model Context Protocol) stdio adapter.
//!
//! Reads newline-delimited JSON-RPC 2.0 messages from stdin and writes
//! responses to stdout. Tools stay compact and delegate to [`crate::rpc::Host`],
//! the same dispatcher used by the loopback IPC server:
//!
//! - `project_inspect`, `timeline_inspect`, `events_list`, `provenance_list`,
//!   `approval_list` (read-only)
//! - `edit_propose` (dry run), `edit_apply`, `edit_undo`, `edit_redo`
//! - `render_start` (synchronous), `render_draft`, `preview_contact_sheet`
//! - `media_probe`, `media_peaks`, `media_analyze`, `media_thumbnail`
//!
//! The adapter acts as an AI caller (`Caller::mcp()`): it can observe, edit,
//! render and export inside the session directory, but not approve its own
//! requests or change the session mode or tokens.
//!
//! Nothing else is ever written to stdout, so the stream stays valid MCP.

use crate::control::Caller;
use crate::error::HostError;
use crate::rpc::{parse_error, Host, RpcError};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::Path;

/// Protocol versions this adapter can speak; the newest is preferred when the
/// client asks for something unknown.
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

const TRANSACTION_HELP: &str = "A transaction is a JSON object {\"label\": string, \"actor\": string, \"base_revision\"?: integer, \"operations\": [Operation], \"metadata\"?: object, \"idempotency_key\"?: string}. Operations run in order and the whole batch is atomic (all or none), so several clips can be edited together. Each Operation is tagged by \"op\": \
split_clip {track_id, clip_id, at, new_clip_id}; \
move_clip {from_track, clip_id, to_track, start}; \
move_clips {moves: [{from_track, clip_id, to_track, start}]} (atomic group move for multi-selection: every clip is lifted from its source track, placed at its new track and start, and then checked for overlap against the other moved clips and the clips that stay; an empty list, a clip listed twice, a missing/locked track or any overlap rejects the whole batch; the inverse is the same batch with each clip's old track and start); \
trim_clip {track_id, clip_id, start, duration, source_in}; \
ripple_trim_clip {track_id, clip_id, start, duration, source_in} (like trim_clip, then clips starting at or after the clip's old end shift by the change in its end frame; negative closes the gap, positive opens one); \
set_clip_speed {track_id, clip_id, speed} (0.01..=20, backed by a bin source; duration and source_in rescale so the same source content stays in the clip, stored as an MLT timewarp producer; a longer result that would overlap a neighbour is rejected); \
set_clip_speed_ramp {track_id, clip_id, points: [{at, speed}]} (2..=32 points along the clip's source content, first at 0, at strictly increasing in 0..1, speed 0.01..=20; replaces the clip with one gapless constant-speed segment per point covering the same source content; first segment keeps the clip id, later ones get \"{clip}-ramp2\", \"{clip}-ramp3\", ... each with its own timewarp producer; undo restores the single clip); \
jl_cut {track_id, outgoing_clip_id, incoming_clip_id, frames} (rolls an audio cut point between two adjacent clips on an audio track: positive frames = J-cut so incoming audio leads the picture, negative = L-cut so outgoing audio trails it; clips must meet at the cut and source handles are checked); \
set_clip_grade {track_id, clip_id, grade: {lift: [r,g,b], gamma: [r,g,b], gain: [r,g,b]}} (video clip lift/gamma/gain colour grade: lift -1..=1, gamma 0.1..=5, gain 0..=5; stored as the clip's grade-lgg lift_gamma_gain effect, updated in place, and a neutral grade removes it); \
set_clip_motion {track_id, clip_id, motion: {zoom, center_x, center_y}} (video clip zoom/position transform: zoom 0.05..=10, centers 0..=1 as a fraction of the output frame where the scaled picture's centre lands; stored as the clip's motion-qtblend qtblend effect with a percentage rect, and neutral zoom 1 at 0.5/0.5 removes it); \
set_clip_lut {track_id, clip_id, path} (video clip 3D LUT through avfilter.lut3d: path to a .cube, .3dl, .dat or .m3d file stored as the clip's grade-lut effect; an empty path clears the LUT; caller must supply an existing absolute file path); \
add_clip {track_id, clip: {id, source_id|resource, start, duration, source_in, speed: 1.0, effects: [], label?, color?}}; \
insert_clip {track_id, clip} (Kdenlive Insert at clip.start: clips at or after that frame shift right by clip.duration; a clip spanning the point is split and its right half gets id \"{old_id}-split-{frame}\"); \
overwrite_clip {track_id, clip} (Kdenlive Overwrite over [start, start+duration): overlapping clips are trimmed, removed when fully covered, or split around the range with a \"{old_id}-split-{frame}\" right half); \
remove_clip {track_id, clip_id}; \
lift_clip {track_id, clip_id} (delete leaving a gap; same result as remove_clip); \
extract_clip {track_id, clip_id} (Kdenlive Extract: delete and close the gap, shifting clips that start at or after the removed clip's end left by its duration; other tracks untouched); \
replace_clip {track_id, clip}; \
duplicate_clip {track_id, clip_id, new_clip_id, to_track?, start?} (copy clip and effects with fresh effect ids; default start is the original end on the same track, or the original start on another track); \
add_track {track}; \
remove_track {track_id}; \
reorder_track {track_id, to_index} (move track within the track list); \
set_track_state {track_id, muted?, hidden?, locked?} (at least one flag; clips on a locked track reject edits until unlocked; persisted as Kdenlive hide / kdenlive:locked_track); \
set_track_mix {track_id, gain_db?, pan?} (audio track mixer; at least one flag; gain -60..=24 dB, pan -1..=1 with 0 centre; omitted values default, resetting both to 0 dB/centre removes the entry; stored in Kdenlive internal volume/panner filters); \
add_effect {track_id, clip_id?, effect} (effect: {id, service, params?: object, keyframe_param?, keyframes?: [{frame, value, interpolation?}], disabled?: bool, in_range?: {start, duration}}; clip_id omitted attaches a track effect); \
update_effect {track_id, clip_id?, effect} (same shape, replaces the effect with the same id: params, keyframes, disabled, range); \
remove_effect {track_id, clip_id?, effect_id}; \
add_transition {transition: {id, service, from_track?, to_track, params?: object, disabled?: bool}} (timeline composition; from_track omitted means background track 0); \
remove_transition {transition_id}; \
restore_transition {index, transition}; \
add_marker {marker: {id, frame, text, duration?: frames (range marker when > 0), category?: name, color?: \"#rrggbb\"}}; \
update_marker {marker} (same shape, replaces by id; move/edit a marker); \
remove_marker {marker_id}; \
set_zone {zone: {start, duration} | null}; \
add_source {source: {id, service, resource, length?, caption?, hash?, extra?: object}} (import a media file into the project bin; use media_probe first to get duration/length_frames; service is usually \"avformat-novalidate\"); \
remove_source {source_id} (remove a bin source; rejected while any clip references it). \
Markers are timeline markers stored in Kdenlive's sequence guides list (pos/comment/type/duration): one per frame, sorted by frame; category names map to Kdenlive guide categories (project_inspect lists them as marker_categories with their colors), unknown names create a category, and a color alone picks/creates a category with that color. \
All positions are integer timeline frames; track/clip ids come from project_inspect or timeline_inspect. Always pass base_revision so stale edits are rejected. Optionally pass idempotency_key (unique per logical edit): retrying the same key with the same payload returns the recorded commit (idempotent_replay: true) instead of failing or applying twice.";

pub fn serve_stdio(session_dir: &Path) -> Result<(), HostError> {
    let host = Host::with_caller(session_dir, Caller::mcp())?;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|err| HostError::io("failed to read stdin", err))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(err) => {
                writeln!(out, "{}", parse_error(format!("parse error: {err}")))
                    .map_err(|e| HostError::io("failed to write stdout", e))?;
                out.flush()
                    .map_err(|e| HostError::io("failed to flush stdout", e))?;
                continue;
            }
        };
        if let Some(response) = handle_message(&host, &request) {
            let text = serde_json::to_string(&response)
                .map_err(|err| HostError::Session(format!("failed to serialise MCP response: {err}")))?;
            writeln!(out, "{text}").map_err(|e| HostError::io("failed to write stdout", e))?;
            out.flush()
                .map_err(|e| HostError::io("failed to flush stdout", e))?;
        }
    }
    Ok(())
}

/// Handle one MCP JSON-RPC message. Returns `None` for notifications.
pub fn handle_message(host: &Host, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return id.map(|id| rpc_error(id, -32600, "invalid request: missing 'method'"));
    };
    // Notifications (no id) never get a response.
    let Some(id) = id else {
        return None;
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result: Result<Value, RpcError> = match method {
        "initialize" => Ok(initialize_result(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => call_tool(host, &params),
        other => Err(RpcError::method_not_found(other)),
    };
    Some(match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err(err) => rpc_error(id, err.code, err.message),
    })
}

fn rpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() }
    })
}

fn initialize_result(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);
    let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL_VERSION
    };
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "wide.video",
            "title": "wide.video",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": "wide.video hosts a Kdenlive-compatible edit session. Inspect with project_inspect / timeline_inspect, dry-run with edit_propose, commit with edit_apply (always pass base_revision), undo/redo with edit_undo / edit_redo, and render with render_start, render_draft or preview_contact_sheet. Probe media with media_probe, get waveform peaks with media_peaks and silence/scene analysis with media_analyze (pass source_id from project_inspect or a path inside the session/project directory); media_thumbnail writes a still PNG. You act as an AI client: depending on session mode (suggest_only, co_edit, autonomous) edits may come back as status pending_approval for a human to approve; never try to bypass that. Poll events_list and provenance_list to follow session activity. Everything is frame-accurate and every edit is journaled."
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "project_inspect",
            "description": "Inspect the session project: revision, undo/redo depth, profile, duration in frames, zone, bin sources (media available for add_clip) and tracks with clip ids, frame positions and source ids.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "title": "Inspect project", "readOnlyHint": true }
        },
        {
            "name": "timeline_inspect",
            "description": "Inspect the current timeline: tracks and clips with exact frame positions plus duration, zone, revision and snap_points (clip edges, markers, zone and optional playhead; core-owned so GUI and agents snap alike). Optional params narrow the snap query: playhead (adds the playhead as a snap target), track_id (clip edges from that track only), exclude_clip_id (drop the dragged clip's edges), near + tolerance (also return nearest_snap within tolerance frames). Use before proposing edits to get clip ids and base_revision.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "playhead": { "type": "integer", "minimum": 0, "description": "Playhead frame to include as a snap point" },
                    "track_id": { "type": "string", "description": "Only include clip edges from this track" },
                    "exclude_clip_id": { "type": "string", "description": "Exclude this clip's edges (the clip being dragged)" },
                    "near": { "type": "integer", "description": "Frame to snap; also returns nearest_snap" },
                    "tolerance": { "type": "integer", "minimum": 0, "description": "Max distance in frames for nearest_snap" }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Inspect timeline", "readOnlyHint": true }
        },
        {
            "name": "edit_propose",
            "description": format!("Dry-run a transaction without changing the project or journal. Returns valid (bool), error (if invalid) and the inverse operations that would undo it. {}", TRANSACTION_HELP),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "transaction": { "type": "object", "description": "Transaction object: label, actor, base_revision, operations, metadata" }
                },
                "required": ["transaction"]
            },
            "annotations": { "title": "Propose edit", "readOnlyHint": true }
        },
        {
            "name": "edit_apply",
            "description": format!("Apply a transaction atomically and append it to the history journal. All operations succeed or none do; stale base_revision and invalid operations are rejected without side effects. Pass idempotency_key to make retries safe: re-sending the same key with the same payload returns the recorded entry with idempotent_replay true and does not append again; reusing a key for a different payload is an error. Returns the journal entry and undo/redo depth. {}", TRANSACTION_HELP),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "transaction": { "type": "object", "description": "Transaction object: label, actor, base_revision, operations, metadata" }
                },
                "required": ["transaction"]
            },
            "annotations": { "title": "Apply edit" }
        },
        {
            "name": "edit_undo",
            "description": "Undo the most recent undoable edit by appending an undo entry to the journal. Fails cleanly when there is nothing to undo. Blocked for AI callers in suggest_only mode.",
            "inputSchema": {
                "type": "object",
                "properties": { "actor": { "type": "string", "description": "Who is undoing (defaults to mcp)" } },
                "additionalProperties": false
            },
            "annotations": { "title": "Undo last edit" }
        },
        {
            "name": "edit_redo",
            "description": "Redo the most recently undone edit by appending a redo entry to the journal. Fails cleanly when there is nothing to redo. Blocked for AI callers in suggest_only mode.",
            "inputSchema": {
                "type": "object",
                "properties": { "actor": { "type": "string", "description": "Who is redoing (defaults to mcp)" } },
                "additionalProperties": false
            },
            "annotations": { "title": "Redo edit" }
        },
        {
            "name": "approval_list",
            "description": "List approval requests (pending, committed, rejected) with their reason, requested_by, action and decision details. AI clients can see pending requests but cannot approve or reject them.",
            "inputSchema": {
                "type": "object",
                "properties": { "status": { "type": "string", "enum": ["pending", "committed", "rejected"] } },
                "additionalProperties": false
            },
            "annotations": { "title": "List approvals", "readOnlyHint": true }
        },
        {
            "name": "events_list",
            "description": "Read the durable session event log (project.changed, approval.*, render.*, session.mode_changed, token.*). Pass since (exclusive sequence number) and optional kinds to poll incrementally; the response returns events, next_since and latest_seq. events_subscribe-style polling: start at 0, keep the cursor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since": { "type": "integer", "minimum": 0, "default": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 100 },
                    "kinds": { "type": "array", "items": { "type": "string" } }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Read events", "readOnlyHint": true }
        },
        {
            "name": "provenance_list",
            "description": "Query journal provenance: every entry with actor, origin (human/ai), transaction_id, approval_id/approved_by and metadata. Filter by actor, origin, approval_id or transaction_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "actor": { "type": "string" },
                    "origin": { "type": "string", "enum": ["human", "ai"] },
                    "approval_id": { "type": "string" },
                    "transaction_id": { "type": "string" }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Query provenance", "readOnlyHint": true }
        },
        {
            "name": "render_start",
            "description": "Render a frame range [start, start+frames) of the current session project through Kdenlive's melt to an H.264/AAC MP4 and return metadata (frames, duration, bytes, codec details). Synchronous: returns when the render finishes. Relative 'out' paths resolve against the session directory; AI clients may only write inside it. Overwriting an existing export returns status pending_approval unless the session is in autonomous mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "out": { "type": "string", "description": "Output .mp4 path" },
                    "start": { "type": "integer", "minimum": 0, "default": 0 },
                    "frames": { "type": "integer", "minimum": 1, "default": 25 },
                    "preset": { "type": "string", "default": "ultrafast" },
                    "crf": { "type": "integer", "minimum": 0, "maximum": 51, "default": 28 },
                    "no_audio": { "type": "boolean", "default": false }
                },
                "required": ["out"],
                "additionalProperties": false
            },
            "annotations": { "title": "Render range" }
        },
        {
            "name": "render_draft",
            "description": "Fast low-resolution draft render for previewing edits: renders through Kdenlive's melt with a temporary downscaled profile (default half the project width, capped at 75 frames from 'start') to an MP4. Omit 'out' to write into <session>/drafts/. Overwriting an existing file returns status pending_approval outside autonomous mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "out": { "type": "string", "description": "Output .mp4 path (optional; defaults to a unique file under <session>/drafts/)" },
                    "start": { "type": "integer", "minimum": 0, "default": 0 },
                    "frames": { "type": "integer", "minimum": 1, "description": "Default: up to 75 frames from start" },
                    "width": { "type": "integer", "minimum": 2, "maximum": 8192, "description": "Draft width (default: half project width, rounded to even)" },
                    "height": { "type": "integer", "minimum": 2, "maximum": 8192, "description": "Draft height (default: aspect-matched from width)" },
                    "crf": { "type": "integer", "minimum": 0, "maximum": 51, "default": 32 },
                    "no_audio": { "type": "boolean", "default": true }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Render draft" }
        },
        {
            "name": "preview_contact_sheet",
            "description": "Render a PNG contact sheet of project frames: each frame is rendered by Kdenlive's melt at tile size and tiled with FFmpeg. Pass explicit frames ([0, 12, 24]) or let count (default 6) sample evenly over [start, end). Columns default to ceil(sqrt(frames)); tile_width defaults to 320 with aspect-matched height. Omit 'out' to write into <session>/contact-sheets/.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "frames": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "maxItems": 64 },
                    "count": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "start": { "type": "integer", "minimum": 0 },
                    "end": { "type": "integer", "minimum": 1 },
                    "columns": { "type": "integer", "minimum": 1, "maximum": 16 },
                    "tile_width": { "type": "integer", "minimum": 16, "maximum": 1920, "default": 320 },
                    "tile_height": { "type": "integer", "minimum": 16, "maximum": 1080 },
                    "out": { "type": "string" }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Render contact sheet" }
        },
        {
            "name": "media_probe",
            "description": "Probe a media file with FFprobe: format, duration, size, bitrate, video stream (codec, size, fps, frames) and audio stream details, plus length_frames at the project frame rate. Pass source_id (a bin source id from project_inspect) or path (a file inside the session or project directory).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_id": { "type": "string", "description": "Bin source id to probe" },
                    "path": { "type": "string", "description": "Media file path (session/project directory for AI callers)" }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Probe media", "readOnlyHint": true }
        },
        {
            "name": "media_peaks",
            "description": "Extract waveform peak amplitudes (0..1, mono, 8 kHz decode) for a media file's first audio stream, reduced to 'buckets' values (default 200). Use for drawing waveforms or finding loud/quiet regions. Pass source_id or path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_id": { "type": "string" },
                    "path": { "type": "string" },
                    "buckets": { "type": "integer", "minimum": 1, "maximum": 4000, "default": 200 }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Waveform peaks", "readOnlyHint": true }
        },
        {
            "name": "media_analyze",
            "description": "Analyze a media file: FFprobe summary plus silent intervals (FFmpeg silencedetect; empty for silent-less audio or absent audio) and scene cuts above a threshold (FFmpeg scene score; absent for audio-only files). Pass source_id or path. Tune silence_db (negative dB, default -40), silence_min_s (default 0.5) and scene_threshold (0..1, default 0.3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_id": { "type": "string" },
                    "path": { "type": "string" },
                    "silence_db": { "type": "number", "maximum": 0, "default": -40 },
                    "silence_min_s": { "type": "number", "exclusiveMinimum": 0, "default": 0.5 },
                    "scene_threshold": { "type": "number", "minimum": 0, "maximum": 1, "default": 0.3 }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Analyze media", "readOnlyHint": true }
        },
        {
            "name": "style_analyze",
            "description": "Measure the edit style of a timeline as a StyleProfile for copying a reference's look and pacing: shots and shot lengths, cut frames and cuts per minute, average/median/min/max shot length, rhythm (fast/medium/slow), transitions, effects, speed changes, colour-graded clips and their look summary, 3D LUTs, motion clips, titles/captions and their text style (text section: counts, on-screen seconds, first/last frames, dominant #rrggbb colour and font size, distinct colours/sizes and up to 8 sample strings), markers and audio mix, plus summary tags. Read-only. Without 'reference' the current session is analysed; pass 'reference' as a .kdenlive file path or a session directory (reads its working.kdenlive or base.kdenlive) to analyse another project; AI callers may only read references inside the session directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reference": { "type": "string", "description": "Optional .kdenlive file or session directory to analyse instead of the session" }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Analyze edit style", "readOnlyHint": true }
        },
        {
            "name": "style_templates",
            "description": "List the built-in style templates (name, label, description, pacing rhythm, average shot seconds, lift/gamma/gain grade, zoom/position motion, tags). Read-only.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "title": "List style templates", "readOnlyHint": true }
        },
        {
            "name": "style_apply",
            "description": "Apply a style template's look (lift/gamma/gain grade and zoom/position motion) to the session's video clips as one transaction through the normal edit path. Pass 'template' (a built-in name from style_templates) or 'reference' (.kdenlive file or session directory to derive the template from; AI callers may only read inside the session directory), not both. Optional 'track_id' limits it to one video track, 'dry_run' returns the operations without editing, 'label' names the journal entry. Clips that already match are skipped; audio tracks are never touched; pacing is not re-cut.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "template": { "type": "string" },
                    "reference": { "type": "string" },
                    "track_id": { "type": "string" },
                    "dry_run": { "type": "boolean" },
                    "label": { "type": "string" }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Apply style template" }
        },
        {
            "name": "style_recut",
            "description": "Auto re-cut the session's own footage to a reference's or template's pacing as one transaction through the normal edit path: lays the bin's media sources end to end on a new or empty video track, cutting shots to the reference's shot rhythm (or the template's average shot length), and applies the reference's dominant grade and motion to each new clip plus its transition services as track blends on the new track (from the video track below it, or the background) unless 'look' is false. Pass 'template' (a built-in name from style_templates) or 'reference' (.kdenlive file or session directory; AI callers may only read inside the session directory), not both. Optional 'track_id' picks an empty unlocked video track (default: first empty video track, else a new track is added), 'dry_run' returns the planned operations without editing, 'label' names the journal entry. Existing clips are never touched; the re-cut refuses a track that already has clips.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "template": { "type": "string" },
                    "reference": { "type": "string" },
                    "track_id": { "type": "string" },
                    "look": { "type": "boolean" },
                    "dry_run": { "type": "boolean" },
                    "label": { "type": "string" }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Auto re-cut to pacing" }
        },
        {
            "name": "project_templates",
            "description": "List the built-in project templates (project presets): id, name, description, profile (resolution and frame rate), track layout (kind, name, height) and recommended render preset. Read-only. Project templates are for starting a new empty session (CLI: widevideo session new <dir> --template NAME); they are not style templates.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "title": "List project templates", "readOnlyHint": true }
        },
        {
            "name": "project_template_capture",
            "description": "Capture the session project's setup (profile and track layout, without clips, media or markers) as a reusable ProjectTemplate object. Read-only; no session changes. 'id' is required (ASCII letters, digits, '-' and '_'); optional 'name' defaults to the id and 'description' documents it. Save the returned template as a JSON preset file and pass it to 'widevideo session new --template-file FILE'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "description": { "type": "string" }
                },
                "required": ["id"],
                "additionalProperties": false
            },
            "annotations": { "title": "Capture project template", "readOnlyHint": true }
        },
        {
            "name": "media_thumbnail",
            "description": "Extract one still PNG from a media file at at_s seconds, scaled to max_width (default 160, aspect preserved). Omit 'out' to write into <session>/thumbs/. Pass source_id or path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_id": { "type": "string" },
                    "path": { "type": "string" },
                    "out": { "type": "string" },
                    "at_s": { "type": "number", "minimum": 0, "default": 0 },
                    "max_width": { "type": "integer", "minimum": 16, "maximum": 3840, "default": 160 }
                },
                "additionalProperties": false
            },
            "annotations": { "title": "Media thumbnail" }
        }
    ])
}

fn call_tool(host: &Host, params: &Value) -> Result<Value, RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("tools/call requires 'name'"))?;
    let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err(RpcError::invalid_params("'arguments' must be a JSON object"));
    }
    let result = match name {
        "project_inspect" => host.call("project.inspect", json!({})),
        "timeline_inspect" => host.call("timeline.inspect", arguments.clone()),
        "edit_propose" => host.call(
            "edit.propose",
            json!({ "transaction": arguments.get("transaction").cloned().unwrap_or(Value::Null) }),
        ),
        "edit_apply" => host.call(
            "edit.apply",
            json!({ "transaction": arguments.get("transaction").cloned().unwrap_or(Value::Null) }),
        ),
        "edit_undo" => host.call(
            "edit.undo",
            json!({ "actor": arguments.get("actor").and_then(Value::as_str).unwrap_or("mcp") }),
        ),
        "edit_redo" => host.call(
            "edit.redo",
            json!({ "actor": arguments.get("actor").and_then(Value::as_str).unwrap_or("mcp") }),
        ),
        "approval_list" => host.call("approval.list", arguments),
        "events_list" => host.call("events.list", arguments),
        "provenance_list" => host.call("provenance.list", arguments),
        "render_start" => host.call("render.start", arguments),
        "render_draft" => host.call("render.draft", arguments),
        "preview_contact_sheet" => host.call("preview.contact_sheet", arguments),
        "media_probe" => host.call("media.probe", arguments),
        "media_peaks" => host.call("media.peaks", arguments),
        "media_analyze" => host.call("media.analyze", arguments),
        "media_thumbnail" => host.call("media.thumbnail", arguments),
        "style_analyze" => host.call("style.analyze", arguments),
        "style_templates" => host.call("style.templates", arguments),
        "style_apply" => host.call("style.apply", arguments),
        "style_recut" => host.call("style.recut", arguments),
        "project_templates" => host.call("project.templates", json!({})),
        "project_template_capture" => host.call("project.template.capture", arguments),
        other => {
            return Err(RpcError::invalid_params(format!("unknown tool '{other}'")));
        }
    };
    Ok(match result {
        Ok(value) => tool_ok(value),
        Err(err) => tool_error(format!("{} (code {})", err.message, err.code)),
    })
}

fn tool_ok(value: Value) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": value,
        "isError": false
    })
}

fn tool_error(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Session;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn init_session(tag: &str) -> (PathBuf, Host) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join("av.kdenlive");
        let dir = std::env::temp_dir().join(format!("widevideo-mcp-test-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Session::init(&project, &dir).unwrap();
        let host = Host::new(&dir).unwrap();
        (dir, host)
    }

    fn call_tool_value(host: &Host, id: u64, name: &str, arguments: Value) -> Value {
        let response = handle_message(
            host,
            &json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
        )
        .unwrap();
        assert_eq!(response["id"], id);
        response["result"].clone()
    }

    #[test]
    fn initialize_and_list_tools() {
        let (dir, host) = init_session("init");
        let response = handle_message(
            &host,
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }
            }),
        )
        .unwrap();
        assert_eq!(response["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(response["result"]["serverInfo"]["name"], "wide.video");
        assert!(response["result"]["capabilities"]["tools"].is_object());

        // Unknown protocol version falls back to the default.
        let fallback = handle_message(
            &host,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": { "protocolVersion": "9999-01-01" } }),
        )
        .unwrap();
        assert_eq!(fallback["result"]["protocolVersion"], DEFAULT_PROTOCOL_VERSION);

        // initialized notification gets no response.
        assert!(handle_message(
            &host,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
        )
        .is_none());

        let list = handle_message(&host, &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })).unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "project_inspect",
                "timeline_inspect",
                "edit_propose",
                "edit_apply",
                "edit_undo",
                "edit_redo",
                "approval_list",
                "events_list",
                "provenance_list",
                "render_start",
                "render_draft",
                "preview_contact_sheet",
                "media_probe",
                "media_peaks",
                "media_analyze",
                "style_analyze",
                "style_templates",
                "style_apply",
                "style_recut",
                "project_templates",
                "project_template_capture",
                "media_thumbnail"
            ]
        );
        for tool in list["result"]["tools"].as_array().unwrap() {
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
        }

        let project_templates = call_tool_value(&host, 900, "project_templates", json!({}));
        assert!(
            project_templates["structuredContent"]["templates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == "vertical-1080p30"),
            "{project_templates}"
        );
        let captured = call_tool_value(
            &host,
            901,
            "project_template_capture",
            json!({ "id": "mcp-cut", "name": "MCP Cut" }),
        );
        assert_eq!(captured["structuredContent"]["template"]["id"], "mcp-cut", "{captured}");
        assert_eq!(
            captured["structuredContent"]["template"]["tracks"]
                .as_array()
                .unwrap()
                .len(),
            4,
            "{captured}"
        );
        let bad_capture = call_tool_value(&host, 902, "project_template_capture", json!({}));
        assert_eq!(bad_capture["isError"], true, "{bad_capture}");
        assert!(
            bad_capture["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("'id' is required"),
            "{bad_capture}"
        );

        let missing = handle_message(&host, &json!({ "jsonrpc": "2.0", "id": 4, "method": "nope" })).unwrap();
        assert_eq!(missing["error"]["code"], -32601);

        let unknown_tool = handle_message(
            &host,
            &json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "bogus", "arguments": {} } }),
        )
        .unwrap();
        assert_eq!(unknown_tool["error"]["code"], -32602);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tool_flow_propose_apply_undo_and_errors() {
        let (dir, host) = init_session("flow");

        let inspect = call_tool_value(&host, 1, "project_inspect", json!({}));
        assert_eq!(inspect["isError"], false);
        let status = &inspect["structuredContent"];
        assert_eq!(status["revision"], 0);
        assert_eq!(status["tracks"][2]["clips"][0]["id"], "c2-2");
        assert_eq!(status["tracks"][2]["clips"][0]["duration"], 500);

        let tx = json!({
            "label": "split at 100",
            "actor": "agent",
            "base_revision": 0,
            "operations": [
                { "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }
            ]
        });

        let proposed = call_tool_value(&host, 2, "edit_propose", json!({ "transaction": tx }));
        assert_eq!(proposed["isError"], false, "{proposed}");
        assert_eq!(proposed["structuredContent"]["valid"], true);

        // Malformed transaction is a tool error, not a protocol error.
        let malformed = call_tool_value(&host, 3, "edit_apply", json!({ "transaction": { "label": "x" } }));
        assert_eq!(malformed["isError"], true);
        assert!(malformed["content"][0]["text"].as_str().unwrap().contains("invalid transaction"));

        let applied = call_tool_value(&host, 4, "edit_apply", json!({ "transaction": tx }));
        assert_eq!(applied["isError"], false, "{applied}");
        assert_eq!(applied["structuredContent"]["entry"]["applied_revision"], 1);

        // Stale base_revision is rejected as a tool error and changes nothing.
        let stale = call_tool_value(&host, 5, "edit_apply", json!({ "transaction": tx }));
        assert_eq!(stale["isError"], true);
        assert!(stale["content"][0]["text"].as_str().unwrap().contains("revision conflict"));

        let timeline = call_tool_value(&host, 6, "timeline_inspect", json!({}));
        assert_eq!(timeline["structuredContent"]["revision"], 1);
        assert_eq!(timeline["structuredContent"]["tracks"][2]["clips"].as_array().unwrap().len(), 2);

        let undone = call_tool_value(&host, 7, "edit_undo", json!({ "actor": "human" }));
        assert_eq!(undone["isError"], false, "{undone}");
        assert_eq!(undone["structuredContent"]["entry"]["kind"], "undo");
        assert_eq!(undone["structuredContent"]["undo_depth"], 0);

        let nothing = call_tool_value(&host, 8, "edit_undo", json!({}));
        assert_eq!(nothing["isError"], true);
        assert!(nothing["content"][0]["text"].as_str().unwrap().contains("nothing to undo"));

        let after = call_tool_value(&host, 9, "project_inspect", json!({}));
        assert_eq!(after["structuredContent"]["revision"], 2);
        assert_eq!(after["structuredContent"]["tracks"][2]["clips"].as_array().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn style_analyze_tool_measures_the_session() {
        let (dir, host) = init_session("style");
        let profile = call_tool_value(&host, 1, "style_analyze", json!({}));
        assert_eq!(profile["isError"], false, "{profile}");
        let body = &profile["structuredContent"];
        assert_eq!(body["source"], "session", "{body}");
        assert_eq!(body["shots"], 1);
        assert_eq!(body["duration_frames"], 500);
        assert_eq!(body["rhythm"], "slow");
        assert_eq!(body["tags"], json!(["slow-cut"]));
        // The text section is always present, even with no titles/captions.
        assert_eq!(body["text"]["title_clips"], 0, "{body}");
        assert_eq!(body["text"]["caption_clips"], 0, "{body}");
        assert_eq!(body["text"]["samples"], json!([]), "{body}");
        assert_eq!(body["text"]["dominant_color"], Value::Null, "{body}");

        // A reference path outside the session is refused for AI tool callers.
        // (The MCP host here is the owner, so use a plainly missing file to
        // check clean tool errors.)
        let missing = call_tool_value(
            &host,
            2,
            "style_analyze",
            json!({ "reference": "missing.kdenlive" }),
        );
        assert_eq!(missing["isError"], true, "{missing}");
        assert!(missing["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("cannot read reference project"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn style_template_tools_list_and_apply() {
        let (dir, host) = init_session("styleapply");
        let listed = call_tool_value(&host, 1, "style_templates", json!({}));
        assert_eq!(listed["isError"], false, "{listed}");
        let templates = listed["structuredContent"]["templates"].as_array().unwrap();
        assert_eq!(templates.len(), 4, "{listed}");
        assert_eq!(templates[0]["name"], "social-fast");

        // Dry run reports the operations without editing.
        let dry = call_tool_value(
            &host,
            2,
            "style_apply",
            json!({ "template": "social-fast", "track_id": "v1", "dry_run": true }),
        );
        assert_eq!(dry["isError"], false, "{dry}");
        assert_eq!(dry["structuredContent"]["applied"], false, "{dry}");
        assert_eq!(dry["structuredContent"]["operation_count"], 2, "{dry}");
        assert_eq!(
            dry["structuredContent"]["operations"][0]["op"],
            "set_clip_grade"
        );

        // Apply writes both effects; the timeline reflects them.
        let applied = call_tool_value(
            &host,
            3,
            "style_apply",
            json!({ "template": "social-fast", "track_id": "v1" }),
        );
        assert_eq!(applied["isError"], false, "{applied}");
        assert_eq!(applied["structuredContent"]["applied"], true, "{applied}");
        assert_eq!(
            applied["structuredContent"]["outcome"]["status"],
            "committed",
            "{applied}"
        );
        let timeline = host.call("timeline.inspect", json!({})).unwrap();
        let v1 = timeline["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "v1")
            .unwrap();
        let clip = v1["clips"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "c2-2")
            .unwrap();
        let effect_ids: Vec<&str> = clip["effects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|fx| fx["id"].as_str())
            .collect();
        assert!(effect_ids.contains(&"grade-lgg"), "{effect_ids:?}");
        assert!(effect_ids.contains(&"motion-qtblend"), "{effect_ids:?}");

        // Errors surface as tool errors: unknown template, missing source.
        let bad = call_tool_value(&host, 4, "style_apply", json!({ "template": "nope" }));
        assert_eq!(bad["isError"], true, "{bad}");
        assert!(bad["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown style template"));
        let empty = call_tool_value(&host, 5, "style_apply", json!({}));
        assert_eq!(empty["isError"], true, "{empty}");
        // Re-cut needs real footage in the bin; the generator-only av fixture
        // surfaces that as a tool error rather than editing anything.
        let recut = call_tool_value(
            &host,
            6,
            "style_recut",
            json!({ "template": "social-fast", "dry_run": true }),
        );
        assert_eq!(recut["isError"], true, "{recut}");
        assert!(recut["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("no video sources"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn media_tools_import_and_analyze() {
        use crate::media::resolve_tool;
        let ffmpeg = resolve_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
        if !ffmpeg.exists() {
            eprintln!("skipping mcp media test: no ffmpeg binary found");
            return;
        }
        let (dir, host) = init_session("media");
        let clip = dir.join("tone.mp4");
        let status = std::process::Command::new(&ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "color=red:s=80x60:d=1"])
            .args(["-f", "lavfi", "-i", "sine=f=440:d=1"])
            .args(["-shortest", "-c:v", "libx264", "-preset", "ultrafast"])
            .arg(&clip)
            .output()
            .unwrap()
            .status;
        assert!(status.success());

        // Probe before import (path inside the session dir), then import.
        let probe = call_tool_value(&host, 1, "media_probe", json!({ "path": "tone.mp4" }));
        assert_eq!(probe["isError"], false, "{probe}");
        assert_eq!(probe["structuredContent"]["length_frames"], 25);
        let tx = json!({
            "label": "import tone", "actor": "agent", "base_revision": 0,
            "operations": [{ "op": "add_source", "source": {
                "id": "s-tone", "service": "avformat-novalidate", "resource": "tone.mp4",
                "length": 25, "caption": "Tone"
            }}]
        });
        let applied = call_tool_value(&host, 2, "edit_apply", json!({ "transaction": tx }));
        assert_eq!(applied["isError"], false, "{applied}");
        assert_eq!(applied["structuredContent"]["entry"]["inverse_ops"][0]["op"], "remove_source");

        let inspect = call_tool_value(&host, 3, "project_inspect", json!({}));
        assert_eq!(inspect["structuredContent"]["sources"][3]["id"], "s-tone");

        let peaks = call_tool_value(&host, 4, "media_peaks", json!({ "source_id": "s-tone", "buckets": 5 }));
        assert_eq!(peaks["isError"], false, "{peaks}");
        assert_eq!(peaks["structuredContent"]["peaks"].as_array().unwrap().len(), 5);
        assert!(peaks["structuredContent"]["peak"].as_f64().unwrap() > 0.05);

        let analysis = call_tool_value(&host, 5, "media_analyze", json!({ "source_id": "s-tone" }));
        assert_eq!(analysis["isError"], false, "{analysis}");
        assert!(analysis["structuredContent"]["silence"].is_object());
        assert!(analysis["structuredContent"]["scenes"].is_object());

        let thumb = call_tool_value(
            &host,
            6,
            "media_thumbnail",
            json!({ "source_id": "s-tone", "at_s": 0.2, "max_width": 40 }),
        );
        assert_eq!(thumb["isError"], false, "{thumb}");
        assert!(Path::new(thumb["structuredContent"]["output"].as_str().unwrap()).exists());

        // Tool errors surface as isError for bad requests.
        let bad = call_tool_value(&host, 7, "media_probe", json!({ "source_id": "s2" }));
        assert_eq!(bad["isError"], true);
        assert!(bad["content"][0]["text"].as_str().unwrap().contains("generator"));

        let _ = fs::remove_dir_all(&dir);
    }
}
