//! Render presets and the per-session render queue.
//!
//! The queue is a small JSON file (`<session>/render-queue.json`) so it
//! survives crashes and can be driven by the desktop shell, the CLI
//! (`widevideo queue <session>`) or an AI client over RPC. Jobs are executed
//! one at a time by `render.run_next`; each run renders through `melt` with
//! the same code path as an immediate `render.start`.
//!
//! Every job records the project revision it was enqueued against, the
//! immutable `.kdenlive` snapshot taken at that moment (the snapshot file
//! lives in the session directory, named `render-snapshot-*.kdenlive`) and the
//! pinned render plan and project profile captured in the same step. The
//! worker renders that snapshot using those pinned values, never the session's
//! later state, timeline edits or profile. Queue files written before
//! snapshots existed load with `revision`/`snapshot` as `None`; version 2
//! files load with `plan`/`profile` as `None`. Records missing either are
//! refused explicitly when claimed instead of rendering a different revision
//! or re-planning against live state.
//!
//! Cancelling a running job is decoupled from the queue file: `render.cancel`
//! drops a `render-cancel-<id>.flag` marker in the session directory (so it
//! never blocks on the session lock held by `render.run_next` nor races the
//! worker's queue writes). The worker polls that marker while melt encodes,
//! kills the process, cleans up partial output and records the job as
//! cancelled with `mark_cancelled`.

use crate::error::HostError;
use widevideo_core::Profile;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const QUEUE_FILE: &str = "render-queue.json";
/// Lock file held by the process currently executing a queue job. Liveness is
/// decided by the OS lock (released automatically on crash), so `render.queue`
/// / `render.status` can tell a live encode from a worker that died.
pub const WORKER_LOCK_FILE: &str = "render-worker.lock";
pub const WORKER_PID_FILE: &str = "render-worker.pid";
const STALE_ERROR: &str = "render worker stopped before the job finished";
/// Current queue file format. Version 2 added `revision` and `snapshot`;
/// version 3 added the pinned `plan` and `profile`; version 4 adds `progress`
/// and `cancel_requested`. Older files still load (the newer fields default
/// to `None` / `false`).
pub const QUEUE_VERSION: u32 = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RenderPreset {
    pub id: String,
    pub name: String,
    pub description: String,
    /// "mp4" or "png_sequence".
    pub format: String,
    /// x264 speed preset (ignored for image sequences).
    pub preset: String,
    pub crf: u32,
    pub audio: bool,
    /// Suggested file extension, including a frame pattern for sequences.
    pub extension: String,
    pub faststart: bool,
}

/// Built-in export presets. Explicit request parameters (`preset`, `crf`,
/// `no_audio`, `format`) override the preset when both are supplied.
pub fn presets() -> Vec<RenderPreset> {
    let mp4 = |id: &str, name: &str, description: &str, preset: &str, crf: u32| RenderPreset {
        id: id.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        format: "mp4".into(),
        preset: preset.to_string(),
        crf,
        audio: true,
        extension: "mp4".into(),
        faststart: true,
    };
    vec![
        mp4(
            "mp4_h264_master",
            "H.264 Master (small files)",
            "libx264 slow, CRF 18, AAC audio - archival quality MP4",
            "slow",
            18,
        ),
        mp4(
            "mp4_h264_high",
            "H.264 High Quality",
            "libx264 medium, CRF 20, AAC audio - default delivery MP4",
            "medium",
            20,
        ),
        mp4(
            "mp4_h264_web",
            "H.264 Web / Social",
            "libx264 fast, CRF 23, AAC audio - quick upload MP4",
            "fast",
            23,
        ),
        mp4(
            "mp4_h264_draft",
            "H.264 Fast Draft",
            "libx264 ultrafast, CRF 30 - fastest encode for review",
            "ultrafast",
            30,
        ),
        RenderPreset {
            id: "png_sequence".into(),
            name: "PNG Image Sequence".into(),
            description: "Numbered PNG frames (frame-%05d.png) for compositing".into(),
            format: "png_sequence".into(),
            preset: "png".into(),
            crf: 0,
            audio: false,
            extension: "frame-%05d.png".into(),
            faststart: false,
        },
    ]
}

pub fn find_preset(id: &str) -> Option<RenderPreset> {
    presets().into_iter().find(|preset| preset.id == id)
}

/// Fully planned render request captured with the snapshot when a job was
/// enqueued. The queue worker replays these exact values; it never re-plans
/// the request against live session state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PinnedRenderPlan {
    pub out: String,
    pub format: String,
    #[serde(default)]
    pub preset_id: Option<String>,
    pub preset: String,
    pub crf: u32,
    pub no_audio: bool,
    pub start: i64,
    pub frames: i64,
    pub faststart: bool,
    /// Draft dimensions chosen at enqueue time (only for draft jobs).
    #[serde(default)]
    pub draft_width: Option<u32>,
    #[serde(default)]
    pub draft_height: Option<u32>,
    /// Swap bin resources for their editing proxies in the render copy (draft
    /// exports and explicit `proxies: true`).
    #[serde(default)]
    pub proxies: bool,
}

/// Encode progress reported by the worker for a running job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobProgress {
    pub frames_done: i64,
    pub frames_total: i64,
    /// 0..=100.
    pub percent: u32,
    /// Unix time of the last update.
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderJob {
    pub id: String,
    /// queued | running | completed | failed | cancelled
    pub status: String,
    /// RPC method used when running the job ("render.start" or "render.draft").
    pub method: String,
    pub label: String,
    /// Normalised request parameters (absolute `out`, explicit `format`, ...).
    pub params: Value,
    pub out: String,
    pub format: String,
    #[serde(default)]
    pub preset_id: Option<String>,
    pub start: i64,
    pub frames: i64,
    /// Project revision captured when the job was enqueued. `None` only for
    /// legacy queue records written before snapshots existed.
    #[serde(default)]
    pub revision: Option<u64>,
    /// Immutable project snapshot taken at enqueue time, as a plain file name
    /// inside the session directory. `None` only for legacy queue records.
    #[serde(default)]
    pub snapshot: Option<String>,
    /// Planned parameters pinned in the same step as the snapshot. Execution
    /// uses these verbatim. `None` only for queue records written before plans
    /// were pinned (versions 1 and 2).
    #[serde(default)]
    pub plan: Option<PinnedRenderPlan>,
    /// Project profile pinned in the same step as the snapshot (used for
    /// draft sizing and frame rate). `None` only for legacy queue records.
    #[serde(default)]
    pub profile: Option<Profile>,
    /// Latest progress update while the job is (or was last) running.
    #[serde(default)]
    pub progress: Option<JobProgress>,
    /// True once cancellation of this job was requested (running jobs).
    #[serde(default)]
    pub cancel_requested: bool,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    pub error: Option<String>,
    pub result: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueueFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    jobs: Vec<RenderJob>,
}

impl Default for QueueFile {
    fn default() -> Self {
        Self {
            version: QUEUE_VERSION,
            next_id: 1,
            jobs: Vec::new(),
        }
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn queue_path(dir: &Path) -> PathBuf {
    dir.join(QUEUE_FILE)
}

/// Marker file dropped by `render.cancel` for a running job. Contains the
/// unix time the cancellation was requested.
fn cancel_flag_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("render-cancel-{id}.flag"))
}

fn remove_cancel_flag(dir: &Path, id: &str) {
    let _ = fs::remove_file(cancel_flag_path(dir, id));
}

/// Remove a queued job's immutable snapshot once the job reaches a terminal
/// state (completed, failed, cancelled). Only plain file names inside the
/// session directory are touched.
fn remove_snapshot(dir: &Path, snapshot: Option<&str>) {
    let Some(reference) = snapshot else { return };
    let relative = Path::new(reference);
    let mut components = relative.components();
    let plain = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    if reference.trim().is_empty() || !plain {
        return;
    }
    let _ = fs::remove_file(dir.join(relative));
}

fn worker_registry() -> &'static Mutex<HashSet<PathBuf>> {
    static REGISTRY: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashSet::new()))
}

fn worker_key(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

fn worker_registered(key: &Path) -> bool {
    worker_registry()
        .lock()
        .map(|set| set.contains(key))
        .unwrap_or(false)
}

/// Guard proving this process is the live render worker for a session. The
/// OS lock on `render-worker.lock` is released automatically if the process
/// dies; `render-worker.pid` carries the pid for display.
#[derive(Debug)]
pub struct WorkerGuard {
    key: PathBuf,
    file: Option<File>,
    pid_path: PathBuf,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            let _ = fs::remove_file(&self.pid_path);
        }
        if let Ok(mut set) = worker_registry().lock() {
            set.remove(&self.key);
        }
    }
}

/// Try to become the active render worker. Returns `Ok(None)` when another
/// worker (in this process or another) currently holds the worker slot.
pub fn try_acquire_worker(dir: &Path) -> Result<Option<WorkerGuard>, HostError> {
    let key = worker_key(dir);
    {
        let mut set = worker_registry()
            .lock()
            .map_err(|_| HostError::Session("render worker registry poisoned".into()))?;
        if set.contains(&key) {
            return Ok(None);
        }
        set.insert(key.clone());
    }
    let path = dir.join(WORKER_LOCK_FILE);
    let open = OpenOptions::new().read(true).write(true).create(true).open(&path);
    let file = match open {
        Ok(file) => file,
        Err(err) => {
            if let Ok(mut set) = worker_registry().lock() {
                set.remove(&key);
            }
            return Err(HostError::io(
                format!("failed to open {}", path.display()),
                err,
            ));
        }
    };
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            if let Ok(mut set) = worker_registry().lock() {
                set.remove(&key);
            }
            return Ok(None);
        }
        Err(TryLockError::Error(err)) => {
            if let Ok(mut set) = worker_registry().lock() {
                set.remove(&key);
            }
            return Err(HostError::io(
                format!("failed to lock {}", path.display()),
                err,
            ));
        }
    }
    let pid_path = dir.join(WORKER_PID_FILE);
    let _ = fs::write(&pid_path, format!("{}\n", std::process::id()));
    Ok(Some(WorkerGuard {
        key,
        file: Some(file),
        pid_path,
    }))
}

/// Whether a live worker currently holds the session's worker slot.
pub fn worker_active(dir: &Path) -> bool {
    let key = worker_key(dir);
    if worker_registered(&key) {
        return true;
    }
    let path = dir.join(WORKER_LOCK_FILE);
    let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(_) => false,
    }
}

/// Mark every `running` job in `queue` as failed (caller has established that
/// no live worker owns them), releasing snapshots and cancel markers.
fn fail_running_jobs(dir: &Path, queue: &mut QueueFile) -> Result<Vec<RenderJob>, HostError> {
    let mut failed = Vec::new();
    for job in &mut queue.jobs {
        if job.status == "running" {
            job.status = "failed".into();
            job.error = Some(STALE_ERROR.into());
            job.finished_at = Some(now_unix());
            job.progress = None;
            job.cancel_requested = false;
            remove_cancel_flag(dir, &job.id);
            failed.push(job.clone());
        }
    }
    if !failed.is_empty() {
        for job in &failed {
            remove_snapshot(dir, job.snapshot.as_deref());
        }
        save(dir, queue)?;
    }
    Ok(failed)
}

/// Mark jobs left `running` by a dead worker as failed, cleaning up their
/// snapshots and cancel markers. No-op while a live worker is encoding.
pub fn fail_stale_running(dir: &Path) -> Result<Vec<RenderJob>, HostError> {
    if worker_active(dir) {
        return Ok(Vec::new());
    }
    let mut queue = load(dir)?;
    fail_running_jobs(dir, &mut queue)
}

fn load(dir: &Path) -> Result<QueueFile, HostError> {
    let path = queue_path(dir);
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<QueueFile>(&text).map_err(|err| {
            HostError::Session(format!("corrupt render queue {}: {err}", path.display()))
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(QueueFile::default()),
        Err(err) => Err(HostError::io(
            format!("failed to read render queue {}", path.display()),
            err,
        )),
    }
}

fn save(dir: &Path, queue: &QueueFile) -> Result<(), HostError> {
    let text = serde_json::to_string_pretty(queue)
        .map_err(|err| HostError::Session(format!("failed to encode render queue: {err}")))?;
    let tmp = dir.join("render-queue.json.tmp");
    fs::write(&tmp, text).map_err(|err| HostError::io("failed to write render queue", err))?;
    fs::rename(&tmp, queue_path(dir))
        .map_err(|err| HostError::io("failed to replace render queue", err))?;
    Ok(())
}

/// Read-only view of the queue (safe to poll while a worker is encoding).
/// Running jobs whose cancel marker exists report `cancel_requested: true`
/// even before the worker has persisted the request.
pub fn list(dir: &Path) -> Result<Vec<RenderJob>, HostError> {
    let mut jobs = load(dir)?.jobs;
    for job in &mut jobs {
        if job.status == "running" && cancel_flag_path(dir, &job.id).exists() {
            job.cancel_requested = true;
        }
    }
    Ok(jobs)
}

/// Look up a single job by id.
pub fn get(dir: &Path, id: &str) -> Result<RenderJob, HostError> {
    list(dir)?
        .into_iter()
        .find(|job| job.id == id)
        .ok_or_else(|| HostError::Session(format!("render job '{id}' not found")))
}

pub struct NewJob {
    pub method: String,
    pub label: String,
    pub params: Value,
    pub out: String,
    pub format: String,
    pub preset_id: Option<String>,
    pub start: i64,
    pub frames: i64,
    pub revision: Option<u64>,
    pub snapshot: Option<String>,
    pub plan: Option<PinnedRenderPlan>,
    pub profile: Option<Profile>,
}

pub fn enqueue(dir: &Path, new: NewJob) -> Result<RenderJob, HostError> {
    let mut queue = load(dir)?;
    queue.version = QUEUE_VERSION;
    let id = format!("job-{}", queue.next_id.max(1));
    queue.next_id = queue.next_id.max(1) + 1;
    let job = RenderJob {
        id,
        status: "queued".into(),
        method: new.method,
        label: new.label,
        params: new.params,
        out: new.out,
        format: new.format,
        preset_id: new.preset_id,
        start: new.start,
        frames: new.frames,
        revision: new.revision,
        snapshot: new.snapshot,
        plan: new.plan,
        profile: new.profile,
        progress: None,
        cancel_requested: false,
        created_at: now_unix(),
        started_at: None,
        finished_at: None,
        error: None,
        result: None,
    };
    queue.jobs.push(job.clone());
    save(dir, &queue)?;
    Ok(job)
}

/// Cancel a queued job, or request cancellation of a running job. A running
/// job gets a cancel marker file; the worker notices it while encoding, kills
/// melt and calls `mark_cancelled`. Finished jobs are left untouched.
pub fn cancel(dir: &Path, id: &str) -> Result<RenderJob, HostError> {
    let mut queue = load(dir)?;
    let job = queue
        .jobs
        .iter_mut()
        .find(|job| job.id == id)
        .ok_or_else(|| HostError::Session(format!("render job '{id}' not found")))?;
    match job.status.as_str() {
        "queued" => {
            job.status = "cancelled".into();
            job.finished_at = Some(now_unix());
            job.error = Some("cancelled before rendering".into());
            let finished = job.clone();
            let snapshot = finished.snapshot.clone();
            save(dir, &queue)?;
            remove_snapshot(dir, snapshot.as_deref());
            Ok(finished)
        }
        "running" => {
            // Only the marker is written here: the running worker owns the
            // queue file and must not race with this call.
            fs::write(cancel_flag_path(dir, id), format!("{}\n", now_unix()))
                .map_err(|err| HostError::io("failed to write render cancel marker", err))?;
            job.cancel_requested = true;
            Ok(job.clone())
        }
        other => Err(HostError::Session(format!(
            "render job '{id}' is already {other}"
        ))),
    }
}

/// Whether cancellation of `id` has been requested (marker present).
pub fn cancel_requested(dir: &Path, id: &str) -> bool {
    cancel_flag_path(dir, id).exists()
}

fn plain_file_name(reference: &str) -> bool {
    let relative = Path::new(reference);
    let mut components = relative.components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn default_label(out: &str, start: i64, frames: i64) -> String {
    let name = Path::new(out)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| out.to_string());
    format!("{name} ({start}+{frames})")
}

/// Pick a `-copy` output path that is neither on disk nor used by another job
/// in the queue.
fn unique_copy_out(dir: &Path, out: &str, jobs: &[RenderJob]) -> String {
    let original = Path::new(out);
    let parent = original.parent().unwrap_or_else(|| Path::new(""));
    let file_name = original
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "render".to_string());
    let (stem, extension) = match file_name.rfind('.') {
        Some(index) if index > 0 => (&file_name[..index], &file_name[index..]),
        _ => (file_name.as_str(), ""),
    };
    let taken = |candidate: &str| {
        let path = Path::new(candidate);
        if path.exists() || (!path.is_absolute() && dir.join(path).exists()) {
            return true;
        }
        jobs.iter().any(|job| {
            job.out == candidate
                || job.params.get("out").and_then(Value::as_str) == Some(candidate)
                || job.plan.as_ref().is_some_and(|plan| plan.out == candidate)
        })
    };
    let mut counter = 1u32;
    loop {
        let suffix = if counter == 1 {
            "-copy".to_string()
        } else {
            format!("-copy-{counter}")
        };
        let candidate = parent
            .join(format!("{stem}{suffix}{extension}"))
            .display()
            .to_string();
        if !taken(&candidate) {
            return candidate;
        }
        counter += 1;
    }
}

/// Duplicate a queued job as a new queued job at the end of the queue. The
/// snapshot file is copied to a new plain name and the output path gets a
/// unique `-copy` suffix so both jobs can render without overwriting each
/// other.
pub fn duplicate(dir: &Path, id: &str) -> Result<RenderJob, HostError> {
    let mut queue = load(dir)?;
    let source = queue
        .jobs
        .iter()
        .find(|job| job.id == id)
        .cloned()
        .ok_or_else(|| HostError::Session(format!("render job '{id}' not found")))?;
    if source.status != "queued" {
        return Err(HostError::Session(format!(
            "render job '{id}' is {} and cannot be duplicated",
            source.status
        )));
    }
    queue.version = QUEUE_VERSION;
    let next = queue.next_id.max(1);
    let new_id = format!("job-{next}");
    queue.next_id = next + 1;
    let snapshot = match source.snapshot.as_deref() {
        Some(reference) => {
            if !plain_file_name(reference) {
                return Err(HostError::Session(format!(
                    "render job '{id}' snapshot reference '{reference}' is not a plain file name"
                )));
            }
            let target = format!("render-snapshot-{new_id}.kdenlive");
            fs::copy(dir.join(reference), dir.join(&target)).map_err(|err| {
                HostError::io(
                    format!(
                        "failed to copy project snapshot {}",
                        dir.join(reference).display()
                    ),
                    err,
                )
            })?;
            Some(target)
        }
        None => None,
    };
    let out = unique_copy_out(dir, &source.out, &queue.jobs);
    let mut params = source.params.clone();
    if let Some(object) = params.as_object_mut() {
        object.insert("out".into(), Value::String(out.clone()));
    }
    let mut plan = source.plan.clone();
    if let Some(plan) = plan.as_mut() {
        plan.out = out.clone();
    }
    let label = if source.label == default_label(&source.out, source.start, source.frames) {
        default_label(&out, source.start, source.frames)
    } else {
        format!("{} (copy)", source.label)
    };
    let job = RenderJob {
        id: new_id,
        status: "queued".into(),
        method: source.method,
        label,
        params,
        out,
        format: source.format,
        preset_id: source.preset_id,
        start: source.start,
        frames: source.frames,
        revision: source.revision,
        snapshot,
        plan,
        profile: source.profile,
        progress: None,
        cancel_requested: false,
        created_at: now_unix(),
        started_at: None,
        finished_at: None,
        error: None,
        result: None,
    };
    queue.jobs.push(job.clone());
    if let Err(err) = save(dir, &queue) {
        remove_snapshot(dir, job.snapshot.as_deref());
        return Err(err);
    }
    Ok(job)
}

/// Move a queued job to `to_index` in the queue list. Finished and running
/// jobs keep their order; a target past the end clamps to the last position.
pub fn move_to(dir: &Path, id: &str, to_index: usize) -> Result<RenderJob, HostError> {
    let mut queue = load(dir)?;
    let index = queue
        .jobs
        .iter()
        .position(|job| job.id == id)
        .ok_or_else(|| HostError::Session(format!("render job '{id}' not found")))?;
    if queue.jobs[index].status != "queued" {
        return Err(HostError::Session(format!(
            "render job '{id}' is {} and cannot be reordered",
            queue.jobs[index].status
        )));
    }
    let job = queue.jobs.remove(index);
    let target = to_index.min(queue.jobs.len());
    queue.jobs.insert(target, job.clone());
    save(dir, &queue)?;
    Ok(job)
}

/// Replace the parameters of a queued job, keeping its id and position. The
/// previous snapshot is removed once the updated job is saved.
pub fn update_queued(dir: &Path, id: &str, new: NewJob) -> Result<RenderJob, HostError> {
    let mut queue = load(dir)?;
    let job = queue
        .jobs
        .iter_mut()
        .find(|job| job.id == id)
        .ok_or_else(|| HostError::Session(format!("render job '{id}' not found")))?;
    if job.status != "queued" {
        return Err(HostError::Session(format!(
            "render job '{id}' is {} and cannot be edited",
            job.status
        )));
    }
    let old_snapshot = job.snapshot.clone();
    job.method = new.method;
    job.label = new.label;
    job.params = new.params;
    job.out = new.out;
    job.format = new.format;
    job.preset_id = new.preset_id;
    job.start = new.start;
    job.frames = new.frames;
    job.revision = new.revision;
    job.snapshot = new.snapshot;
    job.plan = new.plan;
    job.profile = new.profile;
    job.progress = None;
    job.cancel_requested = false;
    let updated = job.clone();
    if let Err(err) = save(dir, &queue) {
        remove_snapshot(dir, updated.snapshot.as_deref());
        return Err(err);
    }
    if old_snapshot != updated.snapshot {
        remove_snapshot(dir, old_snapshot.as_deref());
    }
    Ok(updated)
}

/// Record encode progress for a running job. Progress for a job that is no
/// longer running is ignored.
pub fn update_progress(dir: &Path, id: &str, progress: JobProgress) -> Result<(), HostError> {
    let mut queue = load(dir)?;
    let Some(job) = queue.jobs.iter_mut().find(|job| job.id == id) else {
        return Ok(());
    };
    if job.status != "running" {
        return Ok(());
    }
    job.progress = Some(progress);
    save(dir, &queue)
}

/// Mark a running job cancelled after its worker stopped melt. Leaves any
/// other state untouched; returns `Ok(None)` if the job is no longer running.
pub fn mark_cancelled(dir: &Path, id: &str) -> Result<Option<RenderJob>, HostError> {
    let mut queue = load(dir)?;
    remove_cancel_flag(dir, id);
    let Some(job) = queue.jobs.iter_mut().find(|job| job.id == id) else {
        return Ok(None);
    };
    if job.status != "running" {
        return Ok(None);
    }
    job.status = "cancelled".into();
    job.cancel_requested = true;
    job.finished_at = Some(now_unix());
    job.error = Some("cancelled while rendering".into());
    let cancelled = job.clone();
    let snapshot = cancelled.snapshot.clone();
    save(dir, &queue)?;
    remove_snapshot(dir, snapshot.as_deref());
    Ok(Some(cancelled))
}

/// Claim the next queued job (marking it running and saving the queue).
pub fn claim_next(dir: &Path) -> Result<Option<RenderJob>, HostError> {
    let mut queue = load(dir)?;
    // `claim_next` is only reached by the process that owns the worker slot
    // (or directly in single-worker tests), so anything still marked running
    // was left behind by a worker that died mid-encode. Mark it failed so the
    // queue keeps moving.
    fail_running_jobs(dir, &mut queue)?;
    let Some(job) = queue
        .jobs
        .iter_mut()
        .find(|job| job.status == "queued" && job.method != "render.enqueue")
    else {
        return Ok(None);
    };
    job.status = "running".into();
    job.started_at = Some(now_unix());
    job.finished_at = None;
    job.error = None;
    job.progress = None;
    job.cancel_requested = false;
    remove_cancel_flag(dir, &job.id);
    let claimed = job.clone();
    save(dir, &queue)?;
    Ok(Some(claimed))
}

pub fn finish(dir: &Path, id: &str, outcome: Result<Value, String>) -> Result<RenderJob, HostError> {
    let mut queue = load(dir)?;
    remove_cancel_flag(dir, id);
    let job = queue
        .jobs
        .iter_mut()
        .find(|job| job.id == id)
        .ok_or_else(|| HostError::Session(format!("render job '{id}' not found")))?;
    let now = now_unix();
    job.finished_at = Some(now);
    match outcome {
        Ok(result) => {
            job.status = "completed".into();
            job.result = Some(result);
            job.error = None;
            let total = job
                .progress
                .as_ref()
                .map(|p| p.frames_total)
                .unwrap_or(job.frames);
            job.progress = Some(JobProgress {
                frames_done: total,
                frames_total: total,
                percent: 100,
                updated_at: now,
            });
        }
        Err(error) => {
            job.status = "failed".into();
            job.error = Some(error);
        }
    }
    let finished = job.clone();
    let snapshot = finished.snapshot.clone();
    save(dir, &queue)?;
    remove_snapshot(dir, snapshot.as_deref());
    Ok(finished)
}

pub fn counts(jobs: &[RenderJob]) -> Value {
    let count = |status: &str| jobs.iter().filter(|job| job.status == status).count();
    serde_json::json!({
        "queued": count("queued"),
        "running": count("running"),
        "completed": count("completed"),
        "failed": count("failed"),
        "cancelled": count("cancelled"),
        "total": jobs.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("widevideo-jobs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pinned_plan(crf: u32) -> PinnedRenderPlan {
        PinnedRenderPlan {
            out: "out.mp4".into(),
            format: "mp4".into(),
            preset_id: None,
            preset: "medium".into(),
            crf,
            no_audio: false,
            start: 0,
            frames: 2,
            faststart: true,
            draft_width: None,
            draft_height: None,
            proxies: false,
        }
    }

    fn new_job(label: &str) -> NewJob {
        NewJob {
            method: "render.start".into(),
            label: label.into(),
            params: serde_json::json!({ "out": "out.mp4", "frames": 2, "start": 0 }),
            out: "out.mp4".into(),
            format: "mp4".into(),
            preset_id: None,
            start: 0,
            frames: 2,
            revision: Some(0),
            snapshot: Some("render-snapshot-test.kdenlive".into()),
            plan: Some(pinned_plan(20)),
            profile: Some(Profile::hd_1080p25()),
        }
    }

    #[test]
    fn presets_are_unique_and_lookup_works() {
        let all = presets();
        let mut ids: Vec<&str> = all.iter().map(|p| p.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        let sequence = find_preset("png_sequence").unwrap();
        assert_eq!(sequence.format, "png_sequence");
        assert!(!sequence.audio);
        assert!(sequence.extension.contains("%05d"));
        let high = find_preset("mp4_h264_high").unwrap();
        assert_eq!(high.crf, 20);
        assert!(high.audio);
        assert!(find_preset("nope").is_none());
    }

    #[test]
    fn queue_enqueue_cancel_claim_finish() {
        let dir = temp_dir("lifecycle");
        assert!(list(&dir).unwrap().is_empty());
        assert!(claim_next(&dir).unwrap().is_none());

        let a = enqueue(&dir, new_job("a")).unwrap();
        let b = enqueue(&dir, new_job("b")).unwrap();
        let c = enqueue(&dir, new_job("c")).unwrap();
        assert_eq!(a.id, "job-1");
        assert_eq!(c.id, "job-3");
        assert_eq!(a.status, "queued");

        // Cancel a queued job; cancelling again or an unknown id fails.
        let cancelled = cancel(&dir, &a.id).unwrap();
        assert_eq!(cancelled.status, "cancelled");
        assert!(cancelled.finished_at.is_some());
        assert!(cancel(&dir, &a.id).is_err());
        assert!(cancel(&dir, "job-404").is_err());

        // Claim runs journal order; only one running job at a time.
        let first = claim_next(&dir).unwrap().unwrap();
        assert_eq!(first.id, b.id);
        assert_eq!(first.status, "running");
        assert!(first.started_at.is_some());
        assert!(!first.cancel_requested);

        // Cancelling a running job only drops a marker; the job stays running
        // until the worker acknowledges it.
        let requested = cancel(&dir, &b.id).unwrap();
        assert!(requested.cancel_requested);
        assert_eq!(requested.status, "running");
        assert!(cancel_requested(&dir, &b.id));
        assert_eq!(get(&dir, &b.id).unwrap().status, "running");
        assert!(get(&dir, &b.id).unwrap().cancel_requested);

        let done = finish(&dir, &b.id, Ok(serde_json::json!({ "output": "out.mp4" }))).unwrap();
        assert_eq!(done.status, "completed");
        assert_eq!(done.result.unwrap()["output"], "out.mp4");
        assert!(!cancel_requested(&dir, &b.id), "finish clears the marker");
        assert_eq!(done.progress.unwrap().percent, 100);

        let second = claim_next(&dir).unwrap().unwrap();
        assert_eq!(second.id, c.id);
        let failed = finish(&dir, &c.id, Err("boom".into())).unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.error.as_deref(), Some("boom"));

        assert!(claim_next(&dir).unwrap().is_none());
        let jobs = list(&dir).unwrap();
        let counts = counts(&jobs);
        assert_eq!(counts["queued"], 0);
        assert_eq!(counts["running"], 0);
        assert_eq!(counts["completed"], 1);
        assert_eq!(counts["failed"], 1);
        assert_eq!(counts["cancelled"], 1);
        assert_eq!(counts["total"], 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_running_job_is_failed_before_the_next_claim() {
        let dir = temp_dir("stale");
        let a = enqueue(&dir, new_job("a")).unwrap();
        let b = enqueue(&dir, new_job("b")).unwrap();
        // Simulate a worker that died mid-encode on job a.
        claim_next(&dir).unwrap().unwrap();
        let listing = list(&dir).unwrap();
        assert_eq!(listing[0].status, "running", "plain list is read-only");

        // The next claim through the session lock marks the stale job failed
        // and moves on to job b.
        let next = claim_next(&dir).unwrap().unwrap();
        assert_eq!(next.id, b.id);
        let jobs = list(&dir).unwrap();
        assert_eq!(jobs[0].id, a.id);
        assert_eq!(jobs[0].status, "failed");
        assert!(jobs[0].error.as_deref().unwrap().contains("stopped"));
        assert_eq!(jobs[1].status, "running");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_and_running_cancel_request_lifecycle() {
        let dir = temp_dir("progress-cancel");
        let job = enqueue(&dir, new_job("a")).unwrap();
        // Progress for a queued job is ignored.
        update_progress(
            &dir,
            &job.id,
            JobProgress {
                frames_done: 1,
                frames_total: 2,
                percent: 50,
                updated_at: 1,
            },
        )
        .unwrap();
        assert!(get(&dir, &job.id).unwrap().progress.is_none());

        let running = claim_next(&dir).unwrap().unwrap();
        assert_eq!(running.id, job.id);
        assert!(running.progress.is_none());
        assert!(!cancel_requested(&dir, &job.id));

        update_progress(
            &dir,
            &job.id,
            JobProgress {
                frames_done: 1,
                frames_total: 2,
                percent: 50,
                updated_at: now_unix(),
            },
        )
        .unwrap();
        let progress = get(&dir, &job.id).unwrap().progress.unwrap();
        assert_eq!(progress.percent, 50);
        assert_eq!(progress.frames_done, 1);
        assert_eq!(progress.frames_total, 2);

        // Running cancel writes only the marker (the queue file is owned by
        // the worker), and the job view overlays cancel_requested.
        assert!(!cancel_requested(&dir, &job.id));
        let requested = cancel(&dir, &job.id).unwrap();
        assert!(requested.cancel_requested);
        assert!(dir.join(format!("render-cancel-{}.flag", job.id)).is_file());
        assert!(cancel_requested(&dir, &job.id));
        let listed = list(&dir).unwrap();
        assert!(listed[0].cancel_requested);
        assert_eq!(listed[0].status, "running");

        // The worker acknowledges the request through mark_cancelled.
        let cancelled = mark_cancelled(&dir, &job.id).unwrap().unwrap();
        assert_eq!(cancelled.status, "cancelled");
        assert!(cancelled.finished_at.is_some());
        assert_eq!(cancelled.error.as_deref(), Some("cancelled while rendering"));
        assert!(!cancel_requested(&dir, &job.id));
        // A second acknowledgement or cancel on the cancelled job is refused.
        assert!(mark_cancelled(&dir, &job.id).unwrap().is_none());
        assert!(cancel(&dir, &job.id).is_err());
        let counts = counts(&list(&dir).unwrap());
        assert_eq!(counts["cancelled"], 1);
        assert_eq!(counts["running"], 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_queue_records_load_unchanged_and_new_jobs_record_the_revision() {
        let dir = temp_dir("legacy");
        // A queue file as written before revision snapshots existed: version
        // 1 and jobs without `revision` or `snapshot`.
        fs::write(
            dir.join(QUEUE_FILE),
            r#"{
  "version": 1,
  "next_id": 2,
  "jobs": [
    {
      "id": "job-1",
      "status": "queued",
      "method": "render.start",
      "label": "old.mp4 (0+2)",
      "params": { "out": "old.mp4", "frames": 2, "start": 0 },
      "out": "old.mp4",
      "format": "mp4",
      "preset_id": null,
      "start": 0,
      "frames": 2,
      "created_at": 1700000000,
      "started_at": null,
      "finished_at": null,
      "error": null,
      "result": null
    }
  ]
}"#,
        )
        .unwrap();
        let legacy = list(&dir).unwrap();
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].id, "job-1");
        assert_eq!(legacy[0].revision, None);
        assert_eq!(legacy[0].snapshot, None);
        assert_eq!(legacy[0].plan, None);
        assert_eq!(legacy[0].profile, None);
        assert_eq!(legacy[0].progress, None);
        assert!(!legacy[0].cancel_requested);

        // Enqueueing a new job keeps the legacy record intact, upgrades the
        // file version, and records the revision, snapshot, plan and profile
        // on the new job.
        let mut fresh = new_job("new");
        fresh.revision = Some(4);
        fresh.snapshot = Some("render-snapshot-r000004-x.kdenlive".into());
        fresh.plan = Some(pinned_plan(18));
        let new = enqueue(&dir, fresh).unwrap();
        assert_eq!(new.id, "job-2");
        assert_eq!(new.revision, Some(4));
        assert_eq!(
            new.snapshot.as_deref(),
            Some("render-snapshot-r000004-x.kdenlive")
        );
        assert_eq!(new.plan, Some(pinned_plan(18)));
        assert_eq!(new.profile, Some(Profile::hd_1080p25()));
        let jobs = list(&dir).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "job-1");
        assert_eq!(jobs[0].revision, None);
        assert_eq!(jobs[0].plan, None);
        assert_eq!(jobs[0].profile, None);
        let text = fs::read_to_string(dir.join(QUEUE_FILE)).unwrap();
        let raw: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(raw["version"], QUEUE_VERSION);
        // The legacy job serialises explicit nulls so the queue view can show
        // that no revision, plan or profile was recorded for it.
        assert!(raw["jobs"][0].get("revision").is_some_and(Value::is_null));
        assert!(raw["jobs"][0].get("snapshot").is_some_and(Value::is_null));
        assert!(raw["jobs"][0].get("plan").is_some_and(Value::is_null));
        assert!(raw["jobs"][0].get("profile").is_some_and(Value::is_null));
        assert_eq!(raw["jobs"][1]["revision"], 4);
        assert_eq!(raw["jobs"][1]["snapshot"], "render-snapshot-r000004-x.kdenlive");
        assert_eq!(raw["jobs"][1]["plan"]["crf"], 18);
        assert_eq!(raw["jobs"][1]["plan"]["frames"], 2);
        assert_eq!(raw["jobs"][1]["profile"]["width"], 1920);
        assert_eq!(raw["jobs"][1]["profile"]["height"], 1080);

        // A version 2 queue record (snapshot + revision, no pinned plan or
        // profile) loads with the new fields absent and is identifiable as
        // legacy-by-omission so the worker can refuse it explicitly.
        let mut raw_v2 = raw.clone();
        raw_v2["version"] = serde_json::json!(2);
        raw_v2["jobs"][1].as_object_mut().unwrap().remove("plan");
        raw_v2["jobs"][1].as_object_mut().unwrap().remove("profile");
        fs::write(
            dir.join(QUEUE_FILE),
            serde_json::to_string_pretty(&raw_v2).unwrap(),
        )
        .unwrap();
        let v2 = list(&dir).unwrap();
        assert_eq!(v2[1].revision, Some(4));
        assert_eq!(
            v2[1].snapshot.as_deref(),
            Some("render-snapshot-r000004-x.kdenlive")
        );
        assert_eq!(v2[1].plan, None);
        assert_eq!(v2[1].profile, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_queue_file_is_reported() {
        let dir = temp_dir("corrupt");
        fs::write(dir.join(QUEUE_FILE), "{not json").unwrap();
        let err = list(&dir).unwrap_err();
        assert!(err.to_string().contains("corrupt render queue"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_copies_the_snapshot_and_picks_a_unique_output() {
        let dir = temp_dir("duplicate");
        let mut first = new_job("out.mp4 (0+2)");
        first.params = serde_json::json!({ "out": "out.mp4", "frames": 2, "start": 0 });
        first.snapshot = Some("render-snapshot-job-1.kdenlive".into());
        fs::write(dir.join("render-snapshot-job-1.kdenlive"), "project").unwrap();
        let original = enqueue(&dir, first).unwrap();
        fs::write(dir.join("out-copy.mp4"), "taken").unwrap();

        let copy = duplicate(&dir, &original.id).unwrap();
        assert_eq!(copy.id, "job-2");
        assert_eq!(copy.status, "queued");
        assert_eq!(copy.out, "out-copy-2.mp4");
        assert_eq!(copy.params["out"], "out-copy-2.mp4");
        assert_eq!(copy.plan.as_ref().unwrap().out, "out-copy-2.mp4");
        assert_eq!(copy.label, "out-copy-2.mp4 (0+2)");
        assert_eq!(
            copy.snapshot.as_deref(),
            Some("render-snapshot-job-2.kdenlive")
        );
        assert_eq!(
            fs::read_to_string(dir.join("render-snapshot-job-2.kdenlive")).unwrap(),
            "project"
        );
        assert_eq!(copy.profile, Some(Profile::hd_1080p25()));

        // Duplicating again avoids both outputs already in the queue.
        let third = duplicate(&dir, &original.id).unwrap();
        assert_eq!(third.id, "job-3");
        assert_eq!(third.out, "out-copy-3.mp4");

        // Custom labels keep their text with a copy marker; finished jobs
        // cannot be duplicated.
        let mut custom = new_job("My export");
        custom.label = "My export".into();
        custom.out = "custom.mp4".into();
        custom.params = serde_json::json!({ "out": "custom.mp4", "frames": 2, "start": 0 });
        custom.snapshot = None;
        let custom_job = enqueue(&dir, custom).unwrap();
        let custom_copy = duplicate(&dir, &custom_job.id).unwrap();
        assert_eq!(custom_copy.label, "My export (copy)");
        assert_eq!(custom_copy.out, "custom-copy.mp4");
        assert!(custom_copy.snapshot.is_none());

        claim_next(&dir).unwrap().unwrap();
        assert!(duplicate(&dir, &original.id).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_jobs_can_be_reordered_and_edited() {
        let dir = temp_dir("reorder-edit");
        let a = enqueue(&dir, new_job("a")).unwrap();
        let b = enqueue(&dir, new_job("b")).unwrap();
        let c = enqueue(&dir, new_job("c")).unwrap();

        let moved = move_to(&dir, &c.id, 0).unwrap();
        assert_eq!(moved.id, c.id);
        let ids: Vec<String> = list(&dir).unwrap().into_iter().map(|job| job.id).collect();
        assert_eq!(ids, vec![c.id.clone(), a.id.clone(), b.id.clone()]);

        // Moving down past the end clamps to the last position.
        move_to(&dir, &c.id, 99).unwrap();
        let ids: Vec<String> = list(&dir).unwrap().into_iter().map(|job| job.id).collect();
        assert_eq!(ids, vec![a.id.clone(), b.id.clone(), c.id.clone()]);
        assert!(move_to(&dir, "job-404", 0).is_err());

        // Editing replaces fields in place and removes the old snapshot.
        fs::write(dir.join("old-snapshot.kdenlive"), "old").unwrap();
        let mut edit = new_job("edited");
        edit.label = "Edited export".into();
        edit.out = "edited.mp4".into();
        edit.params = serde_json::json!({ "out": "edited.mp4", "frames": 4, "start": 1 });
        edit.start = 1;
        edit.frames = 4;
        edit.revision = Some(9);
        edit.snapshot = Some("new-snapshot.kdenlive".into());
        edit.plan = Some(pinned_plan(16));
        fs::write(dir.join("new-snapshot.kdenlive"), "new").unwrap();
        let q = load(&dir).unwrap();
        let mut queue = q;
        queue.jobs[0].snapshot = Some("old-snapshot.kdenlive".into());
        save(&dir, &queue).unwrap();
        let updated = update_queued(&dir, &a.id, edit).unwrap();
        assert_eq!(updated.id, a.id);
        assert_eq!(updated.label, "Edited export");
        assert_eq!(updated.out, "edited.mp4");
        assert_eq!(updated.frames, 4);
        assert_eq!(updated.revision, Some(9));
        assert_eq!(updated.plan.as_ref().unwrap().crf, 16);
        assert_eq!(updated.profile, Some(Profile::hd_1080p25()));
        assert!(!dir.join("old-snapshot.kdenlive").exists());
        assert!(dir.join("new-snapshot.kdenlive").exists());
        let ids: Vec<String> = list(&dir).unwrap().into_iter().map(|job| job.id).collect();
        assert_eq!(ids, vec![a.id.clone(), b.id.clone(), c.id.clone()]);

        // Running and finished jobs refuse reorder and edit.
        claim_next(&dir).unwrap().unwrap();
        assert!(move_to(&dir, &a.id, 2).is_err());
        assert!(update_queued(&dir, &a.id, new_job("x")).is_err());
        let moved_b = move_to(&dir, &b.id, 1).unwrap();
        assert_eq!(moved_b.id, b.id);

        let _ = fs::remove_dir_all(&dir);
    }
}
