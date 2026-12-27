use clap::{Parser, Subcommand};
use widevideo_core::{
    lookup_motion_preset, lookup_preset, nearest_snap, parse_keyframe_string, snap_points,
    validate_lut_path, validate_speed_ramp, Clip, ColorGrade, Effect, Frame, FrameRate, Keyframe,
    Marker, Motion, Operation, ParamValue, Proposal, SnapQuery, Source, SpeedRampPoint, TimeRange,
    Title, Transaction, Transition, DEFAULT_TITLE_COLOR, DEFAULT_TITLE_FONT_SIZE,
};
use widevideo_host::{
    handle_json_rpc, CommitResult, Discovery, EntryKind, Host, IpcServer, SaveResult, Session,
    SessionStatus,
};
use widevideo_project::{
    canonicalize, inspect_kdenlive, roundtrip, KdenliveInspection,
};
use serde::Serialize;
use serde_json::{json, Value};
use similar::TextDiff;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[derive(Parser, Debug)]
#[command(
    name = "widevideo",
    version,
    about = "wide.video: Kdenlive-compatible hybrid video editor toolkit"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Inspect a .kdenlive project (profile, tracks, clips, services).
    Inspect {
        file: PathBuf,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check project XML structure and report warnings.
    Validate {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Parse and reserialise a project, proving semantic XML equality.
    Roundtrip {
        input: PathBuf,
        output: PathBuf,
    },
    /// Compare the canonical XML of two Kdenlive projects.
    XmlDiff { left: PathBuf, right: PathBuf },
    /// Render a project range through MLT (`melt`) as an oracle or draft.
    Render {
        project: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, default_value_t = 0)]
        start: i64,
        /// Number of frames to render (the render range is [start, start+frames)).
        #[arg(long, default_value_t = 25)]
        frames: i64,
        #[arg(long, default_value = "ultrafast")]
        preset: String,
        #[arg(long, default_value_t = 28)]
        crf: u32,
        /// Path to melt.exe. Defaults to WIDEVIDEO_MELT, bundled media/bin, the installed Kdenlive build, or PATH.
        #[arg(long)]
        melt: Option<PathBuf>,
        /// Path to ffprobe.exe. Defaults to WIDEVIDEO_FFPROBE, sibling of melt, or PATH.
        #[arg(long)]
        ffprobe: Option<PathBuf>,
        #[arg(long)]
        no_audio: bool,
        #[arg(long)]
        json: bool,
    },
    /// Compare a reference render and a candidate render (metadata + video PSNR).
    Compare {
        reference: PathBuf,
        candidate: PathBuf,
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
        #[arg(long)]
        ffprobe: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Create and inspect edit sessions (base snapshot + journal + working copy).
    Session {
        #[command(subcommand)]
        command: SessionCommands,
    },
    /// Edit a session through the transactional engine (every step is journaled).
    Edit {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Actor recorded in the history journal (default: cli, or the transaction's actor).
        #[arg(long, global = true)]
        actor: Option<String>,
        /// Emit machine-readable JSON.
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        command: EditCommands,
    },
    /// Serve a session over local IPC (newline-delimited JSON-RPC 2.0 on 127.0.0.1 with token handshake).
    Serve {
        session: PathBuf,
        /// Loopback port (0 picks a free port).
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// Call one JSON-RPC method in-process against a session (same dispatcher as IPC/MCP).
    Rpc {
        session: PathBuf,
        /// Method name, e.g. project.inspect, timeline.inspect, edit.propose, edit.apply, edit.undo, edit.redo, history.list, render.start.
        method: String,
        /// JSON object with params (inline or @path/to/file.json).
        #[arg(long)]
        params: Option<String>,
    },
    /// Call one JSON-RPC method on a running `widevideo serve` endpoint (reads <session>/server.json).
    IpcCall {
        session: PathBuf,
        method: String,
        #[arg(long)]
        params: Option<String>,
        #[arg(long, default_value_t = 600)]
        timeout_secs: u64,
    },
    /// Run the MCP (Model Context Protocol) stdio adapter for a session.
    Mcp { session: PathBuf },
    /// Measure host latency on a session: status, timeline inspect, edit commit/undo,
    /// preview still (melt) and a playback chunk. Read-only unless the edit probe commits
    /// one 1-frame trim and immediately undoes it.
    Perf {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Timeline frame used for the preview still and playback probes.
        #[arg(long, default_value_t = 0)]
        frame: i64,
        /// Preview still width in pixels (32..=1920).
        #[arg(long, default_value_t = 640)]
        width: u32,
        /// Frames rendered by the playback-chunk probe.
        #[arg(long, default_value_t = 12)]
        frames: i64,
        /// Skip the melt-backed preview still and playback-chunk probes.
        #[arg(long)]
        skip_render: bool,
        #[arg(long)]
        json: bool,
    },
    /// Probe media files and inspect waveforms, silence and scene cuts.
    Media {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        command: MediaCommands,
    },
    /// Manage the persistent render queue (presets, enqueue, worker, cancel).
    Queue {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        #[command(subcommand)]
        command: QueueCommands,
    },
    /// Export title clips as SubRip (.srt) captions or import an .srt file as title clips.
    Captions {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        command: CaptionsCommands,
    },
    /// Export the session timeline as a CMX3600 EDL cut list.
    Edl {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Output .edl path (default: timeline.edl inside the session).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Override the TITLE header (default: project name).
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Import a CMX3600 EDL cut list into the session timeline as one edit transaction.
    EdlImport {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// EDL file to import (a relative path resolves against the session directory).
        file: PathBuf,
        /// Transaction label (default: import EDL).
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Export the session timeline as a Final Cut Pro XML (FCPXML 1.10) library document.
    Fcpxml {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Output .fcpxml path (default: timeline.fcpxml inside the session).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Override the event/project name (default: project name).
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Import a Final Cut Pro XML (FCPXML 1.10) library document into the session timeline as one edit transaction.
    FcpxmlImport {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// FCPXML file to import (a relative path resolves against the session directory).
        file: PathBuf,
        /// Transaction label (default: import FCPXML).
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Export the session timeline as an AAF (Advanced Authoring Format) Edit Protocol file.
    Aaf {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Output .aaf path (default: timeline.aaf inside the session).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Override the composition/project name (default: project name).
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Import an AAF file into the session timeline as one edit transaction.
    AafImport {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// AAF file to import (a relative path resolves against the session directory).
        file: PathBuf,
        /// Transaction label (default: import AAF).
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Analyse the edit style of this session's timeline, or of a reference
    /// .kdenlive project / session directory (pacing, cuts, transitions, speed
    /// changes, grades, LUTs, motion, titles, audio mix). Read-only.
    Style {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Analyse this reference project (.kdenlive file or session dir) instead of the session.
        #[arg(long)]
        reference: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Style templates: list the built-in looks or apply a template's grade
    /// and zoom/position to the session's video clips.
    Template {
        #[command(subcommand)]
        command: TemplateCommands,
    },
    /// Auto re-cut the session's own footage to a reference's or template's
    /// pacing: lay the bin's media sources end to end on a new or empty video
    /// track in shots that follow the reference rhythm, optionally with its look.
    Recut {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Built-in template name whose pacing (and look) to copy.
        #[arg(long)]
        template: Option<String>,
        /// Reference project (.kdenlive file or session dir) whose pacing (and look) to copy.
        #[arg(long)]
        reference: Option<PathBuf>,
        /// Target video track (default: the first empty unlocked video track, else a new one).
        #[arg(long)]
        track: Option<String>,
        /// Re-cut pacing only; do not copy the reference's grade, motion or transitions.
        #[arg(long)]
        no_look: bool,
        /// Show what would change without editing the session.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Reusable project templates: list built-ins or save a session's project setup as a preset file.
    ProjectTemplate {
        #[command(subcommand)]
        command: ProjectTemplateCommands,
    },
}

#[derive(Subcommand, Debug)]
enum ProjectTemplateCommands {
    /// List the built-in project templates (profile, tracks, recommended render preset).
    List {
        #[arg(long)]
        json: bool,
    },
    /// Capture a session's profile and track layout as a reusable template JSON file.
    Save {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Template id (ASCII letters, digits, '-' and '_').
        #[arg(long)]
        id: String,
        /// Display name (default: the id).
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// Output .json file (default: project-template-<id>.json inside the session).
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum TemplateCommands {
    /// List the built-in style templates.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Apply a style template's grade and motion to the session's video clips.
    Apply {
        /// Session directory created by `widevideo session init`.
        session: PathBuf,
        /// Built-in template name (see `widevideo template list`).
        #[arg(long)]
        template: Option<String>,
        /// Derive the template from a reference .kdenlive file or session directory.
        #[arg(long)]
        reference: Option<PathBuf>,
        /// Apply only to this video track.
        #[arg(long)]
        track: Option<String>,
        /// Show what would change without editing the session.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum CaptionsCommands {
    /// Write title clips as a SubRip (.srt) caption file.
    Export {
        /// Output .srt path (a relative path resolves against the current
        /// directory; default: captions.srt inside the session).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Only export title clips on this video track.
        #[arg(long)]
        track: Option<String>,
    },
    /// Import a SubRip (.srt) file as title clips on a video track.
    Import {
        /// Input .srt file (a relative path resolves against the current directory).
        file: PathBuf,
        /// Target video track (default: the topmost video track).
        #[arg(long)]
        track: Option<String>,
        /// Caption font size in pixels (4-512).
        #[arg(long, default_value_t = 48)]
        size: u32,
        /// Caption colour as #rrggbb.
        #[arg(long, default_value = "#ffffff")]
        color: String,
        /// Base revision for optimistic concurrency (AI callers require one).
        #[arg(long)]
        base_revision: Option<u64>,
    },
}

#[derive(Subcommand, Debug)]
enum QueueCommands {
    /// List queue jobs and counts.
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List built-in export presets.
    Presets {
        #[arg(long)]
        json: bool,
    },
    /// Add a render job to the queue.
    Add {
        /// Output file (MP4) or numbered pattern (PNG sequence, e.g. frame-%05d.png).
        #[arg(long)]
        out: PathBuf,
        /// Built-in preset id (`widevideo queue <session> presets`).
        #[arg(long)]
        preset_id: Option<String>,
        /// "mp4" or "png_sequence"; overrides the preset format.
        #[arg(long)]
        format: Option<String>,
        #[arg(long, default_value_t = 0)]
        start: i64,
        /// Number of frames to render (defaults to the rest of the project).
        #[arg(long)]
        frames: Option<i64>,
        /// x264 CRF 0..51; overrides the preset.
        #[arg(long)]
        crf: Option<u32>,
        /// x264 speed preset (ultrafast..veryslow); overrides the preset.
        #[arg(long)]
        preset: Option<String>,
        #[arg(long)]
        no_audio: bool,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show the queue and its running job's progress (or one job by id).
    Status {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Render queued jobs one at a time until the queue is empty (worker mode).
    Run {
        #[arg(long)]
        json: bool,
    },
    /// Cancel a queued job, or request cancellation of a running job.
    Cancel {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum MediaCommands {
    /// FFprobe metadata for a bin source or file, plus length at project fps.
    Probe {
        /// Bin source id (from `session status` / `project.inspect`).
        #[arg(long)]
        source: Option<String>,
        /// Media file path instead of a bin source.
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Waveform peak buckets (0..1) from the first audio stream.
    Peaks {
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 200)]
        buckets: usize,
    },
    /// Probe + silence intervals + scene cuts in one pass.
    Analyze {
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = -40.0)]
        silence_db: f64,
        #[arg(long, default_value_t = 0.5)]
        silence_min_s: f64,
        #[arg(long, default_value_t = 0.3)]
        scene_threshold: f64,
    },
    /// Extract one still PNG (into the session `thumbs/` directory by default).
    Thumbnail {
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 0.0)]
        at_s: f64,
        #[arg(long, default_value_t = 160)]
        max_width: u32,
    },
    /// Measure colour scopes (histogram, luma waveform, vectorscope) on one
    /// rendered project frame.
    Scopes {
        /// Timeline frame to analyse (0-based).
        #[arg(long, default_value_t = 0)]
        frame: i64,
        /// Analysis frame width in pixels (64-1920); height follows the project aspect.
        #[arg(long, default_value_t = 480)]
        width: u32,
    },
    /// Build (or reuse) an editing proxy for a bin source.
    Proxy {
        /// Bin source id (from `session status` / `project.inspect`).
        #[arg(long)]
        source: String,
        /// Proxy height in pixels (auto: 540p for 1080p+ media, 480p above 540 lines).
        #[arg(long)]
        height: Option<u32>,
        /// Rebuild even when a matching proxy already exists.
        #[arg(long)]
        force: bool,
    },
    /// Show proxy state for every bin source (or build all missing/stale
    /// proxies with --build).
    Proxies {
        /// Build proxies for every candidate source that is missing or stale
        /// (and every candidate with --force), in one pass.
        #[arg(long)]
        build: bool,
        /// Proxy height in pixels for every built proxy (default: automatic).
        #[arg(long)]
        height: Option<u32>,
        /// Rebuild even when a matching fresh proxy already exists.
        #[arg(long)]
        force: bool,
    },
    /// Delete the editing proxy for a bin source (originals are never touched).
    ProxyDelete {
        /// Bin source id (from `session status` / `project.inspect`).
        #[arg(long)]
        source: String,
    },
}

#[derive(Subcommand, Debug)]
enum SessionCommands {
    /// Start a session from a .kdenlive project.
    Init {
        project: PathBuf,
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Start an empty session from a project template (built-in name or a preset file).
    New {
        dir: PathBuf,
        /// Built-in template id (see `widevideo project-template list`).
        #[arg(long)]
        template: Option<String>,
        /// Template preset .json file (one template or a list).
        #[arg(long)]
        template_file: Option<PathBuf>,
        /// Project name (default: the template name).
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show revision, undo/redo depth, tracks and clips.
    Status {
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// List the append-only history journal.
    History {
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Materialise the current project and atomically write it to a .kdenlive file.
    Save {
        dir: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Repair a session after an unclean shutdown (torn journal tail, stale temp files, stale working copy).
    Recover {
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Write an autosave snapshot of the current project into the session (no-op when unchanged).
    Autosave {
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// List archived backups and autosaves kept in the session's backups folder.
    Backups {
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Reopen an archived backup or recovered autosave as a new session copy.
    RestoreBackup {
        dir: PathBuf,
        /// Backup file name as listed by `session backups`, e.g. autosave-rev-3.kdenlive.
        #[arg(long)]
        name: String,
        /// Directory for the restored session copy (must not exist yet).
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Collect the session and its media into one portable .widearchive file.
    Archive {
        dir: PathBuf,
        /// Output archive file path (e.g. project.widearchive).
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Restore a portable .widearchive file as a new session copy.
    RestoreArchive {
        archive: PathBuf,
        /// Directory for the restored session (must not exist or be empty).
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Show the exclusive session lock state (enforced, held, holder pid/role).
    Lock {
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Show or set the permission mode for AI clients (suggest_only, co_edit, autonomous).
    Mode {
        dir: PathBuf,
        /// New mode; omit to show the current mode.
        #[arg(long)]
        set: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show or set session policy (prompt metadata logging; off by default).
    Policy {
        dir: PathBuf,
        /// "on" or "off"; omit to show the current policy.
        #[arg(long)]
        prompt_logging: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List approval requests (pending by default when --status is given).
    Approvals {
        dir: PathBuf,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Approve a pending request and execute it (transaction or render overwrite).
    Approve {
        dir: PathBuf,
        id: String,
        #[arg(long, default_value = "owner")]
        actor: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Reject a pending approval request.
    Reject {
        dir: PathBuf,
        id: String,
        #[arg(long, default_value = "owner")]
        actor: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Read the durable session event log from a sequence cursor.
    Events {
        dir: PathBuf,
        #[arg(long, default_value_t = 0)]
        since: u64,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        /// Only return events of this kind (repeatable).
        #[arg(long = "kind")]
        kinds: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Query journal provenance (actor, origin, approval or transaction id).
    Provenance {
        dir: PathBuf,
        #[arg(long)]
        actor: Option<String>,
        #[arg(long)]
        origin: Option<String>,
        #[arg(long)]
        approval: Option<String>,
        #[arg(long)]
        transaction: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Create a scoped token for an IPC client (observe, edit, render, export, admin).
    TokenCreate {
        dir: PathBuf,
        #[arg(long)]
        actor: String,
        /// Comma-separated scopes, e.g. observe,edit.
        #[arg(long, value_delimiter = ',')]
        scopes: Vec<String>,
        /// "ai" or "human"; default inferred from the actor name.
        #[arg(long)]
        origin: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List scoped tokens (secrets are never shown).
    Tokens {
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Revoke a scoped token by id.
    TokenRevoke {
        dir: PathBuf,
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum EditCommands {
    /// Split a clip at a frame strictly inside it; the right piece gets a new id.
    Split {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long)]
        at: i64,
        /// Id for the right-hand piece.
        #[arg(long)]
        new_id: String,
        /// Transaction label recorded in the journal.
        #[arg(long)]
        label: Option<String>,
    },
    /// Move a clip to another track and/or start frame.
    Move {
        #[arg(long)]
        clip: String,
        /// Track the clip is currently on.
        #[arg(long)]
        track: String,
        #[arg(long)]
        to_track: String,
        #[arg(long)]
        start: i64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Change a clip's start, duration and/or source in-point (omitted flags keep current values).
    Trim {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long)]
        start: Option<i64>,
        #[arg(long)]
        duration: Option<i64>,
        #[arg(long)]
        source_in: Option<i64>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Add a clip to a track from a bin source (`--source`) or direct resource (`--resource`).
    AddClip {
        #[arg(long)]
        track: String,
        #[arg(long)]
        id: String,
        /// Bin source id, e.g. `s2`.
        #[arg(long)]
        source: Option<String>,
        /// Direct timeline resource, e.g. `mlt:producer2`.
        #[arg(long)]
        resource: Option<String>,
        #[arg(long, default_value_t = 0)]
        start: i64,
        #[arg(long)]
        duration: i64,
        #[arg(long, default_value_t = 0)]
        source_in: i64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Remove a clip from a track.
    RemoveClip {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Delete a clip leaving a gap (same result as remove-clip).
    Lift {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Delete a clip and close the gap, rippling later clips on the same track left.
    Extract {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Trim a clip, then shift later clips on the same track by the change in its end frame.
    RippleTrim {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long)]
        start: Option<i64>,
        #[arg(long)]
        duration: Option<i64>,
        #[arg(long)]
        source_in: Option<i64>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Roll an audio cut point between two adjacent clips: positive frames make
    /// a J-cut (incoming audio leads the picture), negative an L-cut (outgoing
    /// audio trails the picture).
    JlCut {
        #[arg(long)]
        track: String,
        #[arg(long)]
        outgoing: String,
        #[arg(long)]
        incoming: String,
        #[arg(long, allow_hyphen_values = true)]
        frames: i64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Change a clip's playback speed (0.01..=20); duration and source in-point
    /// rescale so the same source content stays in the clip.
    SetSpeed {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long, allow_hyphen_values = true)]
        speed: f64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Replace a source-backed clip with a stepped speed ramp: comma-separated
    /// `at:speed` points along the clip's source content (first at 0, e.g.
    /// `0:0.5,0.5:2`). Each point becomes a gapless constant-speed segment.
    SetSpeedRamp {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        /// Ramp points as `at:speed` fractions of the clip's source content,
        /// e.g. 0:0.5,0.5:2 (first point must be at 0).
        #[arg(long)]
        points: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Set a video clip's lift/gamma/gain colour grade, or reset it with a
    /// neutral grade. Use --preset or RGB triples such as --lift 0.02,0.01,0.
    Grade {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        /// Named preset: neutral, warm, cool, teal-orange, film-fade, high-contrast.
        #[arg(long)]
        preset: Option<String>,
        /// Lift R,G,B (or one value for all channels); default 0,0,0.
        #[arg(long, default_value = "0,0,0", allow_hyphen_values = true)]
        lift: String,
        /// Gamma R,G,B (or one value for all channels); default 1,1,1.
        #[arg(long, default_value = "1,1,1", allow_hyphen_values = true)]
        gamma: String,
        /// Gain R,G,B (or one value for all channels); default 1,1,1.
        #[arg(long, default_value = "1,1,1", allow_hyphen_values = true)]
        gain: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Set a video clip's zoom/position motion, or reset it with --preset
    /// neutral. Zoom 1 fits the frame; center_x/center_y place the centre of
    /// the scaled picture in the output (0.5,0.5 is centred).
    Motion {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        /// Named preset: neutral, zoom-in, punch-in, zoom-out, left, right, top, bottom.
        #[arg(long)]
        preset: Option<String>,
        #[arg(long, default_value_t = 1.0, allow_hyphen_values = true)]
        zoom: f64,
        #[arg(long, default_value_t = 0.5, allow_hyphen_values = true)]
        center_x: f64,
        #[arg(long, default_value_t = 0.5, allow_hyphen_values = true)]
        center_y: f64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Apply a 3D LUT file (.cube, .3dl, .dat or .m3d) to a video clip, or
    /// clear it with --clear. The path is stored as an absolute path.
    Lut {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        /// LUT file to apply.
        #[arg(long)]
        file: Option<String>,
        /// Remove the clip's LUT.
        #[arg(long)]
        clear: bool,
        #[arg(long)]
        label: Option<String>,
    },
    /// Insert a clip at its start frame, shifting later clips (and splitting a straddler) right.
    Insert {
        #[arg(long)]
        track: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        resource: Option<String>,
        #[arg(long, default_value_t = 0)]
        start: i64,
        #[arg(long)]
        duration: i64,
        #[arg(long, default_value_t = 0)]
        source_in: i64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Overwrite [start, start+duration) on a track, trimming/removing/splitting what is covered.
    Overwrite {
        #[arg(long)]
        track: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        resource: Option<String>,
        #[arg(long, default_value_t = 0)]
        start: i64,
        #[arg(long)]
        duration: i64,
        #[arg(long, default_value_t = 0)]
        source_in: i64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Copy a clip (and its effects) with a new id; defaults to the clip's end on the same track.
    Duplicate {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: String,
        #[arg(long)]
        new_id: String,
        /// Destination track (defaults to the same track).
        #[arg(long)]
        to_track: Option<String>,
        /// Start frame on the destination (defaults to the original end on the same track, or the original start on another track).
        #[arg(long)]
        start: Option<i64>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Move a track to a new position in the track list (0 is the first track).
    ReorderTrack {
        #[arg(long)]
        track: String,
        #[arg(long)]
        to_index: usize,
        #[arg(long)]
        label: Option<String>,
    },
    /// Mute, hide and/or lock a track (`--muted=false` etc. clears the flag).
    SetTrackState {
        #[arg(long)]
        track: String,
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true", require_equals = true)]
        muted: Option<bool>,
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true", require_equals = true)]
        hidden: Option<bool>,
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true", require_equals = true)]
        locked: Option<bool>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Set an audio track's mixer gain (dB, -60..=24) and/or pan (-1..=1,
    /// 0 = centre). Omitted flags keep their current value.
    SetTrackMix {
        #[arg(long)]
        track: String,
        #[arg(long, allow_hyphen_values = true)]
        gain_db: Option<f64>,
        #[arg(long, allow_hyphen_values = true)]
        pan: Option<f64>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Add a timeline transition (composition) between two tracks.
    AddTransition {
        #[arg(long)]
        id: String,
        #[arg(long)]
        service: String,
        /// Source track (omit for the background track 0).
        #[arg(long)]
        from_track: Option<String>,
        #[arg(long)]
        to_track: String,
        /// Service parameter as key=value (repeatable); numerics and booleans are typed.
        #[arg(long = "param", value_name = "KEY=VALUE")]
        params: Vec<String>,
        #[arg(long)]
        disabled: bool,
        #[arg(long)]
        label: Option<String>,
    },
    /// Change an existing transition's service, tracks, params or disabled
    /// flag (`--from-track none` clears the source track; `--param` values
    /// replace the parameter map unless `--clear-params` is used alone).
    UpdateTransition {
        #[arg(long)]
        id: String,
        #[arg(long)]
        service: Option<String>,
        /// Source track, or `none` to use the background track 0.
        #[arg(long)]
        from_track: Option<String>,
        #[arg(long)]
        to_track: Option<String>,
        /// Replacement parameter as key=value (repeatable).
        #[arg(long = "param", value_name = "KEY=VALUE")]
        params: Vec<String>,
        /// Remove every parameter (does not combine with `--param`).
        #[arg(long)]
        clear_params: bool,
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true", require_equals = true)]
        disabled: Option<bool>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Remove a timeline transition by id.
    RemoveTransition {
        #[arg(long)]
        id: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Add a user effect to a clip (`--clip`) or to a track (omit `--clip`).
    AddEffect {
        #[arg(long)]
        track: String,
        /// Clip id; omit to attach the effect to the track itself.
        #[arg(long)]
        clip: Option<String>,
        #[arg(long)]
        id: String,
        /// Effect asset/service id, e.g. `brightness`.
        #[arg(long)]
        service: String,
        /// Static parameter as key=value (repeatable); numerics and booleans are typed.
        #[arg(long = "param", value_name = "KEY=VALUE")]
        params: Vec<String>,
        /// Parameter animated by `--keyframes`, e.g. `level`.
        #[arg(long)]
        keyframe_param: Option<String>,
        /// Keyframes as `frame=value[marker]` or `frame[marker]=value` entries separated by `;` (markers: `!` discrete, `~` smooth; e.g. `0=1;10~=2`). Use `none` for no animation.
        #[arg(long, value_name = "FRAMES")]
        keyframes: Option<String>,
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true", require_equals = true)]
        disabled: Option<bool>,
        /// Active range in owner-relative frames as START:END (end exclusive).
        #[arg(long, value_name = "START:END")]
        range: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Change a user effect (omitted flags keep current values).
    UpdateEffect {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: Option<String>,
        #[arg(long)]
        id: String,
        /// Replace all static parameters with these key=value pairs.
        #[arg(long = "param", value_name = "KEY=VALUE")]
        params: Vec<String>,
        #[arg(long)]
        keyframe_param: Option<String>,
        /// Replace keyframes (`frame=value[marker];...`), or `none` to stop animating.
        #[arg(long, value_name = "FRAMES")]
        keyframes: Option<String>,
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true", require_equals = true)]
        disabled: Option<bool>,
        /// Active range `START:END` (end exclusive), or `none` for the whole owner.
        #[arg(long, value_name = "START:END|none")]
        range: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Remove a user effect from a clip or track.
    RemoveEffect {
        #[arg(long)]
        track: String,
        #[arg(long)]
        clip: Option<String>,
        #[arg(long)]
        id: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// List snap points (clip edges, markers, zone, optional playhead) without editing.
    Snap {
        #[arg(long)]
        playhead: Option<i64>,
        #[arg(long)]
        track: Option<String>,
        #[arg(long)]
        exclude_clip: Option<String>,
        #[arg(long)]
        near: Option<i64>,
        #[arg(long)]
        tolerance: Option<i64>,
    },
    /// Add a timeline marker (stored in Kdenlive's sequence guides list; one per frame).
    AddMarker {
        #[arg(long)]
        id: String,
        #[arg(long)]
        frame: i64,
        #[arg(long, default_value = "")]
        text: String,
        /// Range length in frames (0 or omitted makes a point marker).
        #[arg(long)]
        duration: Option<i64>,
        /// Category name; unknown names create a new category. Defaults to the first category.
        #[arg(long)]
        category: Option<String>,
        /// Category colour such as #f39c1f; reuses or creates a matching category.
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Change a timeline marker (omitted flags keep current values).
    UpdateMarker {
        #[arg(long)]
        id: String,
        #[arg(long)]
        frame: Option<i64>,
        #[arg(long)]
        text: Option<String>,
        /// Range length in frames; 0 turns a range marker into a point marker.
        #[arg(long)]
        duration: Option<i64>,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Remove a timeline marker.
    RemoveMarker {
        #[arg(long)]
        id: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Add a native title clip (kdenlivetitle with embedded title document) at
    /// a frame on a video track, in one transaction with its bin source.
    AddTitle {
        /// Source id for the title in the bin.
        #[arg(long)]
        id: String,
        #[arg(long)]
        track: String,
        #[arg(long, default_value_t = 0)]
        frame: i64,
        #[arg(long)]
        text: String,
        #[arg(long, default_value_t = DEFAULT_TITLE_FONT_SIZE)]
        size: u32,
        #[arg(long, default_value = DEFAULT_TITLE_COLOR)]
        color: String,
        /// Clip length in frames on the timeline.
        #[arg(long, default_value_t = 75)]
        duration: i64,
        /// Timeline clip id (defaults to `<id>-clip`).
        #[arg(long)]
        clip_id: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Change the text, font size or foreground colour of a native title.
    /// Omitted flags keep the current value.
    UpdateTitle {
        /// Source id of the title.
        #[arg(long)]
        id: String,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        size: Option<u32>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Import a media file into the project bin.
    AddSource {
        #[arg(long)]
        id: String,
        /// MLT resource (file path, usually absolute or relative to the project).
        #[arg(long)]
        resource: String,
        /// MLT producer service (default avformat-novalidate; use avformat for seekable media).
        #[arg(long, default_value = "avformat-novalidate")]
        service: String,
        /// Source length in frames (from `widevideo media probe`).
        #[arg(long)]
        length: Option<i64>,
        #[arg(long)]
        caption: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Remove a bin source (rejected while a clip still uses it).
    RemoveSource {
        #[arg(long)]
        id: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Undo the most recent undoable step.
    Undo,
    /// Redo the most recently undone step.
    Redo,
    /// Apply a transaction JSON file (or stdin) atomically.
    Apply {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        stdin: bool,
    },
    /// Dry-run a transaction JSON file (or stdin) without changing anything.
    Propose {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        stdin: bool,
    },
}

fn main() -> ExitCode {
    // clap's derived builder for the full command tree needs more stack than
    // the 1 MB a Windows main thread gets in debug builds, so parse and run on
    // a worker thread with a roomy stack.
    std::thread::Builder::new()
        .name("widevideo".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(cli_main)
        .expect("spawn widevideo main thread")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

fn cli_main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Commands::Inspect { file, json } => cmd_inspect(&file, json),
        Commands::Validate { file, json } => cmd_validate(&file, json),
        Commands::Roundtrip { input, output } => cmd_roundtrip(&input, &output),
        Commands::XmlDiff { left, right } => cmd_xml_diff(&left, &right),
        Commands::Render {
            project,
            out,
            start,
            frames,
            preset,
            crf,
            melt,
            ffprobe,
            no_audio,
            json,
        } => cmd_render(
            &project, &out, start, frames, &preset, crf, melt, ffprobe, no_audio, json,
        ),
        Commands::Compare {
            reference,
            candidate,
            ffmpeg,
            ffprobe,
            json,
        } => cmd_compare(&reference, &candidate, ffmpeg, ffprobe, json),
        Commands::Session { command } => match command {
            SessionCommands::Init { project, dir, json } => cmd_session_init(&project, &dir, json),
            SessionCommands::New {
                dir,
                template,
                template_file,
                name,
                json,
            } => cmd_session_new(&dir, template, template_file, name, json),
            SessionCommands::Status { dir, json } => cmd_session_status(&dir, json),
            SessionCommands::History { dir, json } => cmd_session_history(&dir, json),
            SessionCommands::Save { dir, out, json } => cmd_session_save(&dir, &out, json),
            SessionCommands::Recover { dir, json } => {
                cmd_session_control(&dir, "session.recover", json!({}), json, |value| {
                    format!(
                        "recovered: {}  revision {}  journal {} entries  {}",
                        value["recovered"].as_bool().unwrap_or(false),
                        value["revision"],
                        value["journal_entries"],
                        value["detail"].as_str().unwrap_or("")
                    )
                })
            }
            SessionCommands::Autosave { dir, json } => {
                cmd_session_control(&dir, "session.autosave", json!({}), json, |value| {
                    format!(
                        "{}  revision {}  {} bytes  {}",
                        if value["written"].as_bool().unwrap_or(false) {
                            "autosaved"
                        } else {
                            "autosave unchanged"
                        },
                        value["revision"],
                        value["bytes"],
                        value["path"].as_str().unwrap_or("")
                    )
                })
            }
            SessionCommands::Backups { dir, json } => {
                cmd_session_control(&dir, "session.recovery", json!({}), json, |value| {
                    let backups: Vec<&str> = value["backups"]
                        .as_array()
                        .map(|list| list.iter().filter_map(|item| item.as_str()).collect())
                        .unwrap_or_default();
                    if backups.is_empty() {
                        "no archived backups".to_string()
                    } else {
                        backups.join("\n")
                    }
                })
            }
            SessionCommands::RestoreBackup { dir, name, out, json } => {
                cmd_session_control(
                    &dir,
                    "backup.restore",
                    json!({ "name": name, "out": out.display().to_string() }),
                    json,
                    |value| {
                        format!(
                            "reopened backup {} as {} (revision {})",
                            value["name"].as_str().unwrap_or("?"),
                            value["session"].as_str().unwrap_or("?"),
                            value["status"]["revision"]
                        )
                    },
                )
            }
            SessionCommands::Archive { dir, out, json } => cmd_session_control(
                &dir,
                "project.archive",
                json!({ "out": out.display().to_string() }),
                json,
                |value| {
                    format!(
                        "archived {} (revision {}, {} journal entries, {} media files, {} bytes) -> {}{}",
                        value["project"].as_str().unwrap_or("?"),
                        value["revision"],
                        value["journal_entries"],
                        value["media"],
                        value["bytes"],
                        value["archive"].as_str().unwrap_or("?"),
                        missing_media_suffix(value)
                    )
                },
            ),
            SessionCommands::RestoreArchive { archive, out, json } => {
                cmd_session_restore_archive(&archive, &out, json)
            }
            SessionCommands::Lock { dir, json } => {
                cmd_session_control(&dir, "session.lock", json!({}), json, |value| {
                    format!(
                        "lock: enforced={} held={} stale={} pid={} role={} since={}  {}",
                        value["enforced"].as_bool().unwrap_or(false),
                        value["held"].as_bool().unwrap_or(false),
                        value["stale"].as_bool().unwrap_or(false),
                        value["pid"].as_u64().map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
                        value["role"].as_str().unwrap_or("-"),
                        value["since"].as_u64().map(|s| s.to_string()).unwrap_or_else(|| "-".into()),
                        value["note"].as_str().unwrap_or("")
                    )
                })
            }
            SessionCommands::Mode { dir, set, json } => {
                let mut params = json!({});
                if let Some(mode) = set {
                    params["mode"] = json!(mode);
                }
                cmd_session_control(&dir, "session.mode", params, json, |value| {
                    format!(
                        "mode: {} (pending approvals: {})",
                        value["mode"].as_str().unwrap_or("?"),
                        value["pending_approvals"]
                    )
                })
            }
            SessionCommands::Policy { dir, prompt_logging, json } => {
                let mut params = json!({});
                if let Some(flag) = prompt_logging {
                    let enabled = match flag.trim().to_ascii_lowercase().as_str() {
                        "on" | "true" | "1" | "yes" => true,
                        "off" | "false" | "0" | "no" => false,
                        other => return Err(format!("invalid --prompt-logging value '{other}' (use on or off)")),
                    };
                    params["prompt_logging"] = json!(enabled);
                }
                cmd_session_control(&dir, "session.policy", params, json, |value| {
                    format!(
                        "prompt_logging: {}",
                        value["prompt_logging"].as_bool().unwrap_or(false)
                    )
                })
            }
            SessionCommands::Approvals { dir, status, json } => {
                let mut params = json!({});
                if let Some(status) = status {
                    params["status"] = json!(status);
                }
                cmd_session_control(&dir, "approval.list", params, json, |value| {
                    let list = value["approvals"].as_array().cloned().unwrap_or_default();
                    if list.is_empty() {
                        return "no approval requests".to_string();
                    }
                    list.iter()
                        .map(|item| {
                            format!(
                                "{}  {}  by {}  base rev {}  {}\n    {}",
                                item["id"].as_str().unwrap_or("?"),
                                item["status"].as_str().unwrap_or("?"),
                                item["requested_by"].as_str().unwrap_or("?"),
                                item["base_revision"],
                                item["reason"].as_str().unwrap_or(""),
                                item["action"]["kind"].as_str().unwrap_or("?")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            SessionCommands::Approve { dir, id, actor, note, json } => {
                let mut params = json!({ "id": id, "actor": actor });
                if let Some(note) = note {
                    params["note"] = json!(note);
                }
                cmd_session_control(&dir, "approval.approve", params, json, |value| {
                    format!(
                        "approval {}: {} (decided by {})",
                        value["approval"]["id"].as_str().unwrap_or("?"),
                        value["approval"]["status"].as_str().unwrap_or("?"),
                        value["approval"]["decided_by"].as_str().unwrap_or("?")
                    )
                })
            }
            SessionCommands::Reject { dir, id, actor, note, json } => {
                let mut params = json!({ "id": id, "actor": actor });
                if let Some(note) = note {
                    params["note"] = json!(note);
                }
                cmd_session_control(&dir, "approval.reject", params, json, |value| {
                    format!(
                        "approval {}: {} (decided by {})",
                        value["approval"]["id"].as_str().unwrap_or("?"),
                        value["approval"]["status"].as_str().unwrap_or("?"),
                        value["approval"]["decided_by"].as_str().unwrap_or("?")
                    )
                })
            }
            SessionCommands::Events { dir, since, limit, kinds, json } => {
                let mut params = json!({ "since": since, "limit": limit });
                if !kinds.is_empty() {
                    params["kinds"] = json!(kinds);
                }
                cmd_session_control(&dir, "events.list", params, json, |value| {
                    let events = value["events"].as_array().cloned().unwrap_or_default();
                    let mut lines: Vec<String> = events
                        .iter()
                        .map(|event| {
                            format!(
                                "#{} {} {}{}",
                                event["seq"],
                                event["kind"].as_str().unwrap_or("?"),
                                event["actor"]
                                    .as_str()
                                    .map(|a| format!(" [{a}]"))
                                    .unwrap_or_default(),
                                event["label"]
                                    .as_str()
                                    .map(|l| format!(" â€” {l}"))
                                    .unwrap_or_default()
                            )
                        })
                        .collect();
                    lines.push(format!(
                        "next_since: {}  latest_seq: {}",
                        value["next_since"], value["latest_seq"]
                    ));
                    lines.join("\n")
                })
            }
            SessionCommands::Provenance { dir, actor, origin, approval, transaction, json } => {
                let mut params = json!({});
                if let Some(actor) = actor {
                    params["actor"] = json!(actor);
                }
                if let Some(origin) = origin {
                    params["origin"] = json!(origin);
                }
                if let Some(approval) = approval {
                    params["approval_id"] = json!(approval);
                }
                if let Some(transaction) = transaction {
                    params["transaction_id"] = json!(transaction);
                }
                cmd_session_control(&dir, "provenance.list", params, json, |value| {
                    let entries = value.as_array().cloned().unwrap_or_default();
                    if entries.is_empty() {
                        return "no matching journal entries".to_string();
                    }
                    entries
                        .iter()
                        .map(|entry| {
                            format!(
                                "#{} {} rev {} {} [{}] origin={} tx={}{}",
                                entry["seq"],
                                entry["kind"].as_str().unwrap_or("?"),
                                entry["applied_revision"],
                                entry["label"].as_str().unwrap_or(""),
                                entry["actor"].as_str().unwrap_or("?"),
                                entry["origin"].as_str().unwrap_or("?"),
                                entry["transaction_id"].as_str().unwrap_or(""),
                                entry["approval_id"]
                                    .as_str()
                                    .map(|a| format!(
                                        " approval={a} approved_by={}",
                                        entry["approved_by"].as_str().unwrap_or("?")
                                    ))
                                    .unwrap_or_default()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            SessionCommands::TokenCreate { dir, actor, scopes, origin, json } => {
                let mut params = json!({ "actor": actor, "scopes": scopes });
                if let Some(origin) = origin {
                    params["origin"] = json!(origin);
                }
                cmd_session_control(&dir, "token.create", params, json, |value| {
                    format!(
                        "token {} for {} ({}) scopes: {}\n{}",
                        value["id"].as_str().unwrap_or("?"),
                        value["actor"].as_str().unwrap_or("?"),
                        value["origin"].as_str().unwrap_or("?"),
                        value["scopes"]
                            .as_array()
                            .map(|list| list
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", "))
                            .unwrap_or_default(),
                        value["token"].as_str().unwrap_or("?")
                    )
                })
            }
            SessionCommands::Tokens { dir, json } => {
                cmd_session_control(&dir, "token.list", json!({}), json, |value| {
                    let tokens = value["tokens"].as_array().cloned().unwrap_or_default();
                    if tokens.is_empty() {
                        return "no scoped tokens".to_string();
                    }
                    tokens
                        .iter()
                        .map(|token| {
                            format!(
                                "{}  {} ({})  scopes: {}",
                                token["id"].as_str().unwrap_or("?"),
                                token["actor"].as_str().unwrap_or("?"),
                                token["origin"].as_str().unwrap_or("?"),
                                token["scopes"]
                                    .as_array()
                                    .map(|list| list
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .collect::<Vec<_>>()
                                        .join(", "))
                                    .unwrap_or_default()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            SessionCommands::TokenRevoke { dir, id, json } => {
                cmd_session_control(&dir, "token.revoke", json!({ "id": id }), json, |value| {
                    format!(
                        "revoked token {}",
                        value["revoked"]["id"].as_str().unwrap_or("?")
                    )
                })
            }
        },
        Commands::Edit {
            session,
            actor,
            json,
            command,
        } => cmd_edit(&session, actor.as_deref(), json, command),
        Commands::Serve { session, port } => cmd_serve(&session, port),
        Commands::Rpc {
            session,
            method,
            params,
        } => cmd_rpc(&session, &method, params.as_deref()),
        Commands::IpcCall {
            session,
            method,
            params,
            timeout_secs,
        } => cmd_ipc_call(&session, &method, params.as_deref(), timeout_secs),
        Commands::Mcp { session } => widevideo_host::mcp::serve_stdio(&session)
            .map_err(|e| format!("mcp server failed: {e}")),
        Commands::Perf {
            session,
            frame,
            width,
            frames,
            skip_render,
            json,
        } => cmd_perf(&session, frame, width, frames, skip_render, json),
        Commands::Media {
            session,
            json,
            command,
        } => cmd_media(&session, json, command),
        Commands::Queue { session, command } => cmd_queue(&session, command),
        Commands::Captions {
            session,
            json,
            command,
        } => cmd_captions(&session, json, command),
        Commands::Edl {
            session,
            out,
            title,
            json,
        } => cmd_edl(&session, out, title, json),
        Commands::Fcpxml {
            session,
            out,
            title,
            json,
        } => cmd_fcpxml(&session, out, title, json),
        Commands::EdlImport {
            session,
            file,
            label,
            json,
        } => cmd_edl_import(&session, file, label, json),
        Commands::FcpxmlImport {
            session,
            file,
            label,
            json,
        } => cmd_fcpxml_import(&session, file, label, json),
        Commands::Aaf {
            session,
            out,
            title,
            json,
        } => cmd_aaf(&session, out, title, json),
        Commands::AafImport {
            session,
            file,
            label,
            json,
        } => cmd_aaf_import(&session, file, label, json),
        Commands::Style {
            session,
            reference,
            json,
        } => cmd_style(&session, reference, json),
        Commands::Template { command } => match command {
            TemplateCommands::List { json } => cmd_template_list(json),
            TemplateCommands::Apply {
                session,
                template,
                reference,
                track,
                dry_run,
                label,
                json,
            } => cmd_template_apply(&session, template, reference, track, dry_run, label, json),
        },
        Commands::Recut {
            session,
            template,
            reference,
            track,
            no_look,
            dry_run,
            label,
            json,
        } => cmd_recut(&session, template, reference, track, !no_look, dry_run, label, json),
        Commands::ProjectTemplate { command } => match command {
            ProjectTemplateCommands::List { json } => cmd_project_template_list(json),
            ProjectTemplateCommands::Save {
                session,
                id,
                name,
                description,
                out,
                json,
            } => cmd_project_template_save(&session, id, name, description, out, json),
        },
    }
}

fn cmd_template_list(json_out: bool) -> Result<(), String> {
    let templates = widevideo_host::builtin_templates();
    if json_out {
        print_json(&json!({ "templates": templates }))?;
        return Ok(());
    }
    for template in templates {
        let mut looks: Vec<String> = Vec::new();
        if let Some(grade) = template.grade {
            looks.push(format!(
                "grade {:.2}/{:.2}/{:.2}",
                grade.lift[0], grade.gamma[0], grade.gain[0]
            ));
        }
        if let Some(motion) = template.motion {
            looks.push(format!(
                "motion {:.2}x at {:.2}/{:.2}",
                motion.zoom, motion.center_x, motion.center_y
            ));
        }
        let looks = if looks.is_empty() {
            "no look".to_string()
        } else {
            looks.join(", ")
        };
        println!(
            "{:<16} {:<20} {}  [{}]",
            template.name,
            template.label,
            looks,
            template
                .rhythm
                .as_deref()
                .unwrap_or("-")
        );
        println!("                 {}", template.description);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_template_apply(
    session_dir: &Path,
    template: Option<String>,
    reference: Option<PathBuf>,
    track: Option<String>,
    dry_run: bool,
    label: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({});
    if let Some(template) = template {
        params["template"] = json!(template);
    }
    if let Some(reference) = reference {
        params["reference"] = json!(reference.display().to_string());
    }
    if let Some(track) = track {
        params["track_id"] = json!(track);
    }
    if dry_run {
        params["dry_run"] = json!(true);
    }
    if let Some(label) = label {
        params["label"] = json!(label);
    }
    let value = if let Some(result) = server_rpc(session_dir, "style.apply", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir).map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("style.apply", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        let template = &value["template"];
        let name = template["name"].as_str().unwrap_or("?");
        let label = template["label"].as_str().unwrap_or(name);
        if value["dry_run"].as_bool().unwrap_or(false) {
            println!(
                "would apply template '{}' ({}) from {}: {} operation(s) ({} grade(s), {} motion(s))",
                name,
                label,
                value["source"].as_str().unwrap_or("?"),
                value["operation_count"].as_u64().unwrap_or(0),
                value["grades"].as_u64().unwrap_or(0),
                value["motions"].as_u64().unwrap_or(0)
            );
            if let Some(ops) = value["operations"].as_array() {
                for op in ops {
                    println!(
                        "  {} {} on {}",
                        op["op"].as_str().unwrap_or("?"),
                        op["clip_id"].as_str().unwrap_or("?"),
                        op["track_id"].as_str().unwrap_or("?")
                    );
                }
            }
        } else if value["applied"].as_bool().unwrap_or(false) {
            println!(
                "applied style template '{}' ({}): {} operation(s) ({} grade(s), {} motion(s))",
                name,
                label,
                value["operation_count"].as_u64().unwrap_or(0),
                value["grades"].as_u64().unwrap_or(0),
                value["motions"].as_u64().unwrap_or(0)
            );
        } else {
            println!(
                "style template '{}' is pending approval ({})",
                name,
                value["outcome"]["approval"]["id"].as_str().unwrap_or("?")
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_recut(
    session_dir: &Path,
    template: Option<String>,
    reference: Option<PathBuf>,
    track: Option<String>,
    look: bool,
    dry_run: bool,
    label: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({});
    if let Some(template) = template {
        params["template"] = json!(template);
    }
    if let Some(reference) = reference {
        params["reference"] = json!(reference.display().to_string());
    }
    if let Some(track) = track {
        params["track_id"] = json!(track);
    }
    if !look {
        params["look"] = json!(false);
    }
    if dry_run {
        params["dry_run"] = json!(true);
    }
    if let Some(label) = label {
        params["label"] = json!(label);
    }
    let value = if let Some(result) = server_rpc(session_dir, "style.recut", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir).map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("style.recut", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        let track_id = value["track_id"].as_str().unwrap_or("?");
        let source = value["source"].as_str().unwrap_or("?");
        let shots = value["shots"].as_u64().unwrap_or(0);
        let frames = value["total_frames"].as_u64().unwrap_or(0);
        let sources = value["sources_used"].as_u64().unwrap_or(0);
        let grades = value["grades"].as_u64().unwrap_or(0);
        let motions = value["motions"].as_u64().unwrap_or(0);
        let transitions = value["transitions"].as_u64().unwrap_or(0);
        let new_track = if value["new_track"].as_bool().unwrap_or(false) {
            " (new track)"
        } else {
            ""
        };
        if value["dry_run"].as_bool().unwrap_or(false) {
            println!(
                "would re-cut {shots} shot(s) on track {track_id}{new_track}: {frames} frame(s) from {sources} source(s) ({grades} grade(s), {motions} motion(s), {transitions} transition(s)) using {source}"
            );
            if let Some(ops) = value["operations"].as_array() {
                for op in ops {
                    if op["op"].as_str() == Some("add_clip") {
                        println!(
                            "  clip {} on {} at {}..{} from {} (source in {})",
                            op["clip"]["id"].as_str().unwrap_or("?"),
                            op["track_id"].as_str().unwrap_or("?"),
                            op["clip"]["start"].as_i64().unwrap_or(0),
                            op["clip"]["start"].as_i64().unwrap_or(0)
                                + op["clip"]["duration"].as_i64().unwrap_or(0),
                            op["clip"]["source_id"].as_str().unwrap_or("?"),
                            op["clip"]["source_in"].as_i64().unwrap_or(0)
                        );
                    }
                }
            }
        } else if value["applied"].as_bool().unwrap_or(false) {
            println!(
                "auto re-cut {shots} shot(s) on track {track_id}{new_track}: {frames} frame(s) from {sources} source(s) ({grades} grade(s), {motions} motion(s), {transitions} transition(s)) from {source}"
            );
        } else {
            println!(
                "auto re-cut is pending approval ({})",
                value["outcome"]["approval"]["id"].as_str().unwrap_or("?")
            );
        }
        if let Some(warnings) = value["warnings"].as_array() {
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    println!("warning: {text}");
                }
            }
        }
    }
    Ok(())
}
fn cmd_style(session_dir: &Path, reference: Option<PathBuf>, json_out: bool) -> Result<(), String> {
    let mut params = json!({});
    if let Some(reference) = reference {
        params["reference"] = json!(reference.display().to_string());
    }
    let value = if let Some(result) = server_rpc(session_dir, "style.analyze", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("style.analyze", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        println!("{}", value["summary"].as_str().unwrap_or(""));
        println!(
            "source: {}  rhythm: {}  primary track: {}  peak clips: {}",
            value["source"].as_str().unwrap_or("?"),
            value["rhythm"].as_str().unwrap_or("?"),
            value["primary_video_track"].as_str().unwrap_or("-"),
            value["peak_video_clips"].as_u64().unwrap_or(0)
        );
        if let Some(tags) = value["tags"].as_array() {
            if !tags.is_empty() {
                let joined: Vec<&str> = tags.iter().filter_map(|t| t.as_str()).collect();
                println!("tags: {}", joined.join(", "));
            }
        }
        if let Some(text) = value.get("text") {
            let title_clips = text["title_clips"].as_u64().unwrap_or(0);
            if title_clips > 0 {
                let mut line = format!(
                    "text: {} title(s) ({} caption(s)), on screen {:.2}s, frames {}..{}",
                    title_clips,
                    text["caption_clips"].as_u64().unwrap_or(0),
                    text["title_seconds"].as_f64().unwrap_or(0.0),
                    text["first_frame"].as_i64().unwrap_or(0),
                    text["last_frame"].as_i64().unwrap_or(0),
                );
                if let Some(color) = text["dominant_color"].as_str() {
                    line.push_str(&format!(", color {color}"));
                }
                if let Some(size) = text["dominant_font_size"].as_u64() {
                    line.push_str(&format!(", size {size}"));
                }
                if let Some(samples) = text["samples"].as_array() {
                    let joined: Vec<String> = samples
                        .iter()
                        .filter_map(|s| s.as_str())
                        .map(|s| format!("\"{}\"", s.replace(['\r', '\n'], " ")))
                        .collect();
                    if !joined.is_empty() {
                        line.push_str(&format!(", samples: {}", joined.join(", ")));
                    }
                }
                println!("{line}");
            }
        }
        if let Some(effects) = value["effects"].as_array() {
            if !effects.is_empty() {
                let parts: Vec<String> = effects
                    .iter()
                    .map(|e| {
                        format!(
                            "{} x{}",
                            e["service"].as_str().unwrap_or("?"),
                            e["count"].as_u64().unwrap_or(0)
                        )
                    })
                    .collect();
                println!("effects: {}", parts.join(", "));
            }
        }
    }
    Ok(())
}

fn cmd_edl(
    session_dir: &Path,
    out: Option<PathBuf>,
    title: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({});
    if let Some(out) = out {
        params["out"] = json!(out.display().to_string());
    }
    if let Some(title) = title {
        params["title"] = json!(title);
    }
    let value = if let Some(result) = server_rpc(session_dir, "edl.export", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("edl.export", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        println!(
            "exported {} EDL event(s) at {} fps to {} ({} bytes)",
            value["events"].as_u64().unwrap_or(0),
            value["fps"].as_u64().unwrap_or(0),
            value["output"].as_str().unwrap_or("?"),
            value["bytes"].as_u64().unwrap_or(0)
        );
        if let Some(warnings) = value["warnings"].as_array() {
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    println!("warning: {text}");
                }
            }
        }
    }
    Ok(())
}

fn cmd_fcpxml_import(
    session_dir: &Path,
    file: PathBuf,
    label: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({ "path": file.display().to_string() });
    if let Some(label) = label {
        params["label"] = json!(label);
    }
    let value = if let Some(result) = server_rpc(session_dir, "fcpxml.import", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("fcpxml.import", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        match value["status"].as_str() {
            Some("pending_approval") => println!(
                "pending approval: {}",
                value["approval"]["id"].as_str().unwrap_or("?")
            ),
            _ => println!(
                "imported {} FCPXML clip(s) at {} fps ({} skipped, {} track(s), {} source(s) added) from {}",
                value["clips"].as_u64().unwrap_or(0),
                value["fps"].as_u64().unwrap_or(0),
                value["skipped"].as_u64().unwrap_or(0),
                value["tracks_created"].as_u64().unwrap_or(0),
                value["sources_created"].as_u64().unwrap_or(0),
                value["fcpxml"].as_str().unwrap_or("?")
            ),
        }
        if let Some(warnings) = value["warnings"].as_array() {
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    println!("warning: {text}");
                }
            }
        }
    }
    Ok(())
}
fn cmd_fcpxml(
    session_dir: &Path,
    out: Option<PathBuf>,
    title: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({});
    if let Some(out) = out {
        params["out"] = json!(out.display().to_string());
    }
    if let Some(title) = title {
        params["title"] = json!(title);
    }
    let value = if let Some(result) = server_rpc(session_dir, "fcpxml.export", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("fcpxml.export", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        let fps_num = value["frame_rate"]["num"].as_u64().unwrap_or(0);
        let fps_den = value["frame_rate"]["den"].as_u64().unwrap_or(1);
        println!(
            "exported FCPXML with {} clip(s) and {} asset(s) ({} frames, {}/{} fps {}) to {} ({} bytes)",
            value["clips"].as_u64().unwrap_or(0),
            value["assets"].as_u64().unwrap_or(0),
            value["duration_frames"].as_i64().unwrap_or(0),
            fps_num,
            fps_den,
            value["format"].as_str().unwrap_or("?"),
            value["output"].as_str().unwrap_or("?"),
            value["bytes"].as_u64().unwrap_or(0)
        );
        if let Some(warnings) = value["warnings"].as_array() {
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    println!("warning: {text}");
                }
            }
        }
    }
    Ok(())
}

fn cmd_aaf_import(
    session_dir: &Path,
    file: PathBuf,
    label: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({ "path": file.display().to_string() });
    if let Some(label) = label {
        params["label"] = json!(label);
    }
    let value = if let Some(result) = server_rpc(session_dir, "aaf.import", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("aaf.import", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        match value["status"].as_str() {
            Some("pending_approval") => println!(
                "pending approval: {}",
                value["approval"]["id"].as_str().unwrap_or("?")
            ),
            _ => println!(
                "imported {} AAF clip(s) at {} fps ({} skipped, {} track(s), {} source(s) added) from {}",
                value["clips"].as_u64().unwrap_or(0),
                value["fps"].as_u64().unwrap_or(0),
                value["skipped"].as_u64().unwrap_or(0),
                value["tracks_created"].as_u64().unwrap_or(0),
                value["sources_created"].as_u64().unwrap_or(0),
                value["aaf"].as_str().unwrap_or("?")
            ),
        }
        if let Some(warnings) = value["warnings"].as_array() {
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    println!("warning: {text}");
                }
            }
        }
    }
    Ok(())
}

fn cmd_aaf(
    session_dir: &Path,
    out: Option<PathBuf>,
    title: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({});
    if let Some(out) = out {
        params["out"] = json!(out.display().to_string());
    }
    if let Some(title) = title {
        params["title"] = json!(title);
    }
    let value = if let Some(result) = server_rpc(session_dir, "aaf.export", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("aaf.export", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        let fps_num = value["frame_rate"]["num"].as_u64().unwrap_or(0);
        let fps_den = value["frame_rate"]["den"].as_u64().unwrap_or(1);
        println!(
            "exported AAF with {} clip(s), {} track(s) and {} master(s) ({} frames, {}/{} fps) to {} ({} bytes)",
            value["clips"].as_u64().unwrap_or(0),
            value["tracks"].as_u64().unwrap_or(0),
            value["masters"].as_u64().unwrap_or(0),
            value["duration_frames"].as_i64().unwrap_or(0),
            fps_num,
            fps_den,
            value["output"].as_str().unwrap_or("?"),
            value["bytes"].as_u64().unwrap_or(0)
        );
        if let Some(warnings) = value["warnings"].as_array() {
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    println!("warning: {text}");
                }
            }
        }
    }
    Ok(())
}

fn cmd_edl_import(
    session_dir: &Path,
    file: PathBuf,
    label: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({ "path": file.display().to_string() });
    if let Some(label) = label {
        params["label"] = json!(label);
    }
    let value = if let Some(result) = server_rpc(session_dir, "edl.import", &params, 120)? {
        result
    } else {
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call("edl.import", params).map_err(|e| e.message)?
    };
    if json_out {
        print_json(&value)?;
    } else {
        match value["status"].as_str() {
            Some("pending_approval") => println!(
                "pending approval: {}",
                value["approval"]["id"].as_str().unwrap_or("?")
            ),
            _ => println!(
                "imported {} EDL event(s) at {} fps ({} skipped, {} track(s), {} source(s) added) from {}",
                value["events"].as_u64().unwrap_or(0),
                value["fps"].as_u64().unwrap_or(0),
                value["skipped"].as_u64().unwrap_or(0),
                value["tracks_created"].as_u64().unwrap_or(0),
                value["sources_created"].as_u64().unwrap_or(0),
                value["edl"].as_str().unwrap_or("?")
            ),
        }
        if let Some(warnings) = value["warnings"].as_array() {
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    println!("warning: {text}");
                }
            }
        }
    }
    Ok(())
}

/// Send one JSON-RPC request to a running `widevideo serve` process when the
/// session has a live discovery file. Returns `Ok(None)` when no server is
/// listening (so the caller falls back to an in-process host).
fn server_rpc(
    session: &Path,
    method: &str,
    params: &Value,
    timeout_secs: u64,
) -> Result<Option<Value>, String> {
    let discovery_path = session.join(widevideo_host::ipc::DISCOVERY_FILE);
    let text = match fs::read_to_string(&discovery_path) {
        Ok(text) => text,
        Err(_) => return Ok(None),
    };
    let discovery: Discovery =
        serde_json::from_str(&text).map_err(|e| format!("invalid {}: {e}", discovery_path.display()))?;
    let stream = match TcpStream::connect((discovery.host.as_str(), discovery.port)) {
        Ok(stream) => stream,
        // A stale discovery file left by a dead server: use the host directly.
        Err(_) => return Ok(None),
    };
    let timeout = Duration::from_secs(timeout_secs.max(1));
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|_| stream.set_write_timeout(Some(timeout)))
        .map_err(|e| format!("failed to configure socket: {e}"))?;
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);

    writeln!(writer, "{}", json!({ "token": discovery.token })).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let handshake: Value = serde_json::from_str(line.trim())
        .map_err(|e| format!("invalid handshake reply: {e}"))?;
    if handshake.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("IPC handshake rejected: {}", line.trim()));
    }

    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    writeln!(writer, "{request}").map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    line.clear();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    if line.trim().is_empty() {
        return Err("server closed the connection without a response".into());
    }
    let response: Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("invalid JSON-RPC response: {e}"))?;
    if let Some(error) = response.get("error") {
        let message = error.get("message").and_then(Value::as_str).unwrap_or("rpc error");
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
        return Err(format!("{method}: {message} (code {code})"));
    }
    Ok(Some(response.get("result").cloned().unwrap_or(Value::Null)))
}

/// Resolve a CLI path argument relative to the shell's working directory (the
/// RPC layer instead treats relative paths as session-relative).
fn absolutize_cli_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(&path))
        .unwrap_or(path)
}

fn cmd_captions(session_dir: &Path, json_out: bool, command: CaptionsCommands) -> Result<(), String> {
    let call = |method: &str, params: Value| -> Result<Value, String> {
        // Prefer a running server so the edit goes through the process that
        // owns the session lock; otherwise drive the host in-process.
        if let Some(result) = server_rpc(session_dir, method, &params, 120)? {
            return Ok(result);
        }
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call(method, params).map_err(|e| e.message)
    };
    match command {
        CaptionsCommands::Export { out, track } => {
            let mut params = json!({});
            if let Some(out) = out {
                // CLI paths are relative to the shell's cwd; the RPC method
                // itself resolves relative paths against the session directory.
                let out = absolutize_cli_path(out);
                params["out"] = json!(out.display().to_string());
            }
            if let Some(track) = track {
                params["track_id"] = json!(track);
            }
            let value = call("captions.export", params)?;
            if json_out {
                print_json(&value)?;
            } else {
                println!(
                    "exported {} caption cue(s) to {} ({} bytes)",
                    value["cues"].as_u64().unwrap_or(0),
                    value["output"].as_str().unwrap_or("?"),
                    value["bytes"].as_u64().unwrap_or(0)
                );
            }
            Ok(())
        }
        CaptionsCommands::Import {
            file,
            track,
            size,
            color,
            base_revision,
        } => {
            let file = absolutize_cli_path(file);
            let mut params = json!({
                "path": file.display().to_string(),
                "font_size": size,
                "color": color,
            });
            if let Some(track) = track {
                params["track_id"] = json!(track);
            }
            if let Some(revision) = base_revision {
                params["base_revision"] = json!(revision);
            }
            let value = call("captions.import", params)?;
            if json_out {
                print_json(&value)?;
            } else {
                match value["status"].as_str() {
                    Some("pending_approval") => println!(
                        "pending approval: {}",
                        value["approval"]["id"].as_str().unwrap_or("?")
                    ),
                    _ => println!(
                        "imported {} caption cue(s) onto track {}",
                        value["cues"].as_u64().unwrap_or(0),
                        value["track_id"].as_str().unwrap_or("?")
                    ),
                }
            }
            Ok(())
        }
    }
}

fn cmd_queue(session_dir: &Path, command: QueueCommands) -> Result<(), String> {
    let call = |method: &str, params: Value| -> Result<Value, String> {
        // Prefer the running server: it owns the session's authority lock, and
        // a worker process must queue/claim jobs through it. Without a server
        // the CLI can drive the host in-process.
        let timeout = if method == "render.run_next" { 7200 } else { 120 };
        if let Some(result) = server_rpc(session_dir, method, &params, timeout)? {
            return Ok(result);
        }
        let host = Host::new(session_dir)
            .map_err(|e| format!("{}: {e}", session_dir.display()))?;
        host.call(method, params)
            .map_err(|e| format!("{method}: {} (code {})", e.message, e.code))
    };
    match command {
        QueueCommands::Presets { json } => {
            let value = call("render.presets", json!({}))?;
            if json {
                print_json(&value)?;
            } else {
                for preset in value["presets"].as_array().cloned().unwrap_or_default() {
                    println!(
                        "{:<18} {:<22} {}",
                        preset["id"].as_str().unwrap_or("?"),
                        preset["name"].as_str().unwrap_or("?"),
                        preset["description"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        QueueCommands::List { status, json } => {
            let mut params = json!({});
            if let Some(status) = status {
                params["status"] = json!(status);
            }
            let value = call("render.queue", params)?;
            if json {
                print_json(&value)?;
            } else {
                let jobs = value["jobs"].as_array().cloned().unwrap_or_default();
                if jobs.is_empty() {
                    println!("render queue is empty");
                }
                for job in jobs {
                    print_queue_job(&job);
                }
                let counts = &value["counts"];
                println!(
                    "total {} | queued {} | running {} | completed {} | failed {} | cancelled {}",
                    counts["total"],
                    counts["queued"],
                    counts["running"],
                    counts["completed"],
                    counts["failed"],
                    counts["cancelled"]
                );
            }
            Ok(())
        }
        QueueCommands::Status { id, json } => {
            let mut params = json!({});
            if let Some(id) = id {
                params["id"] = json!(id);
            }
            let value = call("render.status", params)?;
            if json {
                print_json(&value)?;
            } else {
                if let Some(jobs) = value["jobs"].as_array() {
                    if jobs.is_empty() {
                        println!("render queue is empty");
                    }
                    for job in jobs {
                        print_queue_job(job);
                    }
                } else if value["job"].is_object() {
                    print_queue_job(&value["job"]);
                }
                let counts = &value["counts"];
                println!(
                    "total {} | queued {} | running {} | completed {} | failed {} | cancelled {}",
                    counts["total"],
                    counts["queued"],
                    counts["running"],
                    counts["completed"],
                    counts["failed"],
                    counts["cancelled"]
                );
                if let Some(pid) = value["worker_pid"].as_u64() {
                    println!("worker pid {pid}");
                }
            }
            Ok(())
        }
        QueueCommands::Add {
            out,
            preset_id,
            format,
            start,
            frames,
            crf,
            preset,
            no_audio,
            label,
            json,
        } => {
            let params = queue_add_params(
                &out, preset_id, format, start, frames, crf, preset, no_audio, label,
            );
            let value = call("render.enqueue", params)?;
            if json {
                print_json(&value)?;
            } else if value["status"] == "pending_approval" {
                println!(
                    "pending approval: {}",
                    value["approval"]["id"].as_str().unwrap_or("?")
                );
            } else {
                let revision = value["job"]["revision"]
                    .as_u64()
                    .map(|r| format!(" revision {r}"))
                    .unwrap_or_default();
                println!(
                    "queued {}{}: {} ({}+{} frames, {})",
                    value["job"]["id"].as_str().unwrap_or("?"),
                    revision,
                    value["job"]["label"].as_str().unwrap_or(""),
                    value["job"]["start"],
                    value["job"]["frames"],
                    value["job"]["format"].as_str().unwrap_or("?")
                );
            }
            Ok(())
        }
        QueueCommands::Run { json } => {
            let mut finished = Vec::new();
            loop {
                let value = call("render.run_next", json!({}))?;
                if !value["ran"].as_bool().unwrap_or(false) {
                    break;
                }
                let job = value["job"].clone();
                if !json {
                    match job["status"].as_str() {
                        Some("completed") => println!(
                            "completed {}: {} ({} bytes, {} ms)",
                            job["id"].as_str().unwrap_or("?"),
                            job["out"].as_str().unwrap_or("?"),
                            job["result"]["output_bytes"].as_u64().unwrap_or(0),
                            job["result"]["elapsed_ms"].as_u64().unwrap_or(0)
                        ),
                        Some("cancelled") => println!(
                            "cancelled {}: {}",
                            job["id"].as_str().unwrap_or("?"),
                            job["error"].as_str().unwrap_or("cancelled")
                        ),
                        _ => println!(
                            "failed {}: {}",
                            job["id"].as_str().unwrap_or("?"),
                            job["error"].as_str().unwrap_or("unknown error")
                        ),
                    }
                }
                finished.push(job);
            }
            if json {
                print_json(&json!({ "jobs": finished }))?;
            } else if finished.is_empty() {
                println!("render queue is empty");
            }
            Ok(())
        }
        QueueCommands::Cancel { id, json } => {
            let value = call("render.cancel", json!({ "id": id }))?;
            if json {
                print_json(&value)?;
            } else if value["status"] == "cancelling" {
                println!(
                    "cancel requested for {}",
                    value["job"]["id"].as_str().unwrap_or("?")
                );
            } else {
                println!("cancelled {}", value["job"]["id"].as_str().unwrap_or("?"));
            }
            Ok(())
        }
    }
}

fn print_queue_job(job: &Value) {
    let revision = job["revision"]
        .as_u64()
        .map(|r| format!("r{r}"))
        .unwrap_or_else(|| "legacy".into());
    println!(
        "{:<7} {:<10} {:<8} {:<7} {:>5}+{:<5} {:<28} {}",
        job["id"].as_str().unwrap_or("?"),
        job["status"].as_str().unwrap_or("?"),
        job["format"].as_str().unwrap_or("?"),
        revision,
        job["start"],
        job["frames"],
        job["label"].as_str().unwrap_or(""),
        job["out"].as_str().unwrap_or("")
    );
    if job["status"] == "running" {
        if let Some(progress) = job.get("progress").filter(|p| p.is_object()) {
            println!(
                "    progress: {}% ({}/{} frames)",
                progress["percent"], progress["frames_done"], progress["frames_total"]
            );
        }
        if job["cancel_requested"].as_bool() == Some(true) {
            println!("    cancel requested");
        }
    }
    if let Some(error) = job["error"].as_str() {
        println!("    error: {error}");
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn queue_add_params(
    out: &Path,
    preset_id: Option<String>,
    format: Option<String>,
    start: i64,
    frames: Option<i64>,
    crf: Option<u32>,
    preset: Option<String>,
    no_audio: bool,
    label: Option<String>,
) -> Value {
    let mut params = json!({ "out": out.display().to_string() });
    if let Some(id) = preset_id {
        params["preset_id"] = json!(id);
    }
    if let Some(format) = format {
        params["format"] = json!(format);
    }
    if start != 0 {
        params["start"] = json!(start);
    }
    if let Some(frames) = frames {
        params["frames"] = json!(frames);
    }
    if let Some(crf) = crf {
        params["crf"] = json!(crf);
    }
    if let Some(preset) = preset {
        params["preset"] = json!(preset);
    }
    if no_audio {
        params["no_audio"] = json!(true);
    }
    if let Some(label) = label {
        params["label"] = json!(label);
    }
    params
}

fn parse_grade_triple(raw: &str, flag: &str) -> Result<[f64; 3], String> {
    let parts: Vec<&str> = raw
        .split(|c| c == ',' || c == '/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let parse = |text: &str| -> Result<f64, String> {
        text.parse::<f64>()
            .map_err(|_| format!("{flag}: '{text}' is not a number"))
    };
    match parts.len() {
        1 => {
            let v = parse(parts[0])?;
            Ok([v, v, v])
        }
        3 => Ok([parse(parts[0])?, parse(parts[1])?, parse(parts[2])?]),
        _ => Err(format!(
            "{flag} expects one value or three comma-separated R,G,B values, got '{raw}'"
        )),
    }
}

/// Parse `at:speed[,at:speed...]` speed ramp points (fractions of source
/// content, first at 0) and validate them with the core rules.
fn parse_speed_ramp_points(raw: &str) -> Result<Vec<SpeedRampPoint>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "speed ramp points are empty (expected at:speed[,at:speed...], e.g. 0:0.5,0.5:2)".into(),
        );
    }
    let mut points = Vec::new();
    for part in trimmed.split(',') {
        let piece = part.trim();
        let Some((at, speed)) = piece.split_once(':') else {
            return Err(format!(
                "invalid speed ramp point '{piece}' (expected at:speed, e.g. 0:0.5,0.5:2)"
            ));
        };
        let at: f64 = at.trim().parse().map_err(|_| {
            format!("invalid speed ramp point '{piece}' (at must be a number between 0 and 1)")
        })?;
        let speed: f64 = speed.trim().parse().map_err(|_| {
            format!("invalid speed ramp point '{piece}' (speed must be a number between 0.01 and 20)")
        })?;
        points.push(SpeedRampPoint { at, speed });
    }
    validate_speed_ramp(&points)?;
    Ok(points)
}

fn media_target_params(source: Option<String>, path: Option<PathBuf>) -> Result<Value, String> {
    match (source, path) {
        (Some(id), None) => Ok(json!({ "source_id": id })),
        (None, Some(path)) => Ok(json!({ "path": path.display().to_string() })),
        (Some(_), Some(_)) => Err("give either --source or --path, not both".into()),
        (None, None) => Err("give --source <bin id> or --path <file>".into()),
    }
}

fn cmd_media(session: &Path, json_out: bool, command: MediaCommands) -> Result<(), String> {
    let host = Host::new(session).map_err(|e| format!("{}: {e}", session.display()))?;
    let (method, params) = match command {
        MediaCommands::Probe { source, path } => {
            ("media.probe", media_target_params(source, path)?)
        }
        MediaCommands::Peaks {
            source,
            path,
            buckets,
        } => {
            let mut params = media_target_params(source, path)?;
            params["buckets"] = json!(buckets);
            ("media.peaks", params)
        }
        MediaCommands::Analyze {
            source,
            path,
            silence_db,
            silence_min_s,
            scene_threshold,
        } => {
            let mut params = media_target_params(source, path)?;
            params["silence_db"] = json!(silence_db);
            params["silence_min_s"] = json!(silence_min_s);
            params["scene_threshold"] = json!(scene_threshold);
            ("media.analyze", params)
        }
        MediaCommands::Thumbnail {
            source,
            path,
            out,
            at_s,
            max_width,
        } => {
            let mut params = media_target_params(source, path)?;
            if let Some(out) = out {
                params["out"] = json!(out.display().to_string());
            }
            params["at_s"] = json!(at_s);
            params["max_width"] = json!(max_width);
            ("media.thumbnail", params)
        }
        MediaCommands::Scopes { frame, width } => {
            ("media.scopes", json!({ "frame": frame, "width": width }))
        }
        MediaCommands::Proxy {
            source,
            height,
            force,
        } => {
            let mut params = json!({ "source_id": source });
            if let Some(height) = height {
                params["height"] = json!(height);
            }
            if force {
                params["force"] = json!(true);
            }
            ("media.proxy", params)
        }
        MediaCommands::Proxies {
            build,
            height,
            force,
        } => {
            if build {
                return build_all_proxies(&host, height, force, json_out);
            }
            ("media.proxies", json!({}))
        }
        MediaCommands::ProxyDelete { source } => {
            ("media.proxy.delete", json!({ "source_id": source }))
        }
    };
    let value = host
        .call(method, params)
        .map_err(|e| format!("{method}: {}", e.message))?;
    if json_out {
        print_json(&value)?;
    } else {
        match method {
            "media.probe" => {
                println!("{}", value["summary_line"].as_str().unwrap_or(""));
                println!("path: {}", value["path"].as_str().unwrap_or("?"));
                if let Some(frames) = value["length_frames"].as_i64() {
                    println!(
                        "length: {frames} frames at {} fps",
                        value["fps"].as_f64().unwrap_or(0.0)
                    );
                }
            }
            "media.peaks" => {
                let buckets = value["buckets"].as_u64().unwrap_or(0);
                let duration = value["duration_s"].as_f64().unwrap_or(0.0);
                println!(
                    "{}: {buckets} buckets over {duration:.3}s, peak {:.3}",
                    value["file"].as_str().unwrap_or("?"),
                    value["peak"].as_f64().unwrap_or(0.0)
                );
            }
            "media.analyze" => {
                println!("{}", value["summary_line"].as_str().unwrap_or(""));
                if let Some(silence) = value.get("silence").filter(|v| !v.is_null()) {
                    let list = silence["intervals"].as_array().cloned().unwrap_or_default();
                    println!(
                        "silence: {} interval(s), {}s total (noise {} dB, min {}s)",
                        list.len(),
                        silence["total_silence_s"].as_f64().unwrap_or(0.0),
                        silence["noise_db"].as_f64().unwrap_or(0.0),
                        silence["min_duration_s"].as_f64().unwrap_or(0.0)
                    );
                    for item in list {
                        println!(
                            "  {:.3}s .. {:.3}s ({:.3}s)",
                            item["start_s"].as_f64().unwrap_or(0.0),
                            item["end_s"].as_f64().unwrap_or(0.0),
                            item["duration_s"].as_f64().unwrap_or(0.0)
                        );
                    }
                }
                if let Some(scenes) = value.get("scenes").filter(|v| !v.is_null()) {
                    let cuts = scenes["cuts"].as_array().cloned().unwrap_or_default();
                    println!(
                        "scenes: {} cut(s) above threshold {}",
                        cuts.len(),
                        scenes["threshold"].as_f64().unwrap_or(0.0)
                    );
                    for cut in cuts {
                        println!(
                            "  {:.3}s (score {:.3})",
                            cut["time_s"].as_f64().unwrap_or(0.0),
                            cut["score"].as_f64().unwrap_or(0.0)
                        );
                    }
                }
            }
            "media.thumbnail" => {
                println!(
                    "{} -> {} ({} bytes, {:.3}s)",
                    value["source"].as_str().unwrap_or("?"),
                    value["output"].as_str().unwrap_or("?"),
                    value["bytes"].as_u64().unwrap_or(0),
                    value["at_s"].as_f64().unwrap_or(0.0)
                );
            }
            "media.scopes" => {
                println!(
                    "frame {} ({}x{}): mean luma {:.1}, range {}..{}, mean RGB {:.1}/{:.1}/{:.1}",
                    value["frame"].as_i64().unwrap_or(0),
                    value["width"].as_u64().unwrap_or(0),
                    value["height"].as_u64().unwrap_or(0),
                    value["mean_luma"].as_f64().unwrap_or(0.0),
                    value["min_luma"].as_u64().unwrap_or(0),
                    value["max_luma"].as_u64().unwrap_or(0),
                    value["mean_rgb"][0].as_f64().unwrap_or(0.0),
                    value["mean_rgb"][1].as_f64().unwrap_or(0.0),
                    value["mean_rgb"][2].as_f64().unwrap_or(0.0)
                );
            }
            "media.proxy" => {
                println!(
                    "{} -> {} ({}x{}, {} bytes -> {} bytes, {})",
                    value["source_id"].as_str().unwrap_or("?"),
                    value["proxy"].as_str().unwrap_or("?"),
                    value["width"].as_u64().unwrap_or(0),
                    value["height"].as_u64().unwrap_or(0),
                    value["original_bytes"].as_u64().unwrap_or(0),
                    value["proxy_bytes"].as_u64().unwrap_or(0),
                    if value["reused"].as_bool().unwrap_or(false) {
                        "reused"
                    } else {
                        "built"
                    }
                );
            }
            "media.proxies" => {
                let sources = value["sources"].as_array().cloned().unwrap_or_default();
                for source in &sources {
                    if !source["candidate"].as_bool().unwrap_or(false) {
                        continue;
                    }
                    println!(
                        "{:<10} {:<8} {:<6} {}",
                        source["source_id"].as_str().unwrap_or("?"),
                        if source["proxy_stale"].as_bool().unwrap_or(false) {
                            "stale"
                        } else if source["proxy_ready"].as_bool().unwrap_or(false) {
                            "proxied"
                        } else {
                            "missing"
                        },
                        if source["exists"].as_bool().unwrap_or(false) {
                            "ok"
                        } else {
                            "gone"
                        },
                        source["resource"].as_str().unwrap_or("?")
                    );
                }
                let stale = value["stale"].as_u64().unwrap_or(0);
                if stale > 0 {
                    println!(
                        "{} proxied, {} stale, {} still missing  ({})",
                        value["ready"],
                        stale,
                        value["missing"],
                        value["proxy_dir"].as_str().unwrap_or("?")
                    );
                } else {
                    println!(
                        "{} proxied, {} still missing  ({})",
                        value["ready"],
                        value["missing"],
                        value["proxy_dir"].as_str().unwrap_or("?")
                    );
                }
            }
            "media.proxy.delete" => {
                if value["deleted"].as_bool().unwrap_or(false) {
                    println!(
                        "deleted proxy for {} ({} file(s), {} bytes freed)",
                        value["source_id"].as_str().unwrap_or("?"),
                        value["removed_files"]
                            .as_array()
                            .map(|files| files.len())
                            .unwrap_or(0),
                        value["freed_bytes"].as_u64().unwrap_or(0)
                    );
                } else {
                    println!(
                        "no proxy to delete for {}",
                        value["source_id"].as_str().unwrap_or("?")
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Build proxies for every candidate bin source that needs one, sequentially
/// (each source goes through the same `media.proxy` path as the single-source
/// command, so fresh proxies are reused and generators are skipped).
fn build_all_proxies(
    host: &Host,
    height: Option<u32>,
    force: bool,
    json_out: bool,
) -> Result<(), String> {
    let before = host
        .call("media.proxies", json!({}))
        .map_err(|e| format!("media.proxies: {}", e.message))?;
    let sources = before["sources"].as_array().cloned().unwrap_or_default();
    let mut requested: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for source in &sources {
        if !source["candidate"].as_bool().unwrap_or(false) {
            continue;
        }
        if !source["exists"].as_bool().unwrap_or(false) {
            skipped.push(format!(
                "{}: source file is missing",
                source["source_id"].as_str().unwrap_or("?")
            ));
            continue;
        }
        let ready = source["proxy_ready"].as_bool().unwrap_or(false);
        let stale = source["proxy_stale"].as_bool().unwrap_or(false);
        if ready && !stale && !force {
            skipped.push(format!(
                "{}: proxy is already fresh",
                source["source_id"].as_str().unwrap_or("?")
            ));
            continue;
        }
        requested.push(source["source_id"].as_str().unwrap_or("?").to_string());
    }
    if !json_out {
        if requested.is_empty() {
            println!("all candidate proxies are already fresh (nothing to build)");
        } else {
            println!(
                "building proxies for {} source(s) (height: {}, force: {})",
                requested.len(),
                height.map(|h| h.to_string()).unwrap_or_else(|| "auto".into()),
                force
            );
        }
    }
    let mut built: Vec<Value> = Vec::new();
    let mut reused: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for source_id in &requested {
        let mut params = json!({ "source_id": source_id });
        if let Some(height) = height {
            params["height"] = json!(height);
        }
        if force {
            params["force"] = json!(true);
        }
        let began = std::time::Instant::now();
        match host.call("media.proxy", params) {
            Ok(value) => {
                let elapsed = began.elapsed().as_secs_f64();
                let was_reused = value["reused"].as_bool().unwrap_or(false);
                if !json_out {
                    println!(
                        "{source_id}: {} {}x{} ({:.1}s) -> {}",
                        if was_reused { "reused" } else { "built" },
                        value["width"].as_u64().unwrap_or(0),
                        value["height"].as_u64().unwrap_or(0),
                        elapsed,
                        value["proxy"].as_str().unwrap_or("?")
                    );
                }
                if was_reused {
                    reused.push(value);
                } else {
                    built.push(value);
                }
            }
            Err(err) => {
                if !json_out {
                    println!("{source_id}: FAILED: {}", err.message);
                }
                failed.push(json!({ "source_id": source_id, "error": err.message }));
            }
        }
    }
    let after = host
        .call("media.proxies", json!({}))
        .map_err(|e| format!("media.proxies: {}", e.message))?;
    let summary = json!({
        "requested": requested.len(),
        "built": built.len(),
        "reused": reused.len(),
        "skipped": skipped.len(),
        "failed": failed.len(),
        "height": height,
        "force": force,
        "results": built.iter().chain(reused.iter()).cloned().collect::<Vec<_>>(),
        "skipped_sources": skipped,
        "failures": failed,
        "proxies": after,
    });
    if json_out {
        print_json(&summary)?;
    } else {
        println!(
            "proxies: {} built, {} reused, {} skipped, {} failed ({})",
            summary["built"],
            summary["reused"],
            summary["skipped"],
            summary["failed"],
            after["proxy_dir"].as_str().unwrap_or("?")
        );
    }
    if summary["failed"].as_u64().unwrap_or(0) > 0 {
        return Err(format!(
            "{} proxy build(s) failed",
            summary["failed"].as_u64().unwrap_or(0)
        ));
    }
    Ok(())
}

fn parse_params(params: Option<&str>) -> Result<Value, String> {
    match params {
        None => Ok(json!({})),
        Some(text) => {
            let raw = if let Some(path) = text.strip_prefix('@') {
                read_text(Path::new(path))?
            } else {
                text.to_string()
            };
            let value: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("invalid --params JSON: {e}"))?;
            if !value.is_object() {
                return Err("--params must be a JSON object".into());
            }
            Ok(value)
        }
    }
}

fn cmd_serve(session: &Path, port: u16) -> Result<(), String> {
    let server = IpcServer::start(session, port).map_err(|e| format!("{}: {e}", session.display()))?;
    let discovery = server.discovery();
    println!("{}", serde_json::to_string_pretty(&discovery).unwrap_or_default());
    println!(
        "# serving {} on {} (Ctrl+C to stop; discovery file is removed on clean shutdown)",
        session.display(),
        server.addr()
    );
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn round_ms(ms: f64) -> f64 {
    (ms * 10.0).round() / 10.0
}

/// Time one JSON-RPC call: through a running `widevideo serve` endpoint when
/// the session has a live discovery file (what the GUI shell talks to), else
/// in-process through a fresh Host (the same path as `widevideo rpc`).
fn probe_call(
    session: &Path,
    method: &str,
    params: &Value,
    timeout_secs: u64,
) -> Result<(Value, f64, bool), String> {
    let started = Instant::now();
    if let Some(value) = server_rpc(session, method, params, timeout_secs)? {
        return Ok((value, started.elapsed().as_secs_f64() * 1000.0, true));
    }
    let host = Host::new(session).map_err(|e| format!("{}: {e}", session.display()))?;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let response = handle_json_rpc(&host, &request).unwrap_or(Value::Null);
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    if let Some(error) = response.get("error") {
        let message = error.get("message").and_then(Value::as_str).unwrap_or("rpc error");
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
        return Err(format!("{method}: {message} (code {code})"));
    }
    Ok((response.get("result").cloned().unwrap_or(Value::Null), elapsed, false))
}

fn cmd_perf(
    session: &Path,
    frame: i64,
    width: u32,
    frames: i64,
    skip_render: bool,
    json_out: bool,
) -> Result<(), String> {
    let mut transport = String::from("inprocess");
    let mut results = serde_json::Map::new();

    let (status, ms, used_ipc) = probe_call(session, "session.status", &json!({}), 120)?;
    if used_ipc {
        transport = String::from("ipc");
    }
    let revision = status["revision"].as_u64().unwrap_or(0);
    results.insert(
        "session.status".into(),
        json!({
            "ms": round_ms(ms),
            "revision": status["revision"],
            "duration_frames": status["duration_frames"],
        }),
    );

    let (inspect, ms, _) =
        probe_call(session, "timeline.inspect", &json!({ "playhead": frame }), 120)?;
    let tracks = inspect["tracks"].as_array().cloned().unwrap_or_default();
    let clip_count: usize = tracks
        .iter()
        .map(|t| t["clips"].as_array().map(|c| c.len()).unwrap_or(0))
        .sum();
    results.insert(
        "timeline.inspect".into(),
        json!({ "ms": round_ms(ms), "tracks": tracks.len(), "clips": clip_count }),
    );

    // Edit probe: trim the end of the first trimmable clip by one frame and
    // undo it immediately. Failing candidates are skipped (the session is
    // left untouched when a transaction is rejected).
    let mut edit_probed = false;
    let mut last_edit_error: Option<String> = None;
    'candidates: for track in &tracks {
        let track_id = track["id"].as_str().unwrap_or_default().to_string();
        let clips = track["clips"].as_array().cloned().unwrap_or_default();
        for clip in &clips {
            let clip_id = clip["id"].as_str().unwrap_or_default().to_string();
            let duration = clip["duration"].as_i64().unwrap_or(0);
            if clip_id.is_empty() || duration < 2 {
                continue;
            }
            let start = clip["start"].as_i64().unwrap_or(0);
            let source_in = clip["source_in"].as_i64().unwrap_or(0);
            let transaction = json!({
                "label": "perf trim",
                "actor": "perf",
                "base_revision": revision,
                "operations": [{
                    "op": "trim_clip",
                    "track_id": track_id,
                    "clip_id": clip_id,
                    "start": start,
                    "duration": duration - 1,
                    "source_in": source_in,
                }],
            });
            match probe_call(
                session,
                "edit.apply",
                &json!({ "transaction": transaction }),
                120,
            ) {
                Ok((outcome, apply_ms, _)) => {
                    results.insert(
                        "edit.apply.trim".into(),
                        json!({
                            "ms": round_ms(apply_ms),
                            "track": track_id,
                            "clip": clip_id,
                            "status": outcome["status"],
                        }),
                    );
                    let (undo, undo_ms, _) = probe_call(
                        session,
                        "edit.undo",
                        &json!({ "actor": "perf" }),
                        120,
                    )?;
                    results.insert(
                        "edit.undo".into(),
                        json!({ "ms": round_ms(undo_ms), "status": undo["status"] }),
                    );
                    if outcome["status"] == "committed"
                        && undo["status"] != "committed"
                    {
                        return Err(format!(
                            "perf trim commit could not be undone (status {}); session may be modified",
                            undo["status"]
                        ));
                    }
                    edit_probed = true;
                    break 'candidates;
                }
                Err(err) => {
                    last_edit_error = Some(err);
                }
            }
        }
    }
    if !edit_probed {
        results.insert(
            "edit.apply.trim".into(),
            json!({
                "skipped": true,
                "reason": last_edit_error.unwrap_or_else(|| "no clip with duration >= 2".into()),
            }),
        );
    }

    if skip_render {
        results.insert("preview.frame".into(), json!({ "skipped": true }));
        results.insert("preview.playback".into(), json!({ "skipped": true }));
    } else {
        let (still, ms, _) = probe_call(
            session,
            "preview.frame",
            &json!({
                "frame": frame,
                "out": "preview/perf-still.png",
                "proxies": true,
                "width": width,
            }),
            300,
        )?;
        let bytes = still["output"]
            .as_str()
            .and_then(|path| fs::metadata(path).ok())
            .map(|meta| meta.len())
            .unwrap_or(0);
        results.insert(
            "preview.frame".into(),
            json!({
                "ms": round_ms(ms),
                "frame": frame,
                "width": still["width"],
                "height": still["height"],
                "used_proxies": still["used_proxies"],
                "swapped_resources": still["swapped_resources"],
                "bytes": bytes,
                "output": still["output"],
            }),
        );

        let (playback, ms, _) = probe_call(
            session,
            "preview.playback",
            &json!({
                "start": frame,
                "frames": frames,
                "width": width.min(640),
                "audio": true,
                "proxies": true,
            }),
            300,
        )?;
        results.insert(
            "preview.playback".into(),
            json!({
                "ms": round_ms(ms),
                "start": frame,
                "frames": playback["frames"],
                "duration_ms": playback["duration_ms"],
                "used_proxies": playback["used_proxies"],
                "swapped_resources": playback["swapped_resources"],
                "audio_levels": playback["audio_levels"].is_object(),
                "output": playback["output"],
            }),
        );
    }

    let summary = json!({
        "session": session.display().to_string(),
        "transport": transport,
        "frame": frame,
        "width": width,
        "frames": frames,
        "results": Value::Object(results),
    });
    if json_out {
        print_json(&summary)?;
        return Ok(());
    }
    println!(
        "perf {} ({} transport, frame {}, still width {}, playback frames {})",
        session.display(),
        summary["transport"].as_str().unwrap_or("?"),
        frame,
        width,
        frames
    );
    for step in [
        "session.status",
        "timeline.inspect",
        "edit.apply.trim",
        "edit.undo",
        "preview.frame",
        "preview.playback",
    ] {
        let value = &summary["results"][step];
        if value.is_null() {
            continue;
        }
        if value["skipped"].as_bool() == Some(true) {
            println!("  {step:<20} skipped");
            continue;
        }
        if let Some(ms) = value["ms"].as_f64() {
            let mut extra = String::new();
            match step {
                "session.status" => {
                    extra = format!(
                        "rev {} duration {} frames",
                        value["revision"], value["duration_frames"]
                    );
                }
                "timeline.inspect" => {
                    extra = format!(
                        "{} tracks, {} clips",
                        value["tracks"], value["clips"]
                    );
                }
                "edit.apply.trim" => {
                    extra = format!(
                        "{}/{} status {}",
                        value["track"].as_str().unwrap_or("?"),
                        value["clip"].as_str().unwrap_or("?"),
                        value["status"].as_str().unwrap_or("?")
                    );
                }
                "preview.frame" => {
                    extra = format!(
                        "{}x{} proxies={} swapped={} {} bytes",
                        value["width"],
                        value["height"],
                        value["used_proxies"],
                        value["swapped_resources"],
                        value["bytes"]
                    );
                }
                "preview.playback" => {
                    extra = format!(
                        "{} frames, {} ms clip, proxies={} audio_levels={}",
                        value["frames"],
                        value["duration_ms"],
                        value["used_proxies"],
                        value["audio_levels"]
                    );
                }
                _ => {}
            }
            println!("  {step:<20} {:>9.1} ms  {}", ms, extra);
        }
    }
    Ok(())
}

fn cmd_rpc(session: &Path, method: &str, params: Option<&str>) -> Result<(), String> {
    let host = Host::new(session).map_err(|e| format!("{}: {e}", session.display()))?;
    let params = parse_params(params)?;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let response = handle_json_rpc(&host, &request).unwrap_or(Value::Null);
    let failed = response.get("error").is_some();
    println!(
        "{}",
        serde_json::to_string_pretty(&response).map_err(|e| e.to_string())?
    );
    if failed {
        return Err(format!("rpc method {method} failed"));
    }
    Ok(())
}

fn cmd_ipc_call(
    session: &Path,
    method: &str,
    params: Option<&str>,
    timeout_secs: u64,
) -> Result<(), String> {
    let params = parse_params(params)?;
    let discovery_path = session.join(widevideo_host::ipc::DISCOVERY_FILE);
    let text = fs::read_to_string(&discovery_path).map_err(|e| {
        format!(
            "no running server for {} ({}: {e}); start one with `widevideo serve {}`",
            session.display(),
            discovery_path.display(),
            session.display()
        )
    })?;
    let discovery: Discovery =
        serde_json::from_str(&text).map_err(|e| format!("invalid {}: {e}", discovery_path.display()))?;
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let stream = TcpStream::connect((discovery.host.as_str(), discovery.port))
        .map_err(|e| format!("failed to connect to {}:{}: {e}", discovery.host, discovery.port))?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|_| stream.set_write_timeout(Some(timeout)))
        .map_err(|e| format!("failed to configure socket: {e}"))?;
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);

    writeln!(writer, "{}", json!({ "token": discovery.token })).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let handshake: Value = serde_json::from_str(line.trim())
        .map_err(|e| format!("invalid handshake reply: {e}"))?;
    if handshake.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("IPC handshake rejected: {}", line.trim()));
    }

    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    writeln!(writer, "{request}").map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    line.clear();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    if line.trim().is_empty() {
        return Err("server closed the connection without a response".into());
    }
    let response: Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("invalid JSON-RPC response: {e}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&response).map_err(|e| e.to_string())?
    );
    if response.get("error").is_some() {
        return Err(format!("rpc method {method} failed"));
    }
    Ok(())
}

fn open_session(dir: &Path) -> Result<Session, String> {
    Session::open(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn cmd_session_new(
    dir: &Path,
    template: Option<String>,
    template_file: Option<PathBuf>,
    name: Option<String>,
    json_out: bool,
) -> Result<(), String> {
    let template = resolve_project_template(template, template_file)?;
    let project_name = name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(template.name.as_str());
    let session = widevideo_host::create_session_from_template(&template, project_name, dir)
        .map_err(|e| format!("failed to create session {} from template '{}': {e}", dir.display(), template.id))?;
    let status = session.status().map_err(|e| format!("{}: {e}", dir.display()))?;
    if json_out {
        let mut value = serde_json::to_value(&status).map_err(|e| e.to_string())?;
        value["template"] = json!(template.id);
        print_json(&value)?;
    } else {
        println!(
            "session ready: {} (from template {}, revision {}, {} track(s), {} frame(s))",
            dir.display(),
            template.id,
            status.revision,
            status.tracks.len(),
            status.duration_frames
        );
        let track_list: Vec<String> = status
            .tracks
            .iter()
            .map(|track| {
                format!(
                    "{} {} ({})",
                    track.id,
                    track.name,
                    match track.kind {
                        widevideo_core::TrackKind::Video => "video",
                        widevideo_core::TrackKind::Audio => "audio",
                    }
                )
            })
            .collect();
        println!("  tracks: {}", track_list.join(", "));
        if let Some(preset) = &template.render_preset {
            println!("  recommended render preset: {preset}");
        }
        println!("  working project: {}", session.working_path().display());
        println!(
            "  next: widevideo edit {} add-source --id s1 --resource <file> --length <frames>",
            dir.display()
        );
    }
    Ok(())
}

fn resolve_project_template(
    template: Option<String>,
    template_file: Option<PathBuf>,
) -> Result<widevideo_host::ProjectTemplate, String> {
    match (template, template_file) {
        (Some(name), None) => widevideo_host::lookup_project_template(&name),
        (name, Some(file)) => {
            let templates = widevideo_host::load_project_templates(&file)?;
            match name {
                Some(name) => {
                    let wanted = name.trim().to_ascii_lowercase().replace('_', "-");
                    templates
                        .into_iter()
                        .find(|t| t.id.trim().to_ascii_lowercase().replace('_', "-") == wanted)
                        .ok_or_else(|| {
                            format!("template file {} has no template '{name}'", file.display())
                        })
                }
                None => Ok(templates.into_iter().next().expect("non-empty template list")),
            }
        }
        (None, None) => Err("give --template NAME or --template-file FILE".into()),
    }
}

fn cmd_project_template_list(json_out: bool) -> Result<(), String> {
    let templates = widevideo_host::builtin_project_templates();
    if json_out {
        print_json(&json!({ "templates": templates }))?;
        return Ok(());
    }
    for template in templates {
        let mut tracks = Vec::new();
        let mut audio = 0usize;
        let mut video = 0usize;
        for track in &template.tracks {
            match track.kind {
                widevideo_core::TrackKind::Audio => {
                    audio += 1;
                    tracks.push(format!("a{audio} {}", track.name));
                }
                widevideo_core::TrackKind::Video => {
                    video += 1;
                    tracks.push(format!("v{video} {}", track.name));
                }
            }
        }
        println!(
            "{:<20} {:<32} {}x{} @ {}/{} fps  {} track(s): {}  [{}]",
            template.id,
            template.name,
            template.profile.width,
            template.profile.height,
            template.profile.frame_rate.num,
            template.profile.frame_rate.den,
            template.tracks.len(),
            tracks.join(", "),
            template.render_preset.as_deref().unwrap_or("no preset")
        );
        if !template.description.is_empty() {
            println!("  {}", template.description);
        }
    }
    Ok(())
}

fn cmd_project_template_save(
    session_dir: &Path,
    id: String,
    name: Option<String>,
    description: Option<String>,
    out: Option<PathBuf>,
    json_out: bool,
) -> Result<(), String> {
    let mut params = json!({ "id": id });
    if let Some(name) = &name {
        params["name"] = json!(name);
    }
    if let Some(description) = &description {
        params["description"] = json!(description);
    }
    let host = Host::new(session_dir).map_err(|e| format!("{}: {e}", session_dir.display()))?;
    let value = host
        .call("project.template.capture", params)
        .map_err(|e| e.message)?;
    let template: widevideo_host::ProjectTemplate = serde_json::from_value(value["template"].clone())
        .map_err(|e| format!("unexpected capture response: {e}"))?;
    let out = out.unwrap_or_else(|| {
        session_dir.join(format!("project-template-{}.json", template.id))
    });
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&template).map_err(|e| e.to_string())?;
    std::fs::write(&out, format!("{text}\n"))
        .map_err(|e| format!("failed to write {}: {e}", out.display()))?;
    if json_out {
        print_json(&json!({ "out": out.display().to_string(), "template": template }))?;
    } else {
        println!(
            "saved project template '{}' ({} track(s), {}x{} @ {}/{} fps) to {}",
            template.id,
            template.tracks.len(),
            template.profile.width,
            template.profile.height,
            template.profile.frame_rate.num,
            template.profile.frame_rate.den,
            out.display()
        );
        println!(
            "  use it: widevideo session new <dir> --template-file {} [--template {}]",
            out.display(),
            template.id
        );
    }
    Ok(())
}

fn cmd_session_init(project: &Path, dir: &Path, json: bool) -> Result<(), String> {
    let session = Session::init(project, dir).map_err(|e| {
        format!(
            "failed to create session {} from {}: {e}",
            dir.display(),
            project.display()
        )
    })?;
    let status = session.status().map_err(|e| format!("{}: {e}", dir.display()))?;
    if json {
        print_json(&status)?;
    } else {
        println!(
            "session ready: {} (from {}, revision {}, {} track(s), {} frame(s))",
            dir.display(),
            project.display(),
            status.revision,
            status.tracks.len(),
            status.duration_frames
        );
        println!("  working project: {}", session.working_path().display());
        println!("  next: widevideo edit {} split --track v1 --clip <id> --at <frame> --new-id <id>", dir.display());
    }
    Ok(())
}

fn cmd_session_status(dir: &Path, json: bool) -> Result<(), String> {
    let session = open_session(dir)?;
    let status = session.status().map_err(|e| format!("{}: {e}", dir.display()))?;
    if json {
        print_json(&status)?;
    } else {
        print_session_status(&status);
    }
    Ok(())
}

fn print_session_status(status: &SessionStatus) {
    println!("session: {}", status.session);
    println!(
        "  project: {} ({})  revision {}",
        status.name, status.project_id, status.revision
    );
    println!(
        "  profile: {}x{} @ {}/{} fps   duration: {} frames   zone: {}",
        status.profile.width,
        status.profile.height,
        status.profile.frame_rate.num,
        status.profile.frame_rate.den,
        status.duration_frames,
        match status.zone {
            Some(z) => format!("[{}, {})", z.start.get(), z.start.get() + z.duration.get()),
            None => "-".into(),
        }
    );
    println!(
        "  history: {} journal entr{}   undo {}{}",
        status.journal_entries,
        if status.journal_entries == 1 { "y" } else { "ies" },
        status.undo_depth,
        if status.redo_depth > 0 {
            format!("  redo {}", status.redo_depth)
        } else {
            String::new()
        }
    );
    println!(
        "  mode: {}   pending approvals: {}",
        status.mode.as_str(),
        status.pending_approvals
    );
    for source in &status.sources {
        println!(
            "    source {}  {} \"{}\"{}",
            source.id,
            source.service,
            source.caption.as_deref().unwrap_or(""),
            match source.length {
                Some(len) => format!("  {} frames", len.get()),
                None => String::new(),
            }
        );
    }
    for track in &status.tracks {
        let kind = match track.kind {
            widevideo_core::TrackKind::Video => "V",
            widevideo_core::TrackKind::Audio => "A",
        };
        println!(
            "    {} {} \"{}\"  {} clip(s)",
            kind,
            track.id,
            track.name,
            track.clips.len()
        );
        for clip in &track.clips {
            println!(
                "      clip {}  start={} duration={} source_in={} source={}",
                clip.id,
                clip.start.get(),
                clip.duration.get(),
                clip.source_in.get(),
                clip.source_id
                    .as_deref()
                    .or(clip.resource.as_deref())
                    .unwrap_or("-")
            );
        }
    }
}

fn cmd_session_history(dir: &Path, json: bool) -> Result<(), String> {
    let session = open_session(dir)?;
    let entries = session.history().map_err(|e| format!("{}: {e}", dir.display()))?;
    if json {
        print_json(&entries)?;
    } else if entries.is_empty() {
        println!("history is empty");
    } else {
        for entry in &entries {
            let kind = match entry.kind {
                EntryKind::Apply => "apply",
                EntryKind::Undo => "undo",
                EntryKind::Redo => "redo",
            };
            println!(
                "#{} {}  rev {} -> {}  {} [{}]",
                entry.seq, kind, entry.base_revision, entry.applied_revision, entry.label, entry.actor
            );
            for op in &entry.operations {
                println!("    + {}", describe_op(op));
            }
            for op in &entry.inverse_ops {
                println!("    undo via {}", describe_op(op));
            }
            if !entry.metadata.is_empty() {
                let meta: Vec<String> = entry
                    .metadata
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                println!("    metadata: {}", meta.join(", "));
            }
        }
    }
    Ok(())
}

fn cmd_session_save(dir: &Path, out: &Path, json: bool) -> Result<(), String> {
    let session = open_session(dir)?;
    let saved: SaveResult = session
        .save(out)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    if json {
        print_json(&saved)?;
    } else {
        println!(
            "saved {} (revision {}, {} journal entries, {} bytes)",
            saved.output, saved.revision, saved.journal_entries, saved.bytes
        );
        if let Some(backup) = &saved.backup {
            println!("  previous contents kept at {backup}");
        }
    }
    Ok(())
}

fn cmd_session_control(
    dir: &Path,
    method: &str,
    params: Value,
    json: bool,
    describe: impl FnOnce(&Value) -> String,
) -> Result<(), String> {
    let host = Host::new(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let value = host
        .call(method, params)
        .map_err(|e| format!("{}: {} (code {})", dir.display(), e.message, e.code))?;
    if json {
        print_json(&value)
    } else {
        println!("{}", describe(&value));
        Ok(())
    }
}

fn missing_media_suffix(value: &Value) -> String {
    let missing: Vec<&str> = value["missing_media"]
        .as_array()
        .map(|list| list.iter().filter_map(|item| item.as_str()).collect())
        .unwrap_or_default();
    if missing.is_empty() {
        String::new()
    } else {
        format!("  (missing media: {})", missing.join(", "))
    }
}

fn cmd_session_restore_archive(archive: &Path, out: &Path, json: bool) -> Result<(), String> {
    let (session, result) = widevideo_host::restore_archive(archive, out)
        .map_err(|e| format!("{}: {e}", archive.display()))?;
    let status = session
        .status()
        .map_err(|e| format!("{}: {e}", out.display()))?;
    let mut value = serde_json::to_value(&result).map_err(|e| e.to_string())?;
    if let Some(object) = value.as_object_mut() {
        object.insert("status".into(), serde_json::to_value(&status).map_err(|e| e.to_string())?);
    }
    if json {
        print_json(&value)
    } else {
        println!(
            "restored {} as {} (revision {}, {} journal entries, {} media files){}",
            archive.display(),
            result.session,
            result.revision,
            result.journal_entries,
            result.media,
            missing_media_suffix(&value)
        );
        Ok(())
    }
}

fn cmd_edit(session_dir: &Path, actor: Option<&str>, json: bool, command: EditCommands) -> Result<(), String> {
    let session = open_session(session_dir)?;
    let actor_or_default = || actor.unwrap_or("cli").to_string();
    let map_err = |e: widevideo_host::HostError| format!("{}: {e}", session_dir.display());
    // Route edits through the shared control plane: human-looking actors commit
    // directly; AI-looking actors (agentâ€¦, mcpâ€¦, botâ€¦) follow the session mode
    // and may be queued for approval.
    let commit_tx = |tx: Transaction| -> Result<(), String> {
        let origin = widevideo_host::Origin::classify_actor(&tx.actor);
        let caller = widevideo_host::Caller {
            actor: tx.actor.clone(),
            origin,
            scopes: widevideo_host::Scope::ALL.to_vec(),
        };
        let host = Host::with_caller(session_dir, caller).map_err(map_err)?;
        let mut tx = tx;
        if origin == widevideo_host::Origin::Ai && tx.base_revision.is_none() {
            // Single CLI invocation: resolve the current revision so the
            // optimistic-concurrency check in the control plane still applies.
            let inspect = host
                .call("project.inspect", json!({}))
                .map_err(|e| format!("{}: {}", session_dir.display(), e.message))?;
            tx.base_revision = inspect["revision"].as_u64();
        }
        let value = host
            .call("edit.apply", json!({ "transaction": tx }))
            .map_err(|e| format!("{}: {}", session_dir.display(), e.message))?;
        let outcome: widevideo_host::ApplyOutcome =
            serde_json::from_value(value).map_err(|e| format!("unexpected apply response: {e}"))?;
        match outcome {
            widevideo_host::ApplyOutcome::Committed { commit } => finish_commit(commit, json),
            widevideo_host::ApplyOutcome::PendingApproval { approval } => {
                if json {
                    print_json(&approval)
                } else {
                    println!(
                        "pending approval {}: {} [requested by {}] rev {}",
                        approval.id, approval.reason, approval.requested_by, approval.base_revision
                    );
                    println!(
                        "  apply with: widevideo session approve {} {}",
                        session_dir.display(),
                        approval.id
                    );
                    Ok(())
                }
            }
        }
    };
    let clip_lookup = |track: &str, clip: &str| -> Result<Clip, String> {
        let state = session.state().map_err(map_err)?;
        let project = state.engine.project();
        let track_obj = project.sequence.track(track).ok_or_else(|| {
            format!(
                "unknown track {track}; tracks: {}",
                project
                    .sequence
                    .tracks
                    .iter()
                    .map(|t| t.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
        track_obj
            .clips
            .iter()
            .find(|c| c.id == clip)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "unknown clip {clip} on track {track}; clips: {}",
                    track_obj
                        .clips
                        .iter()
                        .map(|c| c.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    };

    let effect_lookup = |track: &str,
                         clip: Option<&str>,
                         effect_id: &str|
     -> Result<Effect, String> {
        let state = session.state().map_err(map_err)?;
        let project = state.engine.project();
        let track_obj = project
            .sequence
            .track(track)
            .ok_or_else(|| format!("unknown track {track}"))?;
        let effects: &[Effect] = match clip {
            Some(clip_id) => &track_obj
                .clips
                .iter()
                .find(|c| c.id == clip_id)
                .ok_or_else(|| format!("unknown clip {clip_id} on track {track}"))?
                .effects,
            None => &track_obj.effects,
        };
        effects
            .iter()
            .find(|e| e.id == effect_id)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "unknown effect {effect_id} on {track}/{}",
                    clip.unwrap_or("track")
                )
            })
    };
    let project_rate = || -> Result<FrameRate, String> {
        let state = session.state().map_err(map_err)?;
        Ok(state.engine.project().profile.frame_rate)
    };

    match command {
        EditCommands::Split {
            track,
            clip,
            at,
            new_id,
            label,
        } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("split {clip} at {at}")),
                actor_or_default(),
                vec![Operation::SplitClip {
                    track_id: track,
                    clip_id: clip,
                    at: Frame(at),
                    new_clip_id: new_id,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Move {
            clip,
            track,
            to_track,
            start,
            label,
        } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("move {clip} to {to_track}@{start}")),
                actor_or_default(),
                vec![Operation::MoveClip {
                    from_track: track,
                    clip_id: clip,
                    to_track,
                    start: Frame(start),
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Trim {
            track,
            clip,
            start,
            duration,
            source_in,
            label,
        } => {
            let clip_obj = clip_lookup(&track, &clip)?;
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("trim {clip}")),
                actor_or_default(),
                vec![Operation::TrimClip {
                    track_id: track,
                    clip_id: clip,
                    start: Frame(start.unwrap_or(clip_obj.start.get())),
                    duration: Frame(duration.unwrap_or(clip_obj.duration.get())),
                    source_in: Frame(source_in.unwrap_or(clip_obj.source_in.get())),
                }],
            );
            commit_tx(tx)
        }
        EditCommands::RippleTrim {
            track,
            clip,
            start,
            duration,
            source_in,
            label,
        } => {
            let clip_obj = clip_lookup(&track, &clip)?;
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("ripple-trim {clip}")),
                actor_or_default(),
                vec![Operation::RippleTrimClip {
                    track_id: track,
                    clip_id: clip,
                    start: Frame(start.unwrap_or(clip_obj.start.get())),
                    duration: Frame(duration.unwrap_or(clip_obj.duration.get())),
                    source_in: Frame(source_in.unwrap_or(clip_obj.source_in.get())),
                }],
            );
            commit_tx(tx)
        }
        EditCommands::AddClip {
            track,
            id,
            source,
            resource,
            start,
            duration,
            source_in,
            label,
        } => {
            let clip = new_clip(id.clone(), source, resource, start, duration, source_in)?;
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("add {id} to {track}")),
                actor_or_default(),
                vec![Operation::AddClip {
                    track_id: track,
                    clip,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::RemoveClip { track, clip, label } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("remove {clip} from {track}")),
                actor_or_default(),
                vec![Operation::RemoveClip {
                    track_id: track,
                    clip_id: clip,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Lift { track, clip, label } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("lift {clip} from {track}")),
                actor_or_default(),
                vec![Operation::LiftClip {
                    track_id: track,
                    clip_id: clip,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Extract { track, clip, label } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("extract {clip} from {track}")),
                actor_or_default(),
                vec![Operation::ExtractClip {
                    track_id: track,
                    clip_id: clip,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Insert {
            track,
            id,
            source,
            resource,
            start,
            duration,
            source_in,
            label,
        } => {
            let clip = new_clip(id.clone(), source, resource, start, duration, source_in)?;
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("insert {id} on {track}@{start}")),
                actor_or_default(),
                vec![Operation::InsertClip {
                    track_id: track,
                    clip,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Overwrite {
            track,
            id,
            source,
            resource,
            start,
            duration,
            source_in,
            label,
        } => {
            let clip = new_clip(id.clone(), source, resource, start, duration, source_in)?;
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("overwrite {id} on {track}@{start}")),
                actor_or_default(),
                vec![Operation::OverwriteClip {
                    track_id: track,
                    clip,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Duplicate {
            track,
            clip,
            new_id,
            to_track,
            start,
            label,
        } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("duplicate {clip} -> {new_id}")),
                actor_or_default(),
                vec![Operation::DuplicateClip {
                    track_id: track,
                    clip_id: clip,
                    new_clip_id: new_id,
                    to_track,
                    start: start.map(Frame),
                }],
            );
            commit_tx(tx)
        }
        EditCommands::ReorderTrack {
            track,
            to_index,
            label,
        } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("reorder {track} to {to_index}")),
                actor_or_default(),
                vec![Operation::ReorderTrack {
                    track_id: track,
                    to_index,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::SetTrackState {
            track,
            muted,
            hidden,
            locked,
            label,
        } => {
            if muted.is_none() && hidden.is_none() && locked.is_none() {
                return Err("give at least one of --muted, --hidden or --locked".into());
            }
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("set track state {track}")),
                actor_or_default(),
                vec![Operation::SetTrackState {
                    track_id: track,
                    muted,
                    hidden,
                    locked,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::JlCut {
            track,
            outgoing,
            incoming,
            frames,
            label,
        } => {
            let kind = if frames > 0 { "j-cut" } else { "l-cut" };
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("{kind} {outgoing}->{incoming} by {frames} frames")),
                actor_or_default(),
                vec![Operation::JlCut {
                    track_id: track,
                    outgoing_clip_id: outgoing,
                    incoming_clip_id: incoming,
                    frames,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::SetSpeed {
            track,
            clip,
            speed,
            label,
        } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("set speed {speed}x for {clip}")),
                actor_or_default(),
                vec![Operation::SetClipSpeed {
                    track_id: track,
                    clip_id: clip,
                    speed,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::SetSpeedRamp {
            track,
            clip,
            points,
            label,
        } => {
            let points = parse_speed_ramp_points(&points)?;
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("set speed ramp for {clip}")),
                actor_or_default(),
                vec![Operation::SetClipSpeedRamp {
                    track_id: track,
                    clip_id: clip,
                    points,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Grade {
            track,
            clip,
            preset,
            lift,
            gamma,
            gain,
            label,
        } => {
            let grade = match preset {
                Some(name) => lookup_preset(&name)
                    .ok_or_else(|| {
                        format!(
                            "unknown colour grade preset '{name}' (choose neutral, warm, cool, teal-orange, film-fade, high-contrast)"
                        )
                    })?
                    .grade,
                None => ColorGrade {
                    lift: parse_grade_triple(&lift, "--lift")?,
                    gamma: parse_grade_triple(&gamma, "--gamma")?,
                    gain: parse_grade_triple(&gain, "--gain")?,
                },
            };
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("set colour grade for {clip} on {track}")),
                actor_or_default(),
                vec![Operation::SetClipGrade {
                    track_id: track,
                    clip_id: clip,
                    grade,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Motion {
            track,
            clip,
            preset,
            zoom,
            center_x,
            center_y,
            label,
        } => {
            let motion = match preset {
                Some(name) => lookup_motion_preset(&name)
                    .ok_or_else(|| {
                        format!(
                            "unknown motion preset '{name}' (choose neutral, zoom-in, punch-in, zoom-out, left, right, top, bottom)"
                        )
                    })?
                    .motion,
                None => Motion {
                    zoom,
                    center_x,
                    center_y,
                },
            };
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("set motion for {clip} on {track}")),
                actor_or_default(),
                vec![Operation::SetClipMotion {
                    track_id: track,
                    clip_id: clip,
                    motion,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Lut {
            track,
            clip,
            file,
            clear,
            label,
        } => {
            if clear && file.is_some() {
                return Err("use either --file PATH or --clear, not both".to_string());
            }
            let path = if clear {
                String::new()
            } else {
                let raw = file.ok_or_else(|| "provide --file PATH or --clear".to_string())?;
                let raw_path = std::path::PathBuf::from(raw.trim());
                let absolute = if raw_path.is_absolute() {
                    raw_path
                } else {
                    std::env::current_dir()
                        .map_err(|err| format!("cannot resolve the LUT path: {err}"))?
                        .join(raw_path)
                };
                if !absolute.is_file() {
                    return Err(format!("LUT file not found: {}", absolute.display()));
                }
                validate_lut_path(&absolute.to_string_lossy())?
            };
            let tx = Transaction::new(
                label.unwrap_or_else(|| {
                    if path.is_empty() {
                        format!("clear LUT on {clip} ({track})")
                    } else {
                        format!("set LUT for {clip} on {track}")
                    }
                }),
                actor_or_default(),
                vec![Operation::SetClipLut {
                    track_id: track,
                    clip_id: clip,
                    path,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::SetTrackMix {
            track,
            gain_db,
            pan,
            label,
        } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("set track mix {track}")),
                actor_or_default(),
                vec![Operation::SetTrackMix {
                    track_id: track,
                    gain_db,
                    pan,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::AddTransition {
            id,
            service,
            from_track,
            to_track,
            params,
            disabled,
            label,
        } => {
            let mut map = std::collections::BTreeMap::new();
            for item in params {
                let (key, raw) = item
                    .split_once('=')
                    .ok_or_else(|| format!("--param expects KEY=VALUE, got {item:?}"))?;
                if key.is_empty() {
                    return Err(format!("--param has an empty key: {item:?}"));
                }
                map.insert(key.to_string(), parse_param_value(raw));
            }
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("add transition {id}")),
                actor_or_default(),
                vec![Operation::AddTransition {
                    transition: Transition {
                        id,
                        service,
                        from_track,
                        to_track,
                        params: map,
                        disabled,
                    },
                }],
            );
            commit_tx(tx)
        }
        EditCommands::UpdateTransition {
            id,
            service,
            from_track,
            to_track,
            params,
            clear_params,
            disabled,
            label,
        } => {
            if clear_params && !params.is_empty() {
                return Err("--clear-params cannot be combined with --param".into());
            }
            let state = session.state().map_err(map_err)?;
            let mut transition = state
                .engine
                .project()
                .sequence
                .transitions
                .iter()
                .find(|t| t.id == id)
                .cloned()
                .ok_or_else(|| format!("transition {id} not found"))?;
            if let Some(service) = service {
                transition.service = service;
            }
            if let Some(from) = from_track {
                transition.from_track = if from.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(from)
                };
            }
            if let Some(to) = to_track {
                transition.to_track = to;
            }
            if clear_params {
                transition.params.clear();
            } else if !params.is_empty() {
                transition.params = parse_effect_params(&params)?;
            }
            if let Some(disabled) = disabled {
                transition.disabled = disabled;
            }
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("update transition {id}")),
                actor_or_default(),
                vec![Operation::UpdateTransition { transition }],
            );
            commit_tx(tx)
        }
        EditCommands::RemoveTransition { id, label } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("remove transition {id}")),
                actor_or_default(),
                vec![Operation::RemoveTransition { transition_id: id }],
            );
            commit_tx(tx)
        }
        EditCommands::AddEffect {
            track,
            clip,
            id,
            service,
            params,
            keyframe_param,
            keyframes,
            disabled,
            range,
            label,
        } => {
            let rate = project_rate()?;
            let static_params = parse_effect_params(&params)?;
            let (anim_param, animation) = match (keyframes.as_deref(), keyframe_param) {
                (None | Some("none"), None) => (None, Vec::new()),
                (None | Some("none"), Some(_)) => {
                    return Err("--keyframe-param needs --keyframes".into())
                }
                (Some(_), None) => {
                    return Err(
                        "--keyframes needs --keyframe-param to name the animated parameter".into(),
                    )
                }
                (Some(raw), Some(param)) => {
                    (Some(param), parse_keyframes_arg(raw, rate)?)
                }
            };
            let in_range = match range.as_deref() {
                None | Some("none") => None,
                Some(raw) => parse_range_arg(raw)?,
            };
            let owner = clip.as_deref().unwrap_or("track");
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("add effect {id} on {track}/{owner}")),
                actor_or_default(),
                vec![Operation::AddEffect {
                    track_id: track,
                    clip_id: clip,
                    effect: Effect {
                        id: id.clone(),
                        service,
                        params: static_params,
                        keyframe_param: anim_param,
                        keyframes: animation,
                        disabled: disabled.unwrap_or(false),
                        in_range,
                    },
                }],
            );
            commit_tx(tx)
        }
        EditCommands::UpdateEffect {
            track,
            clip,
            id,
            params,
            keyframe_param,
            keyframes,
            disabled,
            range,
            label,
        } => {
            let rate = project_rate()?;
            let mut updated = effect_lookup(&track, clip.as_deref(), &id)?;
            if !params.is_empty() {
                updated.params = parse_effect_params(&params)?;
            }
            match (keyframes.as_deref(), keyframe_param) {
                (None, None) => {}
                (None, Some(_)) => return Err("--keyframe-param needs --keyframes".into()),
                (Some("none"), None) => {
                    updated.keyframe_param = None;
                    updated.keyframes = Vec::new();
                }
                (Some("none"), Some(_)) => {
                    return Err("--keyframe-param cannot be used with --keyframes none".into())
                }
                (Some(raw), param) => {
                    let param = param.or_else(|| updated.keyframe_param.clone()).ok_or_else(
                        || {
                            "--keyframes needs --keyframe-param to name the animated parameter"
                                .to_string()
                        },
                    )?;
                    updated.keyframe_param = Some(param);
                    updated.keyframes = parse_keyframes_arg(raw, rate)?;
                }
            }
            if let Some(disabled) = disabled {
                updated.disabled = disabled;
            }
            if let Some(raw) = range.as_deref() {
                updated.in_range = parse_range_arg(raw)?;
            }
            let owner = clip.as_deref().unwrap_or("track");
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("update effect {id} on {track}/{owner}")),
                actor_or_default(),
                vec![Operation::UpdateEffect {
                    track_id: track,
                    clip_id: clip,
                    effect: updated,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::RemoveEffect {
            track,
            clip,
            id,
            label,
        } => {
            let owner = clip.as_deref().unwrap_or("track");
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("remove effect {id} on {track}/{owner}")),
                actor_or_default(),
                vec![Operation::RemoveEffect {
                    track_id: track,
                    clip_id: clip,
                    effect_id: id,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::Snap {
            playhead,
            track,
            exclude_clip,
            near,
            tolerance,
        } => {
            if tolerance.is_some_and(|t| t < 0) {
                return Err("--tolerance must be non-negative".into());
            }
            let state = session.state().map_err(map_err)?;
            let query = SnapQuery {
                playhead: playhead.map(Frame),
                track_id: track,
                exclude_clip_id: exclude_clip,
                near: near.map(Frame),
                tolerance: tolerance.map(Frame),
            };
            let project = state.engine.project();
            let points = snap_points(project, &query);
            let nearest = nearest_snap(project, &query);
            if json {
                print_json(&json!({
                    "snap_points": points,
                    "nearest": nearest,
                }))?;
            } else {
                for point in &points {
                    println!("{:>6}  {:?}  {}", point.frame.get(), point.kind, describe_snap_point(point));
                }
                match nearest {
                    Some(point) => println!(
                        "nearest: {:>6}  {:?}  {}",
                        point.frame.get(),
                        point.kind,
                        describe_snap_point(&point)
                    ),
                    None => println!("nearest: (none within tolerance)"),
                }
            }
            Ok(())
        }
        EditCommands::AddMarker {
            id,
            frame,
            text,
            duration,
            category,
            color,
            label,
        } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("add marker {id} at {frame}")),
                actor_or_default(),
                vec![Operation::AddMarker {
                    marker: Marker {
                        id,
                        frame: Frame(frame),
                        text,
                        color,
                        category,
                        duration: duration.filter(|d| *d != 0).map(Frame),
                    },
                }],
            );
            commit_tx(tx)
        }
        EditCommands::UpdateMarker {
            id,
            frame,
            text,
            duration,
            category,
            color,
            label,
        } => {
            let state = session.state().map_err(map_err)?;
            let existing = state
                .engine
                .project()
                .markers
                .iter()
                .find(|m| m.id == id)
                .cloned()
                .ok_or_else(|| {
                    let known: Vec<&str> = state
                        .engine
                        .project()
                        .markers
                        .iter()
                        .map(|m| m.id.as_str())
                        .collect();
                    format!(
                        "unknown marker {id}; markers: {}",
                        if known.is_empty() { "(none)".into() } else { known.join(", ") }
                    )
                })?;
            let mut marker = existing;
            if let Some(frame) = frame {
                marker.frame = Frame(frame);
            }
            if let Some(text) = text {
                marker.text = text;
            }
            if let Some(duration) = duration {
                marker.duration = (duration != 0).then_some(Frame(duration));
            }
            if category.is_some() {
                marker.category = category;
                if let Some(color) = color {
                    marker.color = Some(color);
                }
            } else if let Some(color) = color {
                // A bare colour picks/creates a colour category instead of
                // keeping the marker's existing named category.
                marker.category = None;
                marker.color = Some(color);
            }
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("update marker {id}")),
                actor_or_default(),
                vec![Operation::UpdateMarker { marker }],
            );
            commit_tx(tx)
        }
        EditCommands::RemoveMarker { id, label } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("remove marker {id}")),
                actor_or_default(),
                vec![Operation::RemoveMarker { marker_id: id }],
            );
            commit_tx(tx)
        }
        EditCommands::AddTitle {
            id,
            track,
            frame,
            text,
            size,
            color,
            duration,
            clip_id,
            label,
        } => {
            let clip_id = clip_id.unwrap_or_else(|| format!("{id}-clip"));
            let title = Title {
                text: text.clone(),
                font_size: size,
                color,
            };
            let caption = text.lines().next().unwrap_or("Title").trim().chars().take(40).collect::<String>();
            let source = Source {
                id: id.clone(),
                service: widevideo_core::MLT_TITLE_SERVICE.to_string(),
                resource: String::new(),
                length: Some(Frame(duration.max(1))),
                caption: Some(if caption.is_empty() { "Title".into() } else { caption }),
                hash: None,
                extra: Default::default(),
                title: Some(title),
            };
            let clip = Clip {
                id: clip_id,
                source_id: Some(id.clone()),
                resource: None,
                start: Frame(frame),
                duration: Frame(duration),
                source_in: Frame::ZERO,
                speed: 1.0,
                effects: Vec::new(),
                label: None,
                color: None,
            };
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("add title {id} at {frame}")),
                actor_or_default(),
                vec![
                    Operation::AddSource { source },
                    Operation::AddClip { track_id: track, clip },
                ],
            );
            commit_tx(tx)
        }
        EditCommands::UpdateTitle {
            id,
            text,
            size,
            color,
            label,
        } => {
            let state = session.state().map_err(map_err)?;
            let existing = state
                .engine
                .project()
                .bin
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .ok_or_else(|| format!("unknown source {id}"))?;
            let mut title = existing
                .title
                .clone()
                .ok_or_else(|| format!("source {id} is not a title"))?;
            if let Some(text) = text {
                title.text = text;
            }
            if let Some(size) = size {
                title.font_size = size;
            }
            if let Some(color) = color {
                title.color = color;
            }
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("update title {id}")),
                actor_or_default(),
                vec![Operation::UpdateTitle {
                    source_id: id,
                    title,
                }],
            );
            commit_tx(tx)
        }
        EditCommands::AddSource {
            id,
            resource,
            service,
            length,
            caption,
            label,
        } => {
            let source = Source {
                id: id.clone(),
                service,
                resource,
                length: length.map(Frame),
                caption,
                hash: None,
                extra: Default::default(),
                title: None,
            };
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("add source {id}")),
                actor_or_default(),
                vec![Operation::AddSource { source }],
            );
            commit_tx(tx)
        }
        EditCommands::RemoveSource { id, label } => {
            let tx = Transaction::new(
                label.unwrap_or_else(|| format!("remove source {id}")),
                actor_or_default(),
                vec![Operation::RemoveSource { source_id: id }],
            );
            commit_tx(tx)
        }
        EditCommands::Undo => {
            let actor = actor_or_default();
            finish_commit(session.undo(&actor).map_err(map_err)?, json)
        }
        EditCommands::Redo => {
            let actor = actor_or_default();
            finish_commit(session.redo(&actor).map_err(map_err)?, json)
        }
        EditCommands::Apply { file, stdin } => {
            let mut tx = read_transaction(file.as_deref(), stdin)?;
            if let Some(actor) = actor {
                tx.actor = actor.to_string();
            }
            commit_tx(tx)
        }
        EditCommands::Propose { file, stdin } => {
            let mut tx = read_transaction(file.as_deref(), stdin)?;
            if let Some(actor) = actor {
                tx.actor = actor.to_string();
            }
            let proposal: Proposal = session.propose(&tx).map_err(map_err)?;
            if json {
                print_json(&proposal)?;
            } else {
                print_proposal(&proposal);
            }
            Ok(())
        }
    }
}

fn new_clip(
    id: String,
    source: Option<String>,
    resource: Option<String>,
    start: i64,
    duration: i64,
    source_in: i64,
) -> Result<Clip, String> {
    if source.is_some() == resource.is_some() {
        return Err("give exactly one of --source <bin id> or --resource <mlt resource>".into());
    }
    Ok(Clip {
        id,
        source_id: source,
        resource,
        start: Frame(start),
        duration: Frame(duration),
        source_in: Frame(source_in),
        speed: 1.0,
        effects: Vec::new(),
        label: None,
        color: None,
    })
}

/// CLI `--param key=value` values: booleans and numbers become typed
/// `ParamValue`s, everything else stays text.
fn parse_param_value(raw: &str) -> ParamValue {
    match raw {
        "true" => ParamValue::Bool(true),
        "false" => ParamValue::Bool(false),
        _ => match raw.trim().parse::<f64>() {
            Ok(number) if number.is_finite() => ParamValue::Number(number),
            _ => ParamValue::Text(raw.to_string()),
        },
    }
}

fn parse_effect_params(
    params: &[String],
) -> Result<std::collections::BTreeMap<String, ParamValue>, String> {
    let mut map = std::collections::BTreeMap::new();
    for item in params {
        let (key, raw) = item
            .split_once('=')
            .ok_or_else(|| format!("--param expects KEY=VALUE, got {item:?}"))?;
        if key.is_empty() {
            return Err(format!("--param has an empty key: {item:?}"));
        }
        map.insert(key.to_string(), parse_param_value(raw));
    }
    Ok(map)
}

/// Parse `--keyframes`: `frame=value[marker]` entries separated by `;`.
/// Frames are in the effect's model coordinates (clip-relative for clip
/// effects, timeline frames for track effects).
fn parse_keyframes_arg(raw: &str, rate: FrameRate) -> Result<Vec<Keyframe>, String> {
    if raw.trim().eq_ignore_ascii_case("none") || raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let keyframes = parse_keyframe_string(raw, rate, Frame::ZERO)
        .map_err(|e| format!("--keyframes: {e}"))?;
    if keyframes.is_empty() {
        return Err("--keyframes is empty; use `none` to clear animation".into());
    }
    Ok(keyframes)
}

/// Parse `--range START:END` (end exclusive) or `none`.
fn parse_range_arg(raw: &str) -> Result<Option<TimeRange>, String> {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let (start, end) = raw
        .split_once(':')
        .ok_or_else(|| format!("--range expects START:END or none, got {raw:?}"))?;
    let parse = |s: &str| {
        s.trim()
            .parse::<i64>()
            .map_err(|_| format!("--range has a non-integer bound {s:?}"))
    };
    let start = parse(start)?;
    let end = parse(end)?;
    if start < 0 {
        return Err("--range start must be non-negative".into());
    }
    if end <= start {
        return Err("--range end must be greater than start".into());
    }
    Ok(Some(TimeRange::new(Frame(start), Frame(end - start))))
}

fn describe_snap_point(point: &widevideo_core::SnapPoint) -> String {
    let mut parts = Vec::new();
    if let Some(track) = &point.track_id {
        parts.push(format!("track {track}"));
    }
    if let Some(clip) = &point.clip_id {
        parts.push(format!("clip {clip}"));
    }
    if let Some(marker) = &point.marker_id {
        parts.push(format!("marker {marker}"));
    }
    parts.join(", ")
}

fn finish_commit(commit: CommitResult, json: bool) -> Result<(), String> {
    if json {
        print_json(&commit)
    } else {
        let entry = &commit.entry;
        let kind = match entry.kind {
            EntryKind::Apply => "applied",
            EntryKind::Undo => "undo",
            EntryKind::Redo => "redo",
        };
        println!(
            "rev {} ({}): {} [{}]  undo:{} redo:{}  duration:{} frames",
            entry.applied_revision,
            kind,
            entry.label,
            entry.actor,
            commit.undo_depth,
            commit.redo_depth,
            commit.duration_frames
        );
        println!(
            "  journal #{}: {} op(s) applied, {} inverse op(s)",
            entry.seq,
            entry.operations.len(),
            entry.inverse_ops.len()
        );
        for op in &entry.inverse_ops {
            println!("    undo via {}", describe_op(op));
        }
        Ok(())
    }
}

fn print_proposal(proposal: &Proposal) {
    if proposal.valid {
        println!(
            "valid: {} [{}] against revision {} ({} op(s), {} inverse op(s))",
            proposal.label,
            proposal.actor,
            proposal.current_revision,
            proposal.operations.len(),
            proposal.inverse_ops.len()
        );
        for op in &proposal.inverse_ops {
            println!("    undo via {}", describe_op(op));
        }
        if let Some(diff) = &proposal.diff {
            if diff.duration_before != diff.duration_after {
                println!(
                    "    duration: {} -> {} frames",
                    diff.duration_before, diff.duration_after
                );
            }
            for track in &diff.tracks {
                println!(
                    "    track {}: +{} -{} ~{} clip(s)",
                    track.track_id,
                    track.clips_added.len(),
                    track.clips_removed.len(),
                    track.clips_changed.len()
                );
                for change in &track.clips_changed {
                    println!(
                        "      ~ {} ({})",
                        change.clip_id,
                        change.changed.join(", ")
                    );
                }
            }
            if !diff.markers_added.is_empty()
                || !diff.markers_removed.is_empty()
                || !diff.markers_changed.is_empty()
            {
                println!(
                    "    markers: +{} -{} ~{}",
                    diff.markers_added.len(),
                    diff.markers_removed.len(),
                    diff.markers_changed.len()
                );
            }
            if !diff.affected_ranges.is_empty() {
                let ranges: Vec<String> = diff
                    .affected_ranges
                    .iter()
                    .map(|range| {
                        format!("[{}, {})", range.start.get(), range.end().get())
                    })
                    .collect();
                println!("    affected frames: {}", ranges.join(", "));
            }
            for warning in &diff.warnings {
                println!("    warning: {warning}");
            }
        }
    } else {
        println!(
            "invalid: {} [{}] against revision {}: {}",
            proposal.label,
            proposal.actor,
            proposal.current_revision,
            proposal.error.as_deref().unwrap_or("unknown error")
        );
    }
}

fn read_transaction(file: Option<&Path>, stdin: bool) -> Result<Transaction, String> {
    let text = match (file, stdin) {
        (Some(_), true) => return Err("use either --file or --stdin, not both".into()),
        (Some(path), false) => read_text(path)?,
        (None, true) => {
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|e| format!("failed to read transaction from stdin: {e}"))?;
            buffer
        }
        (None, false) => return Err("provide a transaction with --file <path> or --stdin".into()),
    };
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("invalid transaction JSON: {e}"))
}

fn describe_op(op: &Operation) -> String {
    match op {
        Operation::AddTrack { track } => format!("add-track {} ({:?})", track.id, track.kind),
        Operation::RemoveTrack { track_id } => format!("remove-track {track_id}"),
        Operation::RestoreTrack { index, track } => {
            format!("restore-track {} at {index}", track.id)
        }
        Operation::AddClip { track_id, clip } => format!(
            "add-clip {} on {track_id} start={} duration={} source_in={}",
            clip.id,
            clip.start.get(),
            clip.duration.get(),
            clip.source_in.get()
        ),
        Operation::RemoveClip { track_id, clip_id } => format!("remove-clip {clip_id} from {track_id}"),
        Operation::LiftClip { track_id, clip_id } => format!("lift-clip {clip_id} from {track_id}"),
        Operation::ExtractClip { track_id, clip_id } => {
            format!("extract-clip {clip_id} from {track_id}")
        }
        Operation::RippleTrimClip {
            track_id,
            clip_id,
            start,
            duration,
            source_in,
        } => format!(
            "ripple-trim-clip {clip_id} on {track_id} start={} duration={} source_in={}",
            start.get(),
            duration.get(),
            source_in.get()
        ),
        Operation::InsertClip { track_id, clip } => format!(
            "insert-clip {} on {track_id} at {} duration={}",
            clip.id,
            clip.start.get(),
            clip.duration.get()
        ),
        Operation::OverwriteClip { track_id, clip } => format!(
            "overwrite-clip {} on {track_id} at {} duration={}",
            clip.id,
            clip.start.get(),
            clip.duration.get()
        ),
        Operation::DuplicateClip {
            track_id,
            clip_id,
            new_clip_id,
            to_track,
            start,
        } => format!(
            "duplicate-clip {clip_id} on {track_id} -> {new_clip_id} on {} at {}",
            to_track.as_deref().unwrap_or(track_id),
            start
                .map(|s| format!("{}", s.get()))
                .unwrap_or_else(|| "default".into())
        ),
        Operation::ReorderTrack { track_id, to_index } => {
            format!("reorder-track {track_id} -> index {to_index}")
        }
        Operation::SetTrackState {
            track_id,
            muted,
            hidden,
            locked,
        } => {
            let mut flags = Vec::new();
            if let Some(v) = muted {
                flags.push(format!("muted={v}"));
            }
            if let Some(v) = hidden {
                flags.push(format!("hidden={v}"));
            }
            if let Some(v) = locked {
                flags.push(format!("locked={v}"));
            }
            format!("set-track-state {track_id} {}", flags.join(" "))
        }
        Operation::JlCut {
            track_id,
            outgoing_clip_id,
            incoming_clip_id,
            frames,
        } => format!("jl-cut {track_id} {outgoing_clip_id}->{incoming_clip_id} {frames:+}f"),
        Operation::SetClipSpeed {
            track_id,
            clip_id,
            speed,
        } => format!("set-speed {clip_id} on {track_id} to {speed}x"),
        Operation::SetClipSpeedRamp {
            track_id,
            clip_id,
            points,
        } => {
            let steps: Vec<String> = points
                .iter()
                .map(|p| format!("{}@{}x", p.at, p.speed))
                .collect();
            format!(
                "set-speed-ramp {clip_id} on {track_id} [{}]",
                steps.join(", ")
            )
        }
        Operation::SetClipGrade {
            track_id,
            clip_id,
            grade,
        } => format!(
            "grade {clip_id} on {track_id} (lift {:.3}/{:.3}/{:.3}, gamma {:.3}/{:.3}/{:.3}, gain {:.3}/{:.3}/{:.3})",
            grade.lift[0],
            grade.lift[1],
            grade.lift[2],
            grade.gamma[0],
            grade.gamma[1],
            grade.gamma[2],
            grade.gain[0],
            grade.gain[1],
            grade.gain[2]
        ),
        Operation::SetClipMotion {
            track_id,
            clip_id,
            motion,
        } => format!(
            "motion {clip_id} on {track_id} (zoom {:.3}x at {:.3}/{:.3})",
            motion.zoom, motion.center_x, motion.center_y
        ),
        Operation::SetClipLut {
            track_id,
            clip_id,
            path,
        } => {
            if path.trim().is_empty() {
                format!("clear-lut {clip_id} on {track_id}")
            } else {
                format!("lut {clip_id} on {track_id} ({})", path.trim())
            }
        }
        Operation::SetTrackMix {
            track_id,
            gain_db,
            pan,
        } => {
            let mut parts = Vec::new();
            if let Some(value) = gain_db {
                parts.push(format!("gain={value}dB"));
            }
            if let Some(value) = pan {
                parts.push(format!("pan={value}"));
            }
            format!("set-track-mix {track_id} {}", parts.join(" "))
        }
        Operation::AddTransition { transition } => format!(
            "add-transition {} ({}) {} -> {}",
            transition.id,
            transition.service,
            transition.from_track.as_deref().unwrap_or("background"),
            transition.to_track
        ),
        Operation::UpdateTransition { transition } => format!(
            "update-transition {} ({}) {} -> {}{}",
            transition.id,
            transition.service,
            transition.from_track.as_deref().unwrap_or("background"),
            transition.to_track,
            if transition.disabled { " disabled" } else { "" }
        ),
        Operation::RemoveTransition { transition_id } => {
            format!("remove-transition {transition_id}")
        }
        Operation::RestoreTransition { index, transition } => {
            format!("restore-transition {} ({}) at {index}", transition.id, transition.service)
        }
        Operation::ReplaceClip { track_id, clip } => format!(
            "replace-clip {} on {track_id} start={} duration={} source_in={}",
            clip.id,
            clip.start.get(),
            clip.duration.get(),
            clip.source_in.get()
        ),
        Operation::MoveClip {
            from_track,
            clip_id,
            to_track,
            start,
        } => format!("move-clip {clip_id} {from_track} -> {to_track}@{start}"),
        Operation::MoveClips { moves } => {
            let parts: Vec<String> = moves
                .iter()
                .map(|mv| {
                    format!(
                        "{} {} -> {}@{}",
                        mv.clip_id, mv.from_track, mv.to_track, mv.start
                    )
                })
                .collect();
            format!("move-clips [{}]", parts.join(", "))
        }
        Operation::TrimClip {
            track_id,
            clip_id,
            start,
            duration,
            source_in,
        } => format!(
            "trim-clip {clip_id} on {track_id} start={} duration={} source_in={}",
            start.get(),
            duration.get(),
            source_in.get()
        ),
        Operation::SplitClip {
            track_id,
            clip_id,
            at,
            new_clip_id,
        } => format!("split-clip {clip_id} on {track_id} at {at} -> {new_clip_id}"),
        Operation::AddEffect {
            track_id,
            clip_id,
            effect,
        } => format!(
            "add-effect {} ({}) on {track_id}/{}",
            effect.id,
            effect.service,
            clip_id.as_deref().unwrap_or("track")
        ),
        Operation::UpdateEffect {
            track_id,
            clip_id,
            effect,
        } => format!(
            "update-effect {} ({}) on {track_id}/{}{}{}",
            effect.id,
            effect.service,
            clip_id.as_deref().unwrap_or("track"),
            effect
                .keyframe_param
                .as_deref()
                .map(|p| format!(" animates {p} ({} key(s))", effect.keyframes.len()))
                .unwrap_or_default(),
            if effect.disabled { " disabled" } else { "" }
        ),
        Operation::RemoveEffect {
            track_id,
            clip_id,
            effect_id,
        } => format!(
            "remove-effect {effect_id} on {track_id}/{}",
            clip_id.as_deref().unwrap_or("track")
        ),
        Operation::AddMarker { marker } => format!(
            "add-marker {} at {} ({}){}",
            marker.id,
            marker.frame,
            marker.category.as_deref().unwrap_or("default category"),
            marker
                .duration
                .map(|d| format!(" for {d} frames"))
                .unwrap_or_default()
        ),
        Operation::UpdateMarker { marker } => format!(
            "update-marker {} -> frame {} text {:?} ({}){}",
            marker.id,
            marker.frame,
            marker.text,
            marker.category.as_deref().unwrap_or("default category"),
            marker
                .duration
                .map(|d| format!(" for {d} frames"))
                .unwrap_or_default()
        ),
        Operation::RemoveMarker { marker_id } => format!("remove-marker {marker_id}"),
        Operation::AddSource { source } => match &source.title {
            Some(title) => format!(
                "add-title-source {} {:?} ({} px, {})",
                source.id, title.text, title.font_size, title.color
            ),
            None => format!("add-source {} ({})", source.id, source.resource),
        },
        Operation::UpdateTitle { source_id, title } => format!(
            "update-title {source_id} {:?} ({} px, {})",
            title.text, title.font_size, title.color
        ),
        Operation::SetSourceMetadata {
            source_id,
            favorite,
            keywords,
        } => format!(
            "set-source-metadata {source_id} favorite={favorite} keywords={:?}",
            keywords
        ),
        Operation::RemoveSource { source_id } => format!("remove-source {source_id}"),
        Operation::RestoreSource { source, .. } => {
            format!("restore-source {} ({})", source.id, source.resource)
        }
        Operation::SetZone { zone } => match zone {
            Some(z) => format!(
                "set-zone [{}, {})",
                z.start.get(),
                z.start.get() + z.duration.get()
            ),
            None => "clear-zone".into(),
        },
        Operation::SetProfile { profile } => format!(
            "set-profile {}x{} @ {}/{} fps {} colorspace {}",
            profile.width,
            profile.height,
            profile.frame_rate.num,
            profile.frame_rate.den,
            if profile.progressive { "progressive" } else { "interlaced" },
            profile.colorspace
        ),
    }
}


fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))
}

fn parse_xml(path: &Path) -> Result<String, String> {
    let xml = read_text(path)?;
    // Strip a UTF-8 BOM if a KDE tool wrote one.
    Ok(xml.trim_start_matches('\u{feff}').to_string())
}

fn cmd_inspect(file: &Path, json: bool) -> Result<(), String> {
    let xml = parse_xml(file)?;
    let info = inspect_kdenlive(&xml).map_err(|e| format!("{}: {e}", file.display()))?;
    if json {
        print_json(&info)?;
    } else {
        print_inspection(file, &info);
    }
    Ok(())
}

fn print_inspection(file: &Path, info: &KdenliveInspection) {
    println!("wide.video inspect: {}", file.display());
    println!(
        "  format: MLT {}  Kdenlive {}",
        info.mlt_version.as_deref().unwrap_or("?"),
        info.kdenlive.kdenlive_version.as_deref().unwrap_or("?")
    );
    println!(
        "  profile: {}x{} @ {}/{} fps ({:.3}), {}, colorspace {}",
        info.profile.width,
        info.profile.height,
        info.profile.frame_rate_num,
        info.profile.frame_rate_den,
        info.profile.fps,
        if info.profile.progressive { "progressive" } else { "interlaced" },
        info.profile.colorspace
    );
    println!(
        "  master tractor: {}  sequence: {}  duration: {}",
        info.master_tractor.as_deref().unwrap_or("-"),
        info.sequence_tractor.as_deref().unwrap_or("-"),
        info.timeline
            .duration_frames
            .map(|f| format!("{f} frames"))
            .unwrap_or_else(|| "-".into())
    );
    println!(
        "  timeline: {} track(s), {} clip(s)",
        info.timeline.tracks.len(),
        info.counts.timeline_clips
    );
    for track in &info.timeline.tracks {
        let kind = match track.kind {
            widevideo_core::TrackKind::Video => "V",
            widevideo_core::TrackKind::Audio => "A",
        };
        println!(
            "    {} [{}]  {} clip(s), {} frames  playlists: {}",
            kind,
            track.producer,
            track.clip_count,
            track.duration_frames,
            if track.playlist_ids.is_empty() {
                "-".into()
            } else {
                track.playlist_ids.join(",")
            }
        );
        for clip in &track.clips {
            println!(
                "      clip {}  start={} duration={} source=[{}, {}]",
                clip.id.as_deref().unwrap_or("-"),
                clip.start,
                clip.duration.map(|d| d.to_string()).unwrap_or_else(|| "?".into()),
                clip.in_frame.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
                clip.out_frame.map(|v| v.to_string()).unwrap_or_else(|| "?".into())
            );
        }
    }
    println!(
        "  objects: {} producers, {} chains, {} playlists, {} tractors, {} filters, {} transitions",
        info.counts.producers,
        info.counts.chains,
        info.counts.playlists,
        info.counts.tractors,
        info.counts.filters,
        info.counts.transitions
    );
    if !info.missing_media.is_empty() {
        println!("  missing media: {}", info.missing_media.len());
        for path in info.missing_media.iter().take(5) {
            println!("    - {path}");
        }
    }
    for warning in &info.warnings {
        println!("  warning: {warning}");
    }
}

#[derive(Serialize)]
struct ValidationReport {
    valid: bool,
    errors: Vec<String>,
    warnings: Vec<String>,
    counts: Option<widevideo_project::inspect::Counts>,
}

fn cmd_validate(file: &Path, json: bool) -> Result<(), String> {
    let xml = parse_xml(file)?;
    let report = validate_project_xml(&xml);
    if json {
        print_json(&report)?;
    } else {
        println!(
            "{}: {}",
            file.display(),
            if report.valid { "valid" } else { "invalid" }
        );
        for err in &report.errors {
            println!("  error: {err}");
        }
        for warning in &report.warnings {
            println!("  warning: {warning}");
        }
        if let Some(counts) = &report.counts {
            println!(
                "  {} timeline track(s), {} clip(s), {} filter(s), {} transition(s)",
                counts.timeline_tracks,
                counts.timeline_clips,
                counts.filters,
                counts.transitions
            );
        }
    }
    if report.valid {
        Ok(())
    } else {
        Err(format!("{} failed validation", file.display()))
    }
}

fn validate_project_xml(xml: &str) -> ValidationReport {
    let info = match inspect_kdenlive(xml) {
        Ok(info) => info,
        Err(err) => {
            return ValidationReport {
                valid: false,
                errors: vec![err.to_string()],
                warnings: Vec::new(),
                counts: None,
            };
        }
    };
    let mut errors = Vec::new();
    if info.profile.width == 0 || info.profile.height == 0 {
        errors.push("profile width/height must be non-zero".into());
    }
    if info.profile.frame_rate_num == 0 || info.profile.frame_rate_den == 0 {
        errors.push("profile frame rate is invalid".into());
    }
    if info.master_tractor.is_none() {
        errors.push("no master tractor found".into());
    }
    if info.timeline.tracks.is_empty() {
        errors.push("master tractor has no timeline tracks".into());
    }
    for track in &info.timeline.tracks {
        for clip in &track.clips {
            if let Some(duration) = clip.duration {
                if duration < 0 {
                    errors.push(format!(
                        "clip {} on track {} has negative duration",
                        clip.id.as_deref().unwrap_or("-"),
                        track.producer
                    ));
                }
            }
        }
    }
    ValidationReport {
        valid: errors.is_empty(),
        errors,
        warnings: info.warnings,
        counts: Some(info.counts),
    }
}

fn cmd_roundtrip(input: &Path, output: &Path) -> Result<(), String> {
    let xml = parse_xml(input)?;
    let result = roundtrip(&xml).map_err(|e| format!("{}: {e}", input.display()))?;
    if !result.canonical_equal {
        return Err(format!(
            "round-trip changed canonical XML for {}; refusing to write {}",
            input.display(),
            output.display()
        ));
    }
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
    }
    fs::write(output, result.xml.as_bytes())
        .map_err(|e| format!("failed to write {}: {e}", output.display()))?;
    println!(
        "roundtrip ok: {} -> {} (canonical XML identical)",
        input.display(),
        output.display()
    );
    Ok(())
}

fn cmd_xml_diff(left: &Path, right: &Path) -> Result<(), String> {
    let left_canon = canonicalize(&parse_xml(left)?)
        .map_err(|e| format!("{}: {e}", left.display()))?;
    let right_canon = canonicalize(&parse_xml(right)?)
        .map_err(|e| format!("{}: {e}", right.display()))?;
    if left_canon == right_canon {
        println!("identical: canonical XML matches");
        return Ok(());
    }
    let diff = TextDiff::from_lines(&left_canon, &right_canon);
    print!(
        "{}",
        diff.unified_diff()
            .context_radius(3)
            .header(&left.display().to_string(), &right.display().to_string())
    );
    Err("canonical XML differs".into())
}


fn cmd_render(
    project: &Path,
    out: &Path,
    start: i64,
    frames: i64,
    preset: &str,
    crf: u32,
    melt_arg: Option<PathBuf>,
    ffprobe_arg: Option<PathBuf>,
    no_audio: bool,
    json: bool,
) -> Result<(), String> {
    let mut options = widevideo_host::RenderOptions::new(out);
    options.start = start;
    options.frames = frames;
    options.preset = preset.to_string();
    options.crf = crf;
    options.melt = melt_arg;
    options.ffprobe = ffprobe_arg;
    options.no_audio = no_audio;
    let result = widevideo_host::render_project(project, &options).map_err(|e| e.to_string())?;
    if json {
        print_json(&result)?;
    } else {
        println!(
            "rendered {} frame(s) [{}..={}] -> {} ({} bytes, {} ms)",
            result.frames,
            result.start,
            result.end_inclusive,
            result.output,
            result.output_bytes,
            result.elapsed_ms
        );
        if let Some(summary) = &result.profile_summary {
            println!("  {}", summary.summary_line());
        }
    }
    Ok(())
}

fn cmd_compare(
    reference: &Path,
    candidate: &Path,
    ffmpeg: Option<PathBuf>,
    ffprobe: Option<PathBuf>,
    json: bool,
) -> Result<(), String> {
    let report = widevideo_host::compare_media(reference, candidate, ffmpeg, ffprobe)
        .map_err(|e| e.to_string())?;
    if json {
        print_json(&report)?;
    } else {
        println!("reference: {}", report.reference.summary_line());
        println!("candidate: {}", report.candidate.summary_line());
        println!(
            "  duration delta: {} s",
            report
                .duration_delta_s
                .map(|d| format!("{d:+.3}"))
                .unwrap_or_else(|| "?".into())
        );
        println!(
            "  resolution match: {}  frame-rate match: {}  frame-count match: {}",
            report.resolution_match, report.frame_rate_match, report.video_frames_match
        );
        println!(
            "  video PSNR: {}",
            if report.identical_file_bytes {
                "inf (identical bytes)".into()
            } else if report.video_psnr_infinite {
                "inf (pixel-identical video)".into()
            } else {
                match report.video_psnr_db {
                    Some(v) => format!("{v:.2} dB"),
                    None => "n/a".into(),
                }
            }
        );
    }
    Ok(())
}
fn print_json<T: Serialize>(value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    println!("{text}");
    Ok(())
}
