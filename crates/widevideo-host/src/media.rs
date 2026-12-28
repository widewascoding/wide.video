//! Render orchestration and media probing.
//!
//! Renders go through MLT's `melt` so preview/render parity is anchored to the
//! target build. Tool resolution order: explicit argument -> environment
//! variable (`WIDEVIDEO_MELT`, `WIDEVIDEO_FFPROBE`, `WIDEVIDEO_FFMPEG`) ->
//! bundled `media/bin` or sibling of the current executable -> the installed
//! Kdenlive `bin` directory -> `PATH`.

use crate::error::HostError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

pub fn default_kdenlive_bin(name: &str) -> Option<PathBuf> {
    let base = PathBuf::from(r"C:\Program Files\Kdenlive\bin").join(name);
    base.exists().then_some(base)
}

/// Directories that may hold bundled media tools, in priority order.
///
/// The portable package puts `melt.exe`, `ffmpeg.exe`, `ffprobe.exe` and
/// `ffplay.exe` in `media/bin` next to `widevideo.exe`. A plain sibling
/// executable and an executable living in a `bin` folder beside `media/bin`
/// are also recognised for development builds.
fn bundled_tool_candidates(exe_dir: &Path, file_name: &str) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let media_bin = exe_dir.join("media").join("bin").join(file_name);
    candidates.push(media_bin);
    candidates.push(exe_dir.join(file_name));
    if let Some(parent) = exe_dir.parent() {
        candidates.push(parent.join("media").join("bin").join(file_name));
    }
    candidates
}

fn find_bundled_tool(file_name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    bundled_tool_candidates(dir, file_name)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

pub fn resolve_tool(
    explicit: Option<PathBuf>,
    env_key: &str,
    file_name: &str,
    installed_name: &str,
) -> PathBuf {
    if let Some(path) = explicit {
        return path;
    }
    if let Ok(value) = std::env::var(env_key) {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Some(path) = find_bundled_tool(file_name) {
        return path;
    }
    if let Some(path) = default_kdenlive_bin(installed_name) {
        return path;
    }
    PathBuf::from(file_name)
}

pub fn resolve_sibling_tool(
    explicit: Option<PathBuf>,
    env_key: &str,
    sibling_name: &str,
    main_tool: &Path,
) -> PathBuf {
    if let Some(path) = explicit {
        return path;
    }
    if let Ok(value) = std::env::var(env_key) {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Some(dir) = main_tool.parent() {
        if !dir.as_os_str().is_empty() {
            let candidate = dir.join(sibling_name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    if let Some(path) = find_bundled_tool(sibling_name) {
        return path;
    }
    if let Some(path) = default_kdenlive_bin(sibling_name) {
        return path;
    }
    PathBuf::from(sibling_name)
}

/// How a `melt` process should be launched.
///
/// Windows searches the current directory for DLLs before `PATH`, and MLT also
/// resolves its repository relative to `melt.exe`. Launching `melt` from the
/// working directory that contains the editor's own Qt/C++ runtime made it
/// load those older DLLs instead of Kdenlive's bundled ones, which produced
/// missing entry point dialogs. Running it from its own directory fixes that.
#[derive(Debug, Clone)]
struct MeltRuntime {
    program: PathBuf,
    working_dir: Option<PathBuf>,
}

impl MeltRuntime {
    fn for_melt(melt: &Path) -> Self {
        Self {
            program: melt.to_path_buf(),
            working_dir: melt_working_dir(melt),
        }
    }

    fn configure(&self, cmd: &mut Command) {
        if let Some(dir) = &self.working_dir {
            cmd.current_dir(dir);
        }
    }
}

/// Directory holding the melt executable. Relative project/output arguments
/// must be made absolute before the command changes into this directory.
fn melt_working_dir(melt: &Path) -> Option<PathBuf> {
    if let Some(dir) = melt.parent() {
        if !dir.as_os_str().is_empty() && dir.is_dir() {
            return Some(dir.to_path_buf());
        }
    }
    // Bare `melt.exe` resolved through PATH: locate it there instead.
    let name = melt.file_name()?;
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if dir.join(name).is_file() {
            return Some(dir);
        }
    }
    None
}

/// Make a path absolute against the current directory so it still points at
/// the same file after the child process changes its working directory.
fn absolute_for_child(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Output container/format for `render_project`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderFormat {
    /// H.264/AAC MP4 file.
    Mp4,
    /// Numbered PNG files; `RenderOptions::out` is a pattern such as
    /// `frame-%05d.png`.
    PngSequence,
}

impl RenderFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            RenderFormat::Mp4 => "mp4",
            RenderFormat::PngSequence => "png_sequence",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mp4" | "video" => Some(RenderFormat::Mp4),
            "png_sequence" | "image_sequence" | "png" => Some(RenderFormat::PngSequence),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub out: PathBuf,
    pub start: i64,
    pub frames: i64,
    pub preset: String,
    pub crf: u32,
    pub melt: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub no_audio: bool,
    /// When set, render through a temporary MLT profile of this size (drafts).
    pub draft_size: Option<(u32, u32)>,
    /// Project profile the draft size is derived from (required with `draft_size`).
    pub source_profile: Option<widevideo_core::Profile>,
    pub format: RenderFormat,
    /// Write the MP4 index at the front so players can start immediately.
    pub faststart: bool,
}

impl RenderOptions {
    pub fn new(out: impl Into<PathBuf>) -> Self {
        Self {
            out: out.into(),
            start: 0,
            frames: 25,
            preset: "ultrafast".into(),
            crf: 28,
            melt: None,
            ffprobe: None,
            no_audio: false,
            draft_size: None,
            source_profile: None,
            format: RenderFormat::Mp4,
            faststart: true,
        }
    }
}

pub(crate) fn write_draft_profile(profile: &widevideo_core::Profile, width: u32, height: u32) -> std::io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "widevideo-draft-{}-{nanos}.profile",
        std::process::id()
    ));
    // Square-pixel draft profile that keeps the source frame rate and
    // colourspace; MLT scales the graph to this profile's frame size.
    let text = format!(
        "description=wide.video draft {width}x{height}\n\
         frame_rate_num={}\n\
         frame_rate_den={}\n\
         width={width}\n\
         height={height}\n\
         progressive={}\n\
         sample_aspect_num=1\n\
         sample_aspect_den=1\n\
         display_aspect_num={width}\n\
         display_aspect_den={height}\n\
         colorspace={}\n",
        profile.frame_rate.num,
        profile.frame_rate.den,
        if profile.progressive { 1 } else { 0 },
        profile.colorspace
    );
    fs::write(&path, text)?;
    Ok(path)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderResult {
    pub project: String,
    pub output: String,
    pub melt: String,
    pub start: i64,
    pub frames: i64,
    pub end_inclusive: i64,
    pub profile_summary: Option<MediaSummary>,
    pub output_bytes: u64,
    pub elapsed_ms: u128,
    /// "mp4" or "png_sequence".
    pub format: String,
    /// Number of files written (1 for MP4, frame count for an image sequence).
    pub outputs: u64,
}

/// Split an image-sequence pattern like `frame-%05d.png` into the text before
/// and after the `%0Nd` placeholder.
fn split_sequence_pattern(pattern: &str) -> Option<(String, String)> {
    let start = pattern.find('%')?;
    let rest = &pattern[start + 1..];
    let mut digits = 0;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else if ch == 'd' && digits > 0 {
            return Some((pattern[..start].to_string(), rest[1 + digits..].to_string()));
        } else {
            return None;
        }
    }
    None
}

/// Count files matching a sequence pattern (prefix + digits + suffix) in `dir`
/// whose modification time is not older than `since`.
fn count_sequence_outputs(dir: &Path, prefix: &str, suffix: &str, since: std::time::SystemTime) -> (u64, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut count = 0u64;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(middle) = name.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(suffix)) else {
            continue;
        };
        if middle.is_empty() || !middle.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if let Ok(modified) = meta.modified() {
            if modified + std::time::Duration::from_millis(50) < since {
                continue;
            }
        }
        count += 1;
        bytes += meta.len();
    }
    (count, bytes)
}

/// Progress reported while `melt` encodes a render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderProgress {
    /// Frames finished so far.
    pub frames_done: i64,
    pub frames_total: i64,
    /// 0..=100.
    pub percent: u32,
}

/// Callbacks for a render driven by `render_project_with_control`.
pub struct RenderControl<'a> {
    /// Called whenever melt reports new progress (on the render thread).
    pub on_progress: &'a mut dyn FnMut(RenderProgress),
    /// Polled while melt runs; returning `true` kills melt, removes the
    /// partial output and returns `HostError::RenderCancelled`.
    pub should_cancel: &'a mut dyn FnMut() -> bool,
}

/// Parse one melt `progress=1` line: `Current Frame:          2, percentage:         20`.
fn parse_melt_progress(line: &str) -> Option<(i64, u32)> {
    let rest = line.trim().strip_prefix("Current Frame:")?;
    let (frame, percent) = rest.split_once(", percentage:")?;
    let frame = frame.trim().parse::<i64>().ok()?;
    let percent = percent.trim().parse::<f64>().ok()?;
    Some((frame, percent.round().clamp(0.0, 100.0) as u32))
}

fn record_melt_line(
    line: String,
    frames_total: i64,
    tail: &mut Vec<String>,
    progress: &mut RenderProgress,
    control: &mut Option<RenderControl<'_>>,
) {
    if let Some((frame, percent)) = parse_melt_progress(&line) {
        // melt reports a 1-based frame index; derive a safe count from the
        // percentage when the index falls outside the rendered range.
        let done = if frame > 0 && frame <= frames_total {
            frame
        } else {
            ((percent as i64 * frames_total + 50) / 100).clamp(0, frames_total)
        };
        *progress = RenderProgress {
            frames_done: done,
            frames_total,
            percent,
        };
        if let Some(control) = control.as_mut() {
            (control.on_progress)(*progress);
        }
    } else if !line.trim().is_empty() {
        tail.push(line);
        if tail.len() > 15 {
            tail.remove(0);
        }
    }
}

/// Remove sequence files matching `prefix + digits + suffix` whose mtime is
/// not older than `since` (used to clean up a cancelled attempt).
fn remove_sequence_outputs(dir: &Path, prefix: &str, suffix: &str, since: std::time::SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(middle) = name.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(suffix)) else {
            continue;
        };
        if middle.is_empty() || !middle.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if modified + std::time::Duration::from_millis(50) < since {
                    continue;
                }
            }
        }
        let _ = fs::remove_file(entry.path());
    }
}

/// Render `[start, start + frames)` of `project` through `melt` to an MP4, or
/// to a numbered PNG sequence when `options.format` is `PngSequence`.
pub fn render_project(project: &Path, options: &RenderOptions) -> Result<RenderResult, HostError> {
    render_project_with_control(project, options, None)
}

/// Like `render_project`, with optional progress callbacks and cancellation.
/// Cancelling kills melt, deletes the partial output written by the cancelled
/// attempt and returns `HostError::RenderCancelled` (never retried).
pub fn render_project_with_control(
    project: &Path,
    options: &RenderOptions,
    mut control: Option<RenderControl<'_>>,
) -> Result<RenderResult, HostError> {
    if options.frames <= 0 {
        return Err(HostError::Render("frames must be at least 1".into()));
    }
    if options.start < 0 {
        return Err(HostError::Render("start must be non-negative".into()));
    }
    if !project.exists() {
        return Err(HostError::Render(format!(
            "project not found: {}",
            project.display()
        )));
    }
    let sequence = if options.format == RenderFormat::PngSequence {
        let pattern = options.out.to_string_lossy().to_string();
        let file_name = options
            .out
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match split_sequence_pattern(&file_name) {
            Some((prefix, suffix)) if !prefix.is_empty() && !suffix.is_empty() => {
                Some((prefix, suffix))
            }
            _ => {
                return Err(HostError::Render(format!(
                    "image-sequence output needs a pattern like frame-%05d.png (got '{pattern}')"
                )))
            }
        }
    } else {
        None
    };
    if let Some(parent) = options.out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                HostError::io(format!("failed to create {}", parent.display()), err)
            })?;
        }
    }

    let melt = resolve_tool(options.melt.clone(), "WIDEVIDEO_MELT", "melt.exe", "melt.exe");
    let ffprobe = resolve_sibling_tool(
        options.ffprobe.clone(),
        "WIDEVIDEO_FFPROBE",
        "ffprobe.exe",
        &melt,
    );
    if !melt.exists() && melt.components().count() > 1 {
        return Err(HostError::Render(format!("melt not found: {}", melt.display())));
    }
    let runtime = MeltRuntime::for_melt(&melt);
    let project_arg = absolute_for_child(project);
    let out_arg = absolute_for_child(&options.out);

    let profile_file = match (options.draft_size, &options.source_profile) {
        (Some((width, height)), Some(profile)) => {
            if width == 0 || height == 0 {
                return Err(HostError::Render("draft width and height must be positive".into()));
            }
            let path = write_draft_profile(profile, width, height).map_err(|err| {
                HostError::io("failed to write temporary draft profile", err)
            })?;
            Some(path)
        }
        (Some(_), None) => {
            return Err(HostError::Render(
                "draft_size requires the source profile".into(),
            ));
        }
        (None, _) => None,
    };

    let end_inclusive = options.start + options.frames - 1;
    // Melt occasionally exits 0 without writing its output (reported in the
    // verification log as the "melt reported success but ... is missing"
    // flake). Retry a bounded number of times when that happens; a non-zero
    // melt exit is reported immediately.
    const ATTEMPTS: u32 = 3;
    let build_command = || {
        let mut cmd = Command::new(&runtime.program);
        runtime.configure(&mut cmd);
        if let Some(profile_path) = &profile_file {
            cmd.arg("-profile").arg(profile_path);
        }
        cmd.arg(&project_arg)
            .arg(format!("in={}", options.start))
            .arg(format!("out={end_inclusive}"))
            .arg("-consumer")
            .arg(format!("avformat:{}", out_arg.display()));
        if sequence.is_some() {
            cmd.arg("vcodec=png").arg("f=image2").arg("real_time=-1").arg("an=1");
        } else {
            cmd.arg("vcodec=libx264")
                .arg(format!("preset={}", options.preset))
                .arg(format!("crf={}", options.crf))
                .arg("real_time=-1");
            if options.no_audio {
                cmd.arg("an=1");
            } else {
                cmd.arg("acodec=aac").arg("ab=128k");
            }
            if options.faststart {
                cmd.arg("movflags=+faststart");
            }
        }
        // Ask MLT to print `Current Frame: N, percentage: P` lines on stderr
        // so queue jobs can report progress and react to cancellation.
        cmd.arg("progress=1");
        cmd
    };

    let began = std::time::Instant::now();
    let cleanup_profile = || {
        if let Some(path) = &profile_file {
            let _ = fs::remove_file(path);
        }
    };
    let mut attempt = 0;
    let (output_bytes, outputs, profile_summary) = loop {
        attempt += 1;
        let mut progress = RenderProgress {
            frames_done: 0,
            frames_total: options.frames,
            percent: 0,
        };
        let began_system = std::time::SystemTime::now();
        let mut child = match build_command()
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                cleanup_profile();
                return Err(HostError::Render(format!(
                    "failed to launch {}: {err}",
                    melt.display()
                )));
            }
        };
        let stderr = child.stderr.take().expect("stderr is piped");
        let (tx, rx) = mpsc::channel::<String>();
        let reader = std::thread::spawn(move || {
            // melt terminates its `progress=1` updates with `\r` only (no
            // newline), so split the raw stderr stream on both `\r` and `\n`
            // and forward each line as soon as the chunk arrives.
            use std::io::Read;
            let mut stderr = stderr;
            let mut pending: Vec<u8> = Vec::new();
            let mut buf = [0u8; 2048];
            loop {
                let n = match stderr.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                pending.extend_from_slice(&buf[..n]);
                let mut start = 0;
                for idx in 0..pending.len() {
                    if pending[idx] == b'\r' || pending[idx] == b'\n' {
                        if idx > start {
                            let line = String::from_utf8_lossy(&pending[start..idx]).into_owned();
                            if tx.send(line).is_err() {
                                return;
                            }
                        }
                        start = idx + 1;
                    }
                }
                pending.drain(..start);
            }
            if !pending.is_empty() {
                let _ = tx.send(String::from_utf8_lossy(&pending).into_owned());
            }
        });
        let mut tail: Vec<String> = Vec::new();
        let status = loop {
            while let Ok(line) = rx.try_recv() {
                record_melt_line(
                    line,
                    options.frames,
                    &mut tail,
                    &mut progress,
                    &mut control,
                );
            }
            if let Some(control) = control.as_mut() {
                if (control.should_cancel)() {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    cleanup_profile();
                    match &sequence {
                        Some((prefix, suffix)) => {
                            let dir = options.out.parent().unwrap_or_else(|| Path::new("."));
                            remove_sequence_outputs(dir, prefix, suffix, began_system);
                        }
                        None => {
                            let _ = fs::remove_file(&options.out);
                        }
                    }
                    return Err(HostError::RenderCancelled(format!(
                        "after {} of {} frames",
                        progress.frames_done, progress.frames_total
                    )));
                }
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    // The child's stderr pipe is closed now; collect what is left.
                    let _ = reader.join();
                    while let Ok(line) = rx.try_recv() {
                        record_melt_line(
                            line,
                            options.frames,
                            &mut tail,
                            &mut progress,
                            &mut control,
                        );
                    }
                    break status;
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    cleanup_profile();
                    return Err(HostError::Render(format!(
                        "failed to wait for {}: {err}",
                        melt.display()
                    )));
                }
            }
        };
        if !status.success() {
            cleanup_profile();
            return Err(HostError::Render(format!(
                "melt failed with {status}: {}",
                tail.join(" | ")
            )));
        }
        if let Some((prefix, suffix)) = &sequence {
            let (count, bytes) = count_sequence_outputs(
                options.out.parent().unwrap_or_else(|| Path::new(".")),
                prefix,
                suffix,
                began_system,
            );
            if count > 0 {
                cleanup_profile();
                break (bytes, count, None);
            }
            if attempt < ATTEMPTS {
                continue;
            }
            cleanup_profile();
            return Err(HostError::Render(format!(
                "melt reported success but no PNG frames matched {} (after {attempt} attempts)",
                options.out.display()
            )));
        }
        match fs::metadata(&options.out) {
            Ok(meta) if meta.len() > 0 => {
                let profile_summary = match probe_media(&ffprobe, &options.out) {
                    Ok(summary) => Some(summary),
                    Err(err) => {
                        eprintln!("warning: could not probe {}: {err}", options.out.display());
                        None
                    }
                };
                cleanup_profile();
                break (meta.len(), 1, profile_summary);
            }
            outcome => {
                if attempt < ATTEMPTS {
                    continue;
                }
                cleanup_profile();
                let reason = match outcome {
                    Ok(_) => format!("melt wrote an empty file: {}", options.out.display()),
                    Err(err) => format!(
                        "melt reported success but {} is missing: {err}",
                        options.out.display()
                    ),
                };
                return Err(HostError::Render(format!(
                    "{reason} (after {attempt} attempts)"
                )));
            }
        }
    };
    let elapsed_ms = began.elapsed().as_millis();

    Ok(RenderResult {
        project: project.display().to_string(),
        output: options.out.display().to_string(),
        melt: melt.display().to_string(),
        start: options.start,
        frames: options.frames,
        end_inclusive,
        profile_summary,
        output_bytes,
        elapsed_ms,
        format: options.format.as_str().to_string(),
        outputs,
    })
}

#[derive(Debug, Clone)]
pub struct FrameOptions {
    pub out: PathBuf,
    pub frame: i64,
    pub melt: Option<PathBuf>,
    /// Optional tile size for contact-sheet frames.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// When set together with `source_profile`, render through a temporary
    /// MLT profile of this size (scales the graph for previews).
    pub draft_size: Option<(u32, u32)>,
    pub source_profile: Option<widevideo_core::Profile>,
}

impl FrameOptions {
    pub fn new(out: impl Into<PathBuf>, frame: i64) -> Self {
        Self {
            out: out.into(),
            frame,
            melt: None,
            width: None,
            height: None,
            draft_size: None,
            source_profile: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameResult {
    pub project: String,
    pub output: String,
    pub frame: i64,
    pub output_bytes: u64,
    pub elapsed_ms: u128,
}

/// Render a single project frame to a PNG still (used by the desktop shell's
/// project monitor, scope analysis and contact-sheet tiles). When the resolved
/// `melt` belongs to a portable MLT runtime, the frame comes from the
/// in-process MLT engine; otherwise (or on any native failure) this falls back
/// to spawning `melt`. Returns the path of the written PNG.
pub fn render_frame_png(project: &Path, options: &FrameOptions) -> Result<FrameResult, HostError> {
    if options.frame < 0 {
        return Err(HostError::Render("frame must be non-negative".into()));
    }
    if !project.exists() {
        return Err(HostError::Render(format!(
            "project not found: {}",
            project.display()
        )));
    }
    if let Some(parent) = options.out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                HostError::io(format!("failed to create {}", parent.display()), err)
            })?;
        }
    }
    let melt = resolve_tool(options.melt.clone(), "WIDEVIDEO_MELT", "melt.exe", "melt.exe");
    let runtime = MeltRuntime::for_melt(&melt);
    let project_arg = absolute_for_child(project);
    let out_arg = absolute_for_child(&options.out);
    if let (Some(width), Some(height)) = (options.width, options.height) {
        if width == 0 || height == 0 {
            return Err(HostError::Render("tile width and height must be positive".into()));
        }
    }
    if let Some((width, height)) = options.draft_size {
        if width == 0 || height == 0 {
            return Err(HostError::Render("draft width and height must be positive".into()));
        }
        if options.source_profile.is_none() {
            return Err(HostError::Render(
                "draft_size requires the source profile".into(),
            ));
        }
    }
    // Draft previews render through the draft dimensions; scope and
    // contact-sheet stills pass explicit tile dimensions. Everything else
    // renders at the project's profile size.
    let requested_size = match (options.draft_size, options.width, options.height) {
        (Some(size), _, _) => Some(size),
        (None, Some(width), Some(height)) => Some((width, height)),
        _ => None,
    };
    {
        let began = std::time::Instant::now();
        if crate::mlt_native::render_frame_png(
            &melt,
            &project_arg,
            options.frame,
            &options.out,
            requested_size,
        )
        .is_some()
        {
            if let Ok(meta) = fs::metadata(&options.out) {
                if meta.len() > 0 {
                    return Ok(FrameResult {
                        project: project.display().to_string(),
                        output: options.out.display().to_string(),
                        frame: options.frame,
                        output_bytes: meta.len(),
                        elapsed_ms: began.elapsed().as_millis(),
                    });
                }
            }
            // The native engine wrote nothing usable; clean up and fall back.
            let _ = fs::remove_file(&options.out);
        }
    }
    let profile_file = match (options.draft_size, &options.source_profile) {
        (Some((width, height)), Some(profile)) => {
            if width == 0 || height == 0 {
                return Err(HostError::Render("draft width and height must be positive".into()));
            }
            Some(
                write_draft_profile(profile, width, height)
                    .map_err(|err| HostError::io("failed to write temporary preview profile", err))?,
            )
        }
        (Some(_), None) => {
            return Err(HostError::Render(
                "draft_size requires the source profile".into(),
            ));
        }
        (None, _) => None,
    };
    let cleanup_profile = || {
        if let Some(path) = &profile_file {
            let _ = fs::remove_file(path);
        }
    };
    // Retry a bounded number of times when melt exits 0 without writing a
    // usable PNG (the intermittent still-render flake recorded in STATUS).
    const ATTEMPTS: u32 = 3;
    let build_command = || {
        let mut cmd = Command::new(&runtime.program);
        runtime.configure(&mut cmd);
        if let Some(path) = &profile_file {
            cmd.arg("-profile").arg(path);
        }
        cmd.arg(&project_arg)
            .arg(format!("in={}", options.frame))
            .arg(format!("out={}", options.frame))
            .arg("-consumer")
            .arg(format!("avformat:{}", out_arg.display()))
            .arg("vcodec=png")
            .arg("real_time=-1")
            .arg("an=1");
        if profile_file.is_none() {
            if let (Some(width), Some(height)) = (options.width, options.height) {
                cmd.arg(format!("s={width}x{height}"));
            }
        }
        cmd
    };
    let began = std::time::Instant::now();
    let mut attempt = 0;
    let output_bytes = loop {
        attempt += 1;
        let output = match build_command().output() {
            Ok(output) => output,
            Err(err) => {
                cleanup_profile();
                return Err(HostError::Render(format!(
                    "failed to launch {}: {err}",
                    melt.display()
                )));
            }
        };
        if !output.status.success() {
            cleanup_profile();
            let stderr = String::from_utf8_lossy(&output.stderr);
            let mut tail: Vec<&str> = stderr
                .lines()
                .filter(|l| !l.trim().is_empty())
                .rev()
                .take(10)
                .collect();
            tail.reverse();
            return Err(HostError::Render(format!(
                "melt failed with {}: {}",
                output.status,
                tail.join(" | ")
            )));
        }
        let bytes = fs::metadata(&options.out).map(|meta| meta.len()).unwrap_or(0);
        if bytes > 0 {
            break bytes;
        }
        if attempt < ATTEMPTS {
            continue;
        }
        cleanup_profile();
        let reason = match fs::metadata(&options.out) {
            Ok(_) => format!("melt wrote an empty image: {}", options.out.display()),
            Err(err) => format!(
                "melt reported success but {} is missing: {err}",
                options.out.display()
            ),
        };
        return Err(HostError::Render(format!(
            "{reason} (after {attempt} attempts)"
        )));
    };
    cleanup_profile();
    let elapsed_ms = began.elapsed().as_millis();
    Ok(FrameResult {
        project: project.display().to_string(),
        output: options.out.display().to_string(),
        frame: options.frame,
        output_bytes,
        elapsed_ms,
    })
}

#[derive(Debug, Clone)]
pub struct ContactSheetOptions {
    pub out: PathBuf,
    pub frames: Vec<i64>,
    pub columns: usize,
    pub tile_width: u32,
    pub tile_height: u32,
    pub melt: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactSheetResult {
    pub project: String,
    pub output: String,
    pub frames: Vec<i64>,
    pub columns: usize,
    pub rows: usize,
    pub tile_width: u32,
    pub tile_height: u32,
    pub sheet_width: u32,
    pub sheet_height: u32,
    pub tiles: usize,
    pub elapsed_ms: u128,
}

/// Render the requested project frames as tiles and assemble them with
/// FFmpeg's `tile` filter into one PNG contact sheet. Tiles are produced by
/// Kdenlive's own `melt` so the sheet shows the real project output.
pub fn render_contact_sheet(
    project: &Path,
    options: &ContactSheetOptions,
) -> Result<ContactSheetResult, HostError> {
    if options.frames.is_empty() {
        return Err(HostError::Render("contact sheet needs at least one frame".into()));
    }
    if options.columns == 0 {
        return Err(HostError::Render("contact sheet columns must be at least 1".into()));
    }
    if options.tile_width == 0 || options.tile_height == 0 {
        return Err(HostError::Render(
            "contact sheet tile size must be positive".into(),
        ));
    }
    if !project.exists() {
        return Err(HostError::Render(format!(
            "project not found: {}",
            project.display()
        )));
    }
    let began = std::time::Instant::now();
    let melt = resolve_tool(options.melt.clone(), "WIDEVIDEO_MELT", "melt.exe", "melt.exe");
    let ffmpeg = resolve_sibling_tool(options.ffmpeg.clone(), "WIDEVIDEO_FFMPEG", "ffmpeg.exe", &melt);
    let ffprobe = resolve_sibling_tool(options.ffprobe.clone(), "WIDEVIDEO_FFPROBE", "ffprobe.exe", &melt);

    let columns = options.columns.min(options.frames.len());
    let rows = options.frames.len().div_ceil(columns);
    let tiles = columns * rows;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_dir = std::env::temp_dir().join(format!(
        "widevideo-sheet-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir)
        .map_err(|err| HostError::io("failed to create contact-sheet temp dir", err))?;

    let result = (|| -> Result<ContactSheetResult, HostError> {
        for (index, frame) in options.frames.iter().enumerate() {
            let tile_path = temp_dir.join(format!("tile-{index:04}.png"));
            render_frame_png(
                project,
                &FrameOptions {
                    out: tile_path,
                    frame: *frame,
                    melt: options.melt.clone(),
                    width: Some(options.tile_width),
                    height: Some(options.tile_height),
                    draft_size: None,
                    source_profile: None,
                },
            )?;
        }
        if tiles > options.frames.len() {
            let last = temp_dir.join(format!("tile-{:04}.png", options.frames.len() - 1));
            for pad in options.frames.len()..tiles {
                let target = temp_dir.join(format!("tile-{pad:04}.png"));
                fs::copy(&last, &target)
                    .map_err(|err| HostError::io("failed to pad contact sheet tiles", err))?;
            }
        }
        if let Some(parent) = options.out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| HostError::io("failed to create contact-sheet output dir", err))?;
            }
        }
        let pattern = temp_dir.join("tile-%04d.png");
        let output = Command::new(&ffmpeg)
            .arg("-y")
            .arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-framerate")
            .arg("1")
            .arg("-start_number")
            .arg("0")
            .arg("-i")
            .arg(&pattern)
            .arg("-vf")
            .arg(format!("tile={columns}x{rows}"))
            .arg("-frames:v")
            .arg("1")
            .arg(&options.out)
            .output()
            .map_err(|err| HostError::Render(format!("failed to launch {}: {err}", ffmpeg.display())))?;
        if !output.status.success() {
            return Err(HostError::Render(format!(
                "ffmpeg contact-sheet tiling failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let output_bytes = fs::metadata(&options.out)
            .map_err(|err| {
                HostError::Render(format!(
                    "ffmpeg reported success but {} is missing: {err}",
                    options.out.display()
                ))
            })?
            .len();
        if output_bytes == 0 {
            return Err(HostError::Render("ffmpeg wrote an empty contact sheet".into()));
        }
        // Probe the sheet so callers get the real assembled dimensions.
        let mut sheet_width = options.tile_width * columns as u32;
        let mut sheet_height = options.tile_height * rows as u32;
        if let Ok(summary) = probe_media(&ffprobe, &options.out) {
            if let Some(video) = summary.video {
                if let (Some(width), Some(height)) = (video.width, video.height) {
                    sheet_width = width;
                    sheet_height = height;
                }
            }
        }
        Ok(ContactSheetResult {
            project: project.display().to_string(),
            output: options.out.display().to_string(),
            frames: options.frames.clone(),
            columns,
            rows,
            tile_width: options.tile_width,
            tile_height: options.tile_height,
            sheet_width,
            sheet_height,
            tiles,
            elapsed_ms: began.elapsed().as_millis(),
        })
    })();

    let _ = fs::remove_dir_all(&temp_dir);
    result
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoStreamInfo {
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub pix_fmt: Option<String>,
    pub avg_frame_rate: Option<String>,
    pub nb_frames: Option<u64>,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaSummary {
    pub format_name: Option<String>,
    pub duration: Option<f64>,
    pub size_bytes: Option<u64>,
    pub bit_rate: Option<u64>,
    pub video: Option<VideoStreamInfo>,
    pub audio: Option<AudioStreamInfo>,
}

impl MediaSummary {
    pub fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = &self.video {
            parts.push(format!(
                "video {} {}x{} {} fps={} frames={}",
                v.codec.as_deref().unwrap_or("?"),
                v.width.unwrap_or(0),
                v.height.unwrap_or(0),
                v.pix_fmt.as_deref().unwrap_or("?"),
                v.avg_frame_rate.as_deref().unwrap_or("?"),
                v.nb_frames
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "?".into())
            ));
        }
        if let Some(a) = &self.audio {
            parts.push(format!(
                "audio {} {} Hz {} ch",
                a.codec.as_deref().unwrap_or("?"),
                a.sample_rate.unwrap_or(0),
                a.channels.unwrap_or(0)
            ));
        }
        parts.push(format!(
            "duration={}s size={}B bitrate={}",
            self.duration
                .map(|d| format!("{d:.3}"))
                .unwrap_or_else(|| "?".into()),
            self.size_bytes
                .map(|s| s.to_string())
                .unwrap_or_else(|| "?".into()),
            self.bit_rate
                .map(|s| s.to_string())
                .unwrap_or_else(|| "?".into())
        ));
        parts.join(" | ")
    }
}

pub fn probe_media(ffprobe: &Path, file: &Path) -> Result<MediaSummary, HostError> {
    let output = Command::new(ffprobe)
        .arg("-v")
        .arg("error")
        .arg("-print_format")
        .arg("json")
        .arg("-show_format")
        .arg("-show_streams")
        .arg(file)
        .output()
        .map_err(|err| HostError::Media(format!("failed to launch {}: {err}", ffprobe.display())))?;
    if !output.status.success() {
        return Err(HostError::Media(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|err| HostError::Media(format!("invalid ffprobe JSON: {err}")))?;
    let num = |v: Option<&Value>| {
        v.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
    };
    let uint = |v: Option<&Value>| {
        v.and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
    };
    let string = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);

    let format = value.get("format");
    let streams = value
        .get("streams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let video = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(Value::as_str) == Some("video"))
        .map(|s| VideoStreamInfo {
            codec: string(s.get("codec_name")),
            width: uint(s.get("width")).map(|v| v as u32),
            height: uint(s.get("height")).map(|v| v as u32),
            pix_fmt: string(s.get("pix_fmt")),
            avg_frame_rate: string(s.get("avg_frame_rate")),
            nb_frames: uint(s.get("nb_frames")),
            duration: num(s.get("duration")),
        });
    let audio = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(Value::as_str) == Some("audio"))
        .map(|s| AudioStreamInfo {
            codec: string(s.get("codec_name")),
            sample_rate: uint(s.get("sample_rate")).map(|v| v as u32),
            channels: uint(s.get("channels")).map(|v| v as u32),
            duration: num(s.get("duration")),
        });

    Ok(MediaSummary {
        format_name: format.and_then(|f| string(f.get("format_name"))),
        duration: format.and_then(|f| num(f.get("duration"))),
        size_bytes: format.and_then(|f| uint(f.get("size"))),
        bit_rate: format.and_then(|f| uint(f.get("bit_rate"))),
        video,
        audio,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompareReport {
    pub reference: MediaSummary,
    pub candidate: MediaSummary,
    pub duration_delta_s: Option<f64>,
    pub resolution_match: bool,
    pub frame_rate_match: bool,
    pub video_frames_match: bool,
    pub video_psnr_db: Option<f64>,
    pub video_psnr_infinite: bool,
    pub identical_file_bytes: bool,
}

pub fn compare_media(
    reference: &Path,
    candidate: &Path,
    ffmpeg_arg: Option<PathBuf>,
    ffprobe_arg: Option<PathBuf>,
) -> Result<CompareReport, HostError> {
    for path in [reference, candidate] {
        if !path.exists() {
            return Err(HostError::Media(format!(
                "file not found: {}",
                path.display()
            )));
        }
    }
    let melt = resolve_tool(None, "WIDEVIDEO_MELT", "melt.exe", "melt.exe");
    let ffprobe = resolve_sibling_tool(ffprobe_arg, "WIDEVIDEO_FFPROBE", "ffprobe.exe", &melt);
    let ffmpeg = resolve_sibling_tool(ffmpeg_arg, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", &melt);

    let ref_summary = probe_media(&ffprobe, reference)?;
    let cand_summary = probe_media(&ffprobe, candidate)?;

    let duration_delta_s = match (ref_summary.duration, cand_summary.duration) {
        (Some(a), Some(b)) => Some(b - a),
        _ => None,
    };
    let resolution_match = match (&ref_summary.video, &cand_summary.video) {
        (Some(a), Some(b)) => a.width == b.width && a.height == b.height,
        _ => ref_summary.video.is_none() && cand_summary.video.is_none(),
    };
    let frame_rate_match = match (&ref_summary.video, &cand_summary.video) {
        (Some(a), Some(b)) => a.avg_frame_rate == b.avg_frame_rate,
        _ => ref_summary.video.is_none() && cand_summary.video.is_none(),
    };
    let video_frames_match = match (&ref_summary.video, &cand_summary.video) {
        (Some(a), Some(b)) => a.nb_frames == b.nb_frames,
        _ => ref_summary.video.is_none() && cand_summary.video.is_none(),
    };
    let identical_file_bytes = match (fs::metadata(reference), fs::metadata(candidate)) {
        (Ok(a), Ok(b)) if a.len() == b.len() => fs::read(reference).ok() == fs::read(candidate).ok(),
        _ => false,
    };
    // JSON has no infinity, so infinite PSNR is represented by a flag and a
    // null numeric field.
    let raw_psnr = if identical_file_bytes {
        None
    } else if ref_summary.video.is_some() && cand_summary.video.is_some() {
        compute_psnr(&ffmpeg, reference, candidate)?
    } else {
        None
    };
    let video_psnr_infinite =
        identical_file_bytes || raw_psnr.is_some_and(|v| v.is_infinite() || v >= 100.0);
    let video_psnr_db = raw_psnr.filter(|v| v.is_finite() && *v < 100.0);

    Ok(CompareReport {
        reference: ref_summary,
        candidate: cand_summary,
        duration_delta_s,
        resolution_match,
        frame_rate_match,
        video_frames_match,
        video_psnr_db,
        video_psnr_infinite,
        identical_file_bytes,
    })
}

// ---------------------------------------------------------------------------
// Audio peaks, silence and scene detection (bin media analysis)
// ---------------------------------------------------------------------------

/// Decode sample rate used for waveform peaks (mono, 32-bit float).
const PEAK_SAMPLE_RATE: u32 = 8000;
pub const MAX_PEAK_BUCKETS: usize = 4000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioPeaks {
    pub file: String,
    pub buckets: usize,
    pub duration_s: f64,
    /// Highest absolute sample amplitude across the whole file (0..=1).
    pub peak: f32,
    /// Peak amplitude per bucket (0..=1), length == `buckets`.
    pub peaks: Vec<f32>,
    pub decode_sample_rate: u32,
}

/// Decode the first audio stream to mono float PCM and reduce it to `buckets`
/// peak amplitudes. Files without audio return an error.
pub fn extract_audio_peaks(
    ffmpeg: &Path,
    file: &Path,
    buckets: usize,
) -> Result<AudioPeaks, HostError> {
    if buckets == 0 || buckets > MAX_PEAK_BUCKETS {
        return Err(HostError::Media(format!(
            "bucket count must be between 1 and {MAX_PEAK_BUCKETS}"
        )));
    }
    let output = Command::new(ffmpeg)
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(file)
        .arg("-vn")
        .arg("-ac")
        .arg("1")
        .arg("-ar")
        .arg(PEAK_SAMPLE_RATE.to_string())
        .arg("-f")
        .arg("f32le")
        .arg("pipe:1")
        .output()
        .map_err(|err| HostError::Media(format!("failed to launch {}: {err}", ffmpeg.display())))?;
    if !output.status.success() {
        return Err(HostError::Media(format!(
            "ffmpeg peak extraction failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let samples: Vec<f32> = output
        .stdout
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .map(|v| if v.is_finite() { v.abs() } else { 0.0 })
        .collect();
    if samples.is_empty() {
        return Err(HostError::Media(format!(
            "{} has no decodable audio samples",
            file.display()
        )));
    }
    let total = samples.len();
    let mut peaks = Vec::with_capacity(buckets);
    let mut overall = 0.0f32;
    for bucket in 0..buckets {
        let start = bucket * total / buckets;
        let end = ((bucket + 1) * total / buckets).max(start + 1).min(total);
        let peak = samples[start..end]
            .iter()
            .copied()
            .fold(0.0f32, f32::max)
            .min(1.0);
        overall = overall.max(peak);
        peaks.push((peak * 1000.0).round() / 1000.0);
    }
    Ok(AudioPeaks {
        file: file.display().to_string(),
        buckets,
        duration_s: total as f64 / f64::from(PEAK_SAMPLE_RATE),
        peak: overall,
        peaks,
        decode_sample_rate: PEAK_SAMPLE_RATE,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StereoLevels {
    pub file: String,
    pub buckets: usize,
    pub duration_s: f64,
    /// Peak amplitude per bucket as [left, right] (0..=1).
    pub peak: Vec<[f32; 2]>,
    /// RMS amplitude per bucket as [left, right] (0..=1).
    pub rms: Vec<[f32; 2]>,
    pub decode_sample_rate: u32,
}

fn round_level(value: f32) -> f32 {
    (value.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
}

/// Decode the first audio stream to stereo float PCM and reduce it to
/// per-bucket stereo peak and RMS amplitudes (for the shell's audio meters).
/// Files without audio return an error.
pub fn extract_audio_levels(
    ffmpeg: &Path,
    file: &Path,
    buckets: usize,
) -> Result<StereoLevels, HostError> {
    if buckets == 0 || buckets > MAX_PEAK_BUCKETS {
        return Err(HostError::Media(format!(
            "bucket count must be between 1 and {MAX_PEAK_BUCKETS}"
        )));
    }
    let output = Command::new(ffmpeg)
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(file)
        .arg("-vn")
        .arg("-ac")
        .arg("2")
        .arg("-ar")
        .arg(PEAK_SAMPLE_RATE.to_string())
        .arg("-f")
        .arg("f32le")
        .arg("pipe:1")
        .output()
        .map_err(|err| HostError::Media(format!("failed to launch {}: {err}", ffmpeg.display())))?;
    if !output.status.success() {
        return Err(HostError::Media(format!(
            "ffmpeg level extraction failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let frames: Vec<[f32; 2]> = output
        .stdout
        .chunks_exact(8)
        .map(|c| {
            let left = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let right = f32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            [
                if left.is_finite() { left } else { 0.0 },
                if right.is_finite() { right } else { 0.0 },
            ]
        })
        .collect();
    if frames.is_empty() {
        return Err(HostError::Media(format!(
            "{} has no decodable audio samples",
            file.display()
        )));
    }
    let total = frames.len();
    let mut peak = Vec::with_capacity(buckets);
    let mut rms = Vec::with_capacity(buckets);
    for bucket in 0..buckets {
        let start = bucket * total / buckets;
        let end = ((bucket + 1) * total / buckets).max(start + 1).min(total);
        let mut peak_l = 0.0f32;
        let mut peak_r = 0.0f32;
        let mut sum_l = 0.0f64;
        let mut sum_r = 0.0f64;
        for frame in &frames[start..end] {
            peak_l = peak_l.max(frame[0].abs());
            peak_r = peak_r.max(frame[1].abs());
            sum_l += f64::from(frame[0]) * f64::from(frame[0]);
            sum_r += f64::from(frame[1]) * f64::from(frame[1]);
        }
        let count = (end - start) as f64;
        peak.push([round_level(peak_l), round_level(peak_r)]);
        rms.push([
            round_level((sum_l / count).sqrt() as f32),
            round_level((sum_r / count).sqrt() as f32),
        ]);
    }
    Ok(StereoLevels {
        file: file.display().to_string(),
        buckets,
        duration_s: total as f64 / f64::from(PEAK_SAMPLE_RATE),
        peak,
        rms,
        decode_sample_rate: PEAK_SAMPLE_RATE,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SilenceInterval {
    pub start_s: f64,
    pub end_s: f64,
    pub duration_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SilenceReport {
    pub noise_db: f64,
    pub min_duration_s: f64,
    pub intervals: Vec<SilenceInterval>,
    /// Total silent time covered by `intervals`.
    pub total_silence_s: f64,
}

/// Detect silent intervals with FFmpeg's `silencedetect` audio filter.
pub fn detect_silence(
    ffmpeg: &Path,
    file: &Path,
    noise_db: f64,
    min_duration_s: f64,
) -> Result<SilenceReport, HostError> {
    if !noise_db.is_finite() || noise_db > 0.0 {
        return Err(HostError::Media(
            "silence threshold must be a negative dB value".into(),
        ));
    }
    if !min_duration_s.is_finite() || min_duration_s <= 0.0 {
        return Err(HostError::Media(
            "silence minimum duration must be positive".into(),
        ));
    }
    let filter = format!("silencedetect=noise={noise_db:.1}dB:d={min_duration_s:.3}");
    let output = Command::new(ffmpeg)
        .arg("-hide_banner")
        .arg("-nostats")
        .arg("-i")
        .arg(file)
        .arg("-af")
        .arg(&filter)
        .arg("-f")
        .arg("null")
        .arg("-")
        .output()
        .map_err(|err| HostError::Media(format!("failed to launch {}: {err}", ffmpeg.display())))?;
    let text = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(HostError::Media(format!(
            "ffmpeg silence detection failed: {}",
            text.trim()
        )));
    }
    let mut starts: Vec<f64> = Vec::new();
    let mut intervals: Vec<SilenceInterval> = Vec::new();
    for line in text.lines() {
        let Some(pos) = line.find("silence_") else {
            continue;
        };
        let rest = &line[pos..];
        if let Some(value) = rest.strip_prefix("silence_start:") {
            if let Some(start) = value.trim().split_whitespace().next().and_then(|v| v.parse::<f64>().ok()) {
                starts.push(start);
            }
        } else if let Some(value) = rest.strip_prefix("silence_end:") {
            let mut parts = value.split('|');
            let end = parts
                .next()
                .and_then(|v| v.trim().parse::<f64>().ok());
            let duration = parts
                .next()
                .and_then(|v| v.split(':').nth(1))
                .and_then(|v| v.trim().parse::<f64>().ok());
            if let Some(end) = end {
                let start = starts.pop().unwrap_or(0.0);
                let duration = duration.unwrap_or((end - start).max(0.0));
                intervals.push(SilenceInterval {
                    start_s: (start * 1000.0).round() / 1000.0,
                    end_s: (end * 1000.0).round() / 1000.0,
                    duration_s: (duration * 1000.0).round() / 1000.0,
                });
            }
        }
    }
    let total_silence_s = (intervals.iter().map(|i| i.duration_s).sum::<f64>() * 1000.0).round() / 1000.0;
    Ok(SilenceReport {
        noise_db,
        min_duration_s,
        intervals,
        total_silence_s,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneCut {
    pub time_s: f64,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneReport {
    pub threshold: f64,
    pub cuts: Vec<SceneCut>,
}

/// Detect scene changes above `threshold` (0..1) with FFmpeg's `scene` score.
pub fn detect_scenes(
    ffmpeg: &Path,
    file: &Path,
    threshold: f64,
) -> Result<SceneReport, HostError> {
    if !threshold.is_finite() || !(0.0..=1.0).contains(&threshold) {
        return Err(HostError::Media(
            "scene threshold must be between 0 and 1".into(),
        ));
    }
    let filter = format!("select='gt(scene,{threshold:.4})',metadata=print:file=-");
    let output = Command::new(ffmpeg)
        .arg("-hide_banner")
        .arg("-nostats")
        .arg("-loglevel")
        .arg("error")
        .arg("-i")
        .arg(file)
        .arg("-vf")
        .arg(&filter)
        .arg("-an")
        .arg("-f")
        .arg("null")
        .arg("-")
        .output()
        .map_err(|err| HostError::Media(format!("failed to launch {}: {err}", ffmpeg.display())))?;
    if !output.status.success() {
        return Err(HostError::Media(format!(
            "ffmpeg scene detection failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut cuts = Vec::new();
    let mut pending_time: Option<f64> = None;
    for line in text.lines() {
        if let Some(pos) = line.find("pts_time:") {
            pending_time = line[pos + "pts_time:".len()..]
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok());
        } else if let Some(pos) = line.find("lavfi.scene_score=") {
            let score = line[pos + "lavfi.scene_score=".len()..]
                .trim()
                .parse::<f64>()
                .ok();
            if let (Some(time_s), Some(score)) = (pending_time.take(), score) {
                cuts.push(SceneCut {
                    time_s: (time_s * 1000.0).round() / 1000.0,
                    score: (score * 1000.0).round() / 1000.0,
                });
            }
        }
    }
    Ok(SceneReport { threshold, cuts })
}

#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    pub noise_db: f64,
    pub silence_min_s: f64,
    pub scene_threshold: f64,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self {
            noise_db: -40.0,
            silence_min_s: 0.5,
            scene_threshold: 0.3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaAnalysis {
    pub path: String,
    pub summary: MediaSummary,
    pub summary_line: String,
    /// Silence intervals (empty when the file has no audio stream).
    pub silence: Option<SilenceReport>,
    /// Scene cuts (empty when the file has no video stream).
    pub scenes: Option<SceneReport>,
}

/// Probe a file and run silence + scene analysis on the streams it has.
pub fn analyze_media(
    ffmpeg: &Path,
    ffprobe: &Path,
    file: &Path,
    options: &AnalyzeOptions,
) -> Result<MediaAnalysis, HostError> {
    if !file.exists() {
        return Err(HostError::Media(format!(
            "file not found: {}",
            file.display()
        )));
    }
    let summary = probe_media(ffprobe, file)?;
    let silence = if summary.audio.is_some() {
        Some(detect_silence(
            ffmpeg,
            file,
            options.noise_db,
            options.silence_min_s,
        )?)
    } else {
        None
    };
    let scenes = if summary.video.is_some() {
        Some(detect_scenes(ffmpeg, file, options.scene_threshold)?)
    } else {
        None
    };
    Ok(MediaAnalysis {
        path: file.display().to_string(),
        summary_line: summary.summary_line(),
        summary,
        silence,
        scenes,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailResult {
    pub source: String,
    pub output: String,
    pub at_s: f64,
    pub max_width: u32,
    pub bytes: u64,
    pub elapsed_ms: u128,
}

/// Extract one still from a media file at `at_s` seconds, scaled to at most
/// `max_width` pixels wide (aspect preserved, height even).
pub fn extract_thumbnail(
    ffmpeg: &Path,
    file: &Path,
    out: &Path,
    at_s: f64,
    max_width: u32,
) -> Result<ThumbnailResult, HostError> {
    if !file.exists() {
        return Err(HostError::Media(format!(
            "file not found: {}",
            file.display()
        )));
    }
    if !at_s.is_finite() || at_s < 0.0 {
        return Err(HostError::Media("thumbnail time must be >= 0".into()));
    }
    if !(16..=3840).contains(&max_width) {
        return Err(HostError::Media(
            "thumbnail width must be between 16 and 3840".into(),
        ));
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| HostError::io("failed to create thumbnail output dir", err))?;
        }
    }
    let began = std::time::Instant::now();
    let scale = format!("scale='min({max_width},iw)':-2");
    let output = Command::new(ffmpeg)
        .arg("-y")
        .arg("-v")
        .arg("error")
        .arg("-ss")
        .arg(format!("{at_s:.3}"))
        .arg("-i")
        .arg(file)
        .arg("-frames:v")
        .arg("1")
        .arg("-vf")
        .arg(&scale)
        .arg(out)
        .output()
        .map_err(|err| HostError::Media(format!("failed to launch {}: {err}", ffmpeg.display())))?;
    if !output.status.success() {
        return Err(HostError::Media(format!(
            "ffmpeg thumbnail failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let bytes = fs::metadata(out)
        .map_err(|err| HostError::Media(format!("thumbnail {} missing: {err}", out.display())))?
        .len();
    if bytes == 0 {
        return Err(HostError::Media("ffmpeg wrote an empty thumbnail".into()));
    }
    Ok(ThumbnailResult {
        source: file.display().to_string(),
        output: out.display().to_string(),
        at_s,
        max_width,
        bytes,
        elapsed_ms: began.elapsed().as_millis(),
    })
}

#[cfg(test)]
mod analysis_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn tool(env_key: &str, file_name: &str) -> Option<PathBuf> {
        let path = resolve_tool(None, env_key, file_name, file_name);
        path.exists().then_some(path)
    }

    fn workdir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "widevideo-media-test-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 3 s clip: red (audio) -> blue (silent) -> green (audio), 160x120 @ 25 fps.
    fn synth_av(ffmpeg: &Path, out: &Path) {
        let output = Command::new(ffmpeg)
            .args(["-y", "-v", "error"])
            .args(["-f", "lavfi", "-i", "color=red:s=160x120:d=1"])
            .args(["-f", "lavfi", "-i", "color=blue:s=160x120:d=1"])
            .args(["-f", "lavfi", "-i", "color=green:s=160x120:d=1"])
            .args(["-filter_complex", "[0:v][1:v][2:v]concat=n=3:v=1:a=0,format=yuv420p[v];sine=f=440:d=3,volume=enable='between(t,1,2)':volume=0[a]"])
            .args(["-map", "[v]", "-map", "[a]", "-r", "25"])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .arg(out)
            .output()
            .expect("launch ffmpeg");
        assert!(
            output.status.success(),
            "synthesise clip: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn peaks_silence_scenes_and_thumbnail() {
        let (Some(ffmpeg), Some(ffprobe)) = (
            tool("WIDEVIDEO_FFMPEG", "ffmpeg.exe"),
            tool("WIDEVIDEO_FFPROBE", "ffprobe.exe"),
        ) else {
            eprintln!("skipping media analysis test: no ffmpeg/ffprobe binary found");
            return;
        };
        let dir = workdir("av");
        let clip = dir.join("synth.mp4");
        synth_av(&ffmpeg, &clip);

        let peaks = extract_audio_peaks(&ffmpeg, &clip, 12).unwrap();
        assert_eq!(peaks.peaks.len(), 12);
        assert!(peaks.duration_s > 2.9 && peaks.duration_s < 3.2, "{}", peaks.duration_s);
        assert!(peaks.peak > 0.05, "peak {}", peaks.peak);
        // Buckets 5..7 fall inside the silent second.
        assert!(peaks.peaks[5] < 0.001, "mid silence: {:?}", peaks.peaks);
        assert!(peaks.peaks[1] > 0.05, "start audio: {:?}", peaks.peaks);
        assert!(peaks.peaks.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(extract_audio_peaks(&ffmpeg, &clip, 0).is_err());

        // Stereo peak/RMS buckets for the audio meters follow the same
        // speech/silence/speech layout and keep peak >= RMS.
        let levels = extract_audio_levels(&ffmpeg, &clip, 12).unwrap();
        assert_eq!(levels.peak.len(), 12);
        assert_eq!(levels.rms.len(), 12);
        assert!(levels.peak[1][0] > 0.05 && levels.peak[1][1] > 0.05, "{:?}", levels.peak);
        assert!(levels.peak[5][0] < 0.001 && levels.peak[5][1] < 0.001, "{:?}", levels.peak);
        assert!(levels.rms[1][0] > 0.01 && levels.rms[1][0] <= levels.peak[1][0]);
        assert!(levels
            .peak
            .iter()
            .chain(levels.rms.iter())
            .flatten()
            .all(|v| (0.0..=1.0).contains(v)));
        assert!(extract_audio_levels(&ffmpeg, &clip, 0).is_err());

        let silence = detect_silence(&ffmpeg, &clip, -40.0, 0.3).unwrap();
        assert_eq!(silence.intervals.len(), 1, "{silence:?}");
        let interval = &silence.intervals[0];
        assert!((interval.start_s - 1.0).abs() < 0.15, "{interval:?}");
        assert!((interval.end_s - 2.0).abs() < 0.15, "{interval:?}");
        assert!((silence.total_silence_s - interval.duration_s).abs() < 0.002);
        // min_duration above the gap length finds nothing.
        assert!(detect_silence(&ffmpeg, &clip, -40.0, 2.0).unwrap().intervals.is_empty());

        let scenes = detect_scenes(&ffmpeg, &clip, 0.3).unwrap();
        let times: Vec<f64> = scenes.cuts.iter().map(|c| c.time_s).collect();
        assert_eq!(times.len(), 2, "{scenes:?}");
        assert!((times[0] - 1.0).abs() < 0.05, "{times:?}");
        assert!((times[1] - 2.0).abs() < 0.05, "{times:?}");
        assert!(scenes.cuts.iter().all(|c| c.score >= 0.3));
        assert!(detect_scenes(&ffmpeg, &clip, 0.99).unwrap().cuts.is_empty());
        assert!(detect_scenes(&ffmpeg, &clip, 2.0).is_err());

        let analysis = analyze_media(&ffmpeg, &ffprobe, &clip, &AnalyzeOptions::default()).unwrap();
        assert!(analysis.summary.video.is_some());
        assert!(analysis.summary.audio.is_some());
        assert_eq!(analysis.silence.as_ref().unwrap().intervals.len(), 1);
        assert_eq!(analysis.scenes.as_ref().unwrap().cuts.len(), 2);
        assert!(analysis.summary_line.contains("h264"));

        // Audio-only: silence runs, scenes are absent.
        let audio = dir.join("tone.wav");
        let gen = Command::new(&ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "sine=f=440:d=2", "-af", "volume=0:enable='between(t,0.5,1.5)'"])
            .arg(&audio)
            .output()
            .unwrap();
        assert!(gen.status.success());
        let analysis = analyze_media(&ffmpeg, &ffprobe, &audio, &AnalyzeOptions::default()).unwrap();
        assert!(analysis.summary.audio.is_some());
        assert!(analysis.scenes.is_none());
        let intervals = &analysis.silence.unwrap().intervals;
        assert_eq!(intervals.len(), 1, "{intervals:?}");
        assert!((intervals[0].start_s - 0.5).abs() < 0.2, "{intervals:?}");
        assert!((intervals[0].end_s - 1.5).abs() < 0.2, "{intervals:?}");

        // Video-only: scenes run, silence is absent.
        let video = dir.join("mute.mp4");
        let gen = Command::new(&ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "color=red:s=80x60:d=1", "-f", "lavfi", "-i", "color=blue:s=80x60:d=1"])
            .args(["-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0,format=yuv420p[v]", "-map", "[v]"])
            .args(["-r", "25", "-c:v", "libx264", "-preset", "ultrafast"])
            .arg(&video)
            .output()
            .unwrap();
        assert!(gen.status.success());
        let analysis = analyze_media(&ffmpeg, &ffprobe, &video, &AnalyzeOptions::default()).unwrap();
        assert!(analysis.silence.is_none());
        assert_eq!(analysis.scenes.unwrap().cuts.len(), 1);

        let thumb = dir.join("thumbs").join("t.png");
        let result = extract_thumbnail(&ffmpeg, &clip, &thumb, 0.5, 80).unwrap();
        assert!(result.bytes > 0);
        assert!(thumb.exists());
        assert_eq!(result.max_width, 80);
        assert!(extract_thumbnail(&ffmpeg, &clip, &thumb, 0.5, 4).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}

fn compute_psnr(ffmpeg: &Path, reference: &Path, candidate: &Path) -> Result<Option<f64>, HostError> {
    let output = Command::new(ffmpeg)
        .arg("-hide_banner")
        .arg("-nostats")
        .arg("-i")
        .arg(reference)
        .arg("-i")
        .arg(candidate)
        .arg("-lavfi")
        .arg("[0:v][1:v]psnr")
        .arg("-f")
        .arg("null")
        .arg("-")
        .output()
        .map_err(|err| HostError::Media(format!("failed to launch {}: {err}", ffmpeg.display())))?;
    let text = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Ok(None);
    }
    // Example: [Parsed_psnr_0 @ ...] PSNR y:44.1 u:... average:45.6 min:... max:...
    let avg = text
        .split("average:")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|v| v.parse::<f64>().ok());
    Ok(avg.map(|v| if v >= 100.0 { f64::INFINITY } else { v }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn melt_available() -> bool {
        Path::new(r"C:\Program Files\Kdenlive\bin\melt.exe").exists()
            || std::env::var("WIDEVIDEO_MELT")
                .map(|value| Path::new(&value).exists())
                .unwrap_or(false)
    }

    #[test]
    fn progress_parser_reads_melt_lines() {
        assert_eq!(
            parse_melt_progress("Current Frame:          2, percentage:         20"),
            Some((2, 20))
        );
        assert_eq!(
            parse_melt_progress("Current Frame: 10, percentage: 100.0"),
            Some((10, 100))
        );
        assert_eq!(parse_melt_progress("mlt_repository_init: failed to dlopen"), None);
        assert_eq!(parse_melt_progress("Current Frame: x, percentage: 1"), None);
    }

    #[test]
    fn bundled_tool_candidates_prefer_media_bin() {
        let exe_dir = Path::new("C:/apps/widevideo");
        let candidates = bundled_tool_candidates(exe_dir, "melt.exe");
        assert_eq!(
            candidates[0],
            exe_dir.join("media").join("bin").join("melt.exe")
        );
        assert_eq!(candidates[1], exe_dir.join("melt.exe"));
        assert_eq!(
            candidates[2],
            Path::new("C:/apps").join("media").join("bin").join("melt.exe")
        );
    }

    #[test]
    fn melt_runtime_uses_melt_directory_and_absolutizes_child_paths() {
        let melt = Path::new("C:/Program Files/Kdenlive/bin/melt.exe");
        let runtime = MeltRuntime::for_melt(melt);
        assert_eq!(runtime.program, melt);
        if Path::new("C:/Program Files/Kdenlive/bin").is_dir() {
            assert_eq!(
                runtime.working_dir.as_deref(),
                Some(Path::new("C:/Program Files/Kdenlive/bin"))
            );
        }
        let absolute = absolute_for_child(Path::new("clips/out.mp4"));
        assert!(absolute.is_absolute());
        assert!(absolute.ends_with(Path::new("clips").join("out.mp4")));
        assert_eq!(absolute_for_child(&absolute), absolute);
    }

    #[test]
    fn cancellable_render_reports_progress_and_cleans_up_partial_output() {
        if !melt_available() {
            eprintln!("skipping cancellable render test: no melt binary found");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "widevideo-media-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let project = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join("av.kdenlive");
        let out = dir.join("cancelled.mp4");
        let mut options = RenderOptions::new(&out);
        options.frames = 25;
        options.start = 0;
        options.preset = "ultrafast".into();
        options.crf = 30;

        let seen: RefCell<Vec<RenderProgress>> = RefCell::new(Vec::new());
        let cancel_flag = Cell::new(false);
        let result = {
            let mut on_progress = |progress: RenderProgress| {
                seen.borrow_mut().push(progress);
                cancel_flag.set(true);
            };
            let mut should_cancel = || cancel_flag.get();
            render_project_with_control(
                &project,
                &options,
                Some(RenderControl {
                    on_progress: &mut on_progress,
                    should_cancel: &mut should_cancel,
                }),
            )
        };
        let err = result.expect_err("cancelled render must not succeed");
        assert!(matches!(err, HostError::RenderCancelled(_)), "{err}");
        let progress = seen.borrow();
        let first = *progress.first().expect("melt reported progress before cancel");
        assert_eq!(first.frames_total, 25);
        assert!(first.frames_done >= 1 && first.frames_done <= 25);
        assert!(first.percent < 100, "{first:?}");
        assert!(!out.exists(), "partial output should be removed after cancel");

        let _ = fs::remove_dir_all(&dir);
    }

    /// The in-process renderer must produce the same picture as the melt
    /// fallback for a draft-sized still. Skipped when no MLT runtime or no
    /// ffmpeg for the PSNR check is available.
    #[test]
    fn native_still_render_matches_melt_draft_output() {
        if !melt_available() {
            eprintln!("skipping native parity test: no melt binary found");
            return;
        }
        let project = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join("av.kdenlive");
        if !project.is_file() {
            eprintln!("skipping native parity test: corpus project missing");
            return;
        }
        let melt = resolve_tool(None, "WIDEVIDEO_MELT", "melt.exe", "melt.exe");
        let ffmpeg = resolve_sibling_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", &melt);
        if !ffmpeg.is_file() {
            eprintln!("skipping native parity test: no ffmpeg binary found");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "widevideo-media-parity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let native_out = dir.join("native.png");
        let draft = (160u32, 90u32);
        if crate::mlt_native::render_frame_png(
            &melt,
            &project,
            25,
            &native_out,
            Some(draft),
        )
        .is_none()
        {
            eprintln!("skipping native parity test: native MLT unavailable");
            let _ = fs::remove_dir_all(&dir);
            return;
        }

        let source = widevideo_core::Profile::hd_1080p25();
        let profile_file = write_draft_profile(&source, draft.0, draft.1).unwrap();
        let melt_out = dir.join("melt.png");
        let runtime = MeltRuntime::for_melt(&melt);
        let mut cmd = Command::new(&runtime.program);
        runtime.configure(&mut cmd);
        cmd.arg("-profile")
            .arg(&profile_file)
            .arg(absolute_for_child(&project))
            .arg("in=25")
            .arg("out=25")
            .arg("-consumer")
            .arg(format!("avformat:{}", melt_out.display()))
            .arg("vcodec=png")
            .arg("real_time=-1")
            .arg("an=1");
        let output = cmd.output().unwrap();
        let _ = fs::remove_file(&profile_file);
        assert!(
            output.status.success(),
            "melt failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let psnr = compute_psnr(&ffmpeg, &melt_out, &native_out)
            .unwrap()
            .expect("psnr between stills");
        assert!(
            psnr >= 35.0,
            "native draft frame diverged from melt: {psnr:.2} dB"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
