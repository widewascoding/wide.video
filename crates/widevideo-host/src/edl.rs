//! CMX3600 EDL export from the project timeline and import into the timeline.
//!
//! The EDL is a cut list: every clip on every track becomes one event in
//! record order, with source and record timecodes at the project frame rate
//! (non-drop-frame, nominal integer fps). Titles and generators use the `AX`
//! reel. Speed changes, transitions and filters cannot be expressed in
//! CMX3600, so they are reported as warnings instead of being silently lost.
//!
//! Import reads a non-drop-frame cut list back into typed operations: each
//! event is matched to a bin source (by `* SOURCE FILE:` path, reel name or
//! clip name; a `SOURCE FILE` that exists next to the EDL is added to the bin)
//! and placed on the video (`V`, `V2`, ...) or audio (`A`, `A2`, ...) track of
//! that channel. Generator (`AX`) events and events with no matching media are
//! skipped with warnings.

use widevideo_core::{Clip, Frame, FrameRate, Operation, Project, Source, Track, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// CMX3600 event numbers have three digits.
pub const MAX_EDL_EVENTS: usize = 999;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdlResult {
    /// The CMX3600 document text (LF line endings, trailing newline).
    pub edl: String,
    pub title: String,
    /// Nominal integer timecode rate used in the EDL.
    pub fps: u32,
    pub events: usize,
    /// Human-readable notes about timeline features CMX3600 cannot carry.
    pub warnings: Vec<String>,
}

pub(crate) fn nominal_frame_rate(rate: FrameRate) -> u32 {
    let rounded = (u64::from(rate.num) + u64::from(rate.den) / 2) / u64::from(rate.den);
    rounded.clamp(1, 99) as u32
}

/// Format a non-negative frame index as non-drop-frame timecode `HH:MM:SS:FF`
/// at the given nominal integer frame rate.
pub fn frame_to_timecode(frame: i64, fps: u32) -> Result<String, String> {
    if fps == 0 || fps > 99 {
        return Err(format!("timecode rate {fps} is outside 1..=99"));
    }
    if frame < 0 {
        return Err(format!("cannot format negative frame {frame} as timecode"));
    }
    let fps = i64::from(fps);
    let frames = frame % fps;
    let total_seconds = frame / fps;
    let seconds = total_seconds % 60;
    let total_minutes = total_seconds / 60;
    let minutes = total_minutes % 60;
    let hours = total_minutes / 60;
    if hours > 99 {
        return Err(format!(
            "frame {frame} is beyond 99 hours of timecode at {fps} fps"
        ));
    }
    Ok(format!("{hours:02}:{minutes:02}:{seconds:02}:{frames:02}"))
}

/// Sanitise a title for the `TITLE:` header: one line, no control characters.
fn clean_title(raw: &str) -> String {
    let line: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(80).collect()
}

/// Build an 8-character CMX reel name from a media path or caption. Generators
/// and titles use `AX`.
fn reel_name(resource: Option<&str>, is_generator: bool) -> String {
    if is_generator {
        return "AX".into();
    }
    let Some(resource) = resource else {
        return "AX".into();
    };
    // Strip any trailing directory, then the extension.
    let base = resource
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(resource);
    let stem = match base.rsplit_once('.') {
        Some((head, _ext)) if !head.is_empty() => head,
        _ => base,
    };
    let cleaned: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .map(|c| c.to_ascii_uppercase())
        .take(8)
        .collect();
    if cleaned.is_empty() {
        "AX".into()
    } else {
        cleaned
    }
}

fn clip_name(clip: &Clip, source_caption: Option<&str>, resource: Option<&str>) -> String {
    let raw = clip
        .label
        .as_deref()
        .or(source_caption)
        .or_else(|| {
            resource.and_then(|r| {
                r.rsplit(|c| c == '/' || c == '\\')
                    .next()
                    .filter(|s| !s.is_empty())
            })
        })
        .unwrap_or(&clip.id);
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cleaned.trim().chars().take(120).collect()
}

struct PendingEvent {
    start: Frame,
    order: usize,
    track_index: usize,
    channel: String,
    reel: String,
    src_in: Frame,
    src_out: Frame,
    rec_in: Frame,
    rec_out: Frame,
    name: String,
    resource: Option<String>,
}

/// Export the project timeline as a CMX3600 EDL.
///
/// `title` overrides the `TITLE:` header (defaults to the project name). Each
/// clip becomes one cut event (`C`) on a `V` (video) or `A`/`A2`/... (audio)
/// channel, sorted by record-in time with video before audio on ties.
pub fn export_edl(project: &Project, title: Option<&str>) -> Result<EdlResult, String> {
    let fps = nominal_frame_rate(project.profile.frame_rate);
    let header_title = clean_title(title.unwrap_or(&project.name));
    let header_title = if header_title.is_empty() {
        "UNTITLED".to_string()
    } else {
        header_title
    };

    let mut events: Vec<PendingEvent> = Vec::new();
    let mut audio_index = 0usize;
    let mut speed_clips = 0usize;
    let mut generator_clips = 0usize;
    let mut order = 0usize;

    for (track_index, track) in project.sequence.tracks.iter().enumerate() {
        let channel = match track.kind {
            TrackKind::Video => "V".to_string(),
            TrackKind::Audio => {
                audio_index += 1;
                if audio_index == 1 {
                    "A".to_string()
                } else {
                    format!("A{audio_index}")
                }
            }
        };
        for clip in &track.clips {
            let source = clip
                .source_id
                .as_deref()
                .and_then(|id| project.bin.iter().find(|s| s.id == id));
            let resource: Option<&str> = match source {
                Some(source) if !source.resource.is_empty() => Some(source.resource.as_str()),
                _ => clip.resource.as_deref().filter(|r| !r.is_empty()),
            };
            let is_generator = resource.is_none();
            if is_generator {
                generator_clips += 1;
            }
            if (clip.speed - 1.0).abs() > 1e-9 {
                speed_clips += 1;
            }
            let rec_in = clip.start;
            let rec_out = clip.start + clip.duration;
            let src_in = clip.source_in.max(Frame::ZERO);
            if rec_in < Frame::ZERO || rec_out <= rec_in {
                return Err(format!(
                    "clip '{}' has an invalid record range [{} , {})",
                    clip.id, rec_in, rec_out
                ));
            }
            // Source consumed by this clip: non-1x speeds extend (or shorten)
            // the source range proportionally.
            let consumed = ((clip.duration.0 as f64) * clip.speed.clamp(0.01, 100.0)).round() as i64;
            let src_out = src_in + Frame(consumed.max(1));
            events.push(PendingEvent {
                start: clip.start,
                order,
                track_index,
                channel: channel.clone(),
                reel: reel_name(resource, is_generator),
                src_in,
                src_out,
                rec_in,
                rec_out,
                name: clip_name(clip, source.and_then(|s| s.caption.as_deref()), resource),
                resource: resource.map(str::to_string),
            });
            order += 1;
        }
    }

    if events.len() > MAX_EDL_EVENTS {
        return Err(format!(
            "timeline has {} clips; CMX3600 EDL supports at most {MAX_EDL_EVENTS} events",
            events.len()
        ));
    }

    events.sort_by_key(|event| {
        let video_first = match project.sequence.tracks[event.track_index].kind {
            TrackKind::Video => 0u8,
            TrackKind::Audio => 1u8,
        };
        (
            event.start.0,
            video_first,
            event.track_index,
            event.order,
        )
    });

    let mut edl = String::new();
    edl.push_str(&format!("TITLE: {header_title}\n"));
    edl.push_str("FCM: NON-DROP FRAME\n");
    edl.push('\n');
    for (index, event) in events.iter().enumerate() {
        let number = index + 1;
        let src_in = frame_to_timecode(event.src_in.0, fps)?;
        let src_out = frame_to_timecode(event.src_out.0, fps)?;
        let rec_in = frame_to_timecode(event.rec_in.0, fps)?;
        let rec_out = frame_to_timecode(event.rec_out.0, fps)?;
        edl.push_str(&format!(
            "{number:03}  {:<8} {:<5} {:<4} {:>3} {src_in} {src_out} {rec_in} {rec_out}\n",
            event.reel, event.channel, "C", ""
        ));
        edl.push_str(&format!("* FROM CLIP NAME: {}\n", event.name));
        if let Some(resource) = &event.resource {
            let cleaned: String = resource
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            edl.push_str(&format!("* SOURCE FILE: {}\n", cleaned.trim()));
        }
    }

    let mut warnings = Vec::new();
    let transitions = project.sequence.transitions.len();
    if transitions > 0 {
        warnings.push(format!(
            "{transitions} transition(s) are not exported; CMX3600 output contains cuts only"
        ));
    }
    if speed_clips > 0 {
        warnings.push(format!(
            "{speed_clips} clip(s) run at non-1x speed; source ranges are scaled but CMX3600 cannot express speed changes"
        ));
    }
    let effects: usize = project
        .sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .map(|clip| clip.effects.len())
        .sum();
    if effects > 0 {
        warnings.push(format!(
            "{effects} clip effect(s) are not exported; CMX3600 does not carry filters"
        ));
    }
    if generator_clips > 0 {
        warnings.push(format!(
            "{generator_clips} title/generator clip(s) use the AX reel with no media file"
        ));
    }

    Ok(EdlResult {
        edl,
        title: header_title,
        fps,
        events: events.len(),
        warnings,
    })
}

/// One event line of a parsed CMX3600 EDL, with times converted to frames at
/// the nominal integer project frame rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdlEvent {
    /// Event number from the first column (1..=999).
    pub number: u32,
    /// Reel name as written in the EDL (e.g. `A001_C00`, `AX`).
    pub reel: String,
    /// Channel as written, upper-cased: `V`, `V2`, `A`, `A2`, ...
    pub channel: String,
    /// Transition code (`C` cut, `D` dissolve, `W` wipe, `K` key).
    pub transition: String,
    /// Source in/out in frames (source range consumed).
    pub src_in: i64,
    pub src_out: i64,
    /// Record in/out in frames (timeline range).
    pub rec_in: i64,
    pub rec_out: i64,
    /// `* FROM CLIP NAME:` comment, when present.
    pub clip_name: Option<String>,
    /// `* SOURCE FILE:` comment, when present.
    pub source_file: Option<String>,
}

/// A parsed CMX3600 document (before matching against a project bin).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedEdl {
    pub title: Option<String>,
    /// The `FCM:` value, when present (e.g. `NON-DROP FRAME`).
    pub fcm: Option<String>,
    pub events: Vec<EdlEvent>,
    /// Notes about syntax the importer accepted but simplified (non-cut
    /// transitions become straight cuts, mismatched ranges use the record
    /// duration).
    pub warnings: Vec<String>,
}

/// Result of importing an EDL into typed edit operations: apply
/// `operations` as one transaction to place the clips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdlImport {
    pub title: Option<String>,
    pub fps: u32,
    /// The operations that add the needed tracks and sources, then the clips.
    pub operations: Vec<Operation>,
    /// Events turned into clips.
    pub events: usize,
    /// Events skipped (generator `AX` reel, or no matching media).
    pub skipped: usize,
    /// Bin sources added for `SOURCE FILE` paths that exist on disk.
    pub sources_created: usize,
    /// Tracks added because the project had no track for that channel.
    pub tracks_created: usize,
    pub warnings: Vec<String>,
}

/// Parse a non-drop-frame timecode `HH:MM:SS:FF` into a frame index at the
/// given nominal integer rate. Drop-frame timecodes (`;` separator) are
/// refused rather than misread.
pub fn timecode_to_frame(tc: &str, fps: u32) -> Result<i64, String> {
    if fps == 0 || fps > 99 {
        return Err(format!("timecode rate {fps} is outside 1..=99"));
    }
    let tc = tc.trim();
    if tc.contains(';') {
        return Err(format!(
            "drop-frame timecode '{tc}' is not supported (convert the EDL to non-drop frame first)"
        ));
    }
    let parts: Vec<&str> = tc.split(':').collect();
    if parts.len() != 4 {
        return Err(format!("expected timecode HH:MM:SS:FF, found '{tc}'"));
    }
    let mut values = [0i64; 4];
    for (slot, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 2 || !part.chars().all(|c| c.is_ascii_digit()) {
            return Err(format!("expected timecode HH:MM:SS:FF, found '{tc}'"));
        }
        values[slot] = part
            .parse::<i64>()
            .map_err(|_| format!("expected timecode HH:MM:SS:FF, found '{tc}'"))?;
    }
    let [hh, mm, ss, ff] = values;
    if mm >= 60 || ss >= 60 {
        return Err(format!("timecode '{tc}' has minutes or seconds above 59"));
    }
    if ff >= i64::from(fps) {
        return Err(format!(
            "timecode '{tc}' has frame {ff} outside the nominal {fps} fps rate"
        ));
    }
    Ok(((hh * 60 + mm) * 60 + ss) * i64::from(fps) + ff)
}

/// Map a CMX channel name to a track kind and 1-based channel number:
/// `V`/`V1`/`V2`... are video channels, `A`/`A1`/`A2`... audio channels.
fn parse_channel(channel: &str) -> Result<(TrackKind, usize), String> {
    let upper = channel.to_ascii_uppercase();
    let mut chars = upper.chars();
    let kind = match chars.next() {
        Some('V') => TrackKind::Video,
        Some('A') => TrackKind::Audio,
        _ => {
            return Err(format!(
                "unsupported channel '{channel}' (expected V, V2, A, A2, ...)"
            ))
        }
    };
    let rest: String = chars.collect();
    let index = if rest.is_empty() {
        1usize
    } else if rest.chars().all(|c| c.is_ascii_digit()) {
        rest.parse::<usize>()
            .map_err(|_| format!("unsupported channel '{channel}'"))?
    } else {
        return Err(format!(
            "unsupported channel '{channel}' (expected V, V2, A, A2, ...)"
        ));
    };
    if index == 0 || index > 99 {
        return Err(format!("channel number in '{channel}' is outside 1..=99"));
    }
    Ok((kind, index))
}

/// Parse a CMX3600 EDL text at the nominal integer rate `fps`.
///
/// Header lines `TITLE:` / `FCM:` / `AUD:` / `VID:` are read; `FCM: DROP FRAME`
/// and drop-frame timecodes are refused. Event lines are `NNN REEL CHANNEL
/// TRANSITION [DURATION] SRC_IN SRC_OUT REC_IN REC_OUT`; `* FROM CLIP NAME:`
/// and `* SOURCE FILE:` comments attach to the preceding event. Non-cut
/// transitions are accepted and reported as warnings (they become hard cuts),
/// as are events whose source range differs from their record range.
pub fn parse_edl(text: &str, fps: u32) -> Result<ParsedEdl, String> {
    if fps == 0 || fps > 99 {
        return Err(format!("timecode rate {fps} is outside 1..=99"));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut title: Option<String> = None;
    let mut fcm: Option<String> = None;
    let mut events: Vec<EdlEvent> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(comment) = trimmed.strip_prefix('*') {
            let comment = comment.trim();
            if let Some((key, value)) = comment.split_once(':') {
                let key = key.trim().to_ascii_uppercase();
                let value = value.trim();
                if let Some(event) = events.last_mut() {
                    if key == "FROM CLIP NAME" && !value.is_empty() {
                        event.clip_name = Some(value.to_string());
                    } else if key == "SOURCE FILE" && !value.is_empty() {
                        event.source_file = Some(value.to_string());
                    }
                }
            }
            continue;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if !tokens[0].chars().all(|c| c.is_ascii_digit()) {
            // Header line: `KEY: value` or `KEY value` for the known keys.
            let (key, value) = match trimmed.split_once(':') {
                Some((key, value)) => (key.trim().to_ascii_uppercase(), value.trim().to_string()),
                None => {
                    let mut parts = trimmed.splitn(2, char::is_whitespace);
                    let key = parts.next().unwrap_or("").to_ascii_uppercase();
                    (key, parts.next().unwrap_or("").trim().to_string())
                }
            };
            match key.as_str() {
                "TITLE" => {
                    if !value.is_empty() {
                        title = Some(value);
                    }
                }
                "FCM" => {
                    let upper = value.to_ascii_uppercase();
                    if upper.contains("DROP") && !upper.contains("NON-DROP") && !upper.contains("NON DROP") {
                        return Err(format!(
                            "line {line_no}: drop-frame EDLs are not supported (FCM: {value})"
                        ));
                    }
                    if upper.is_empty() {
                        return Err(format!("line {line_no}: FCM header has no value"));
                    }
                    fcm = Some(value.clone());
                    if !upper.contains("NON-DROP") && !upper.contains("NON DROP") {
                        warnings.push(format!(
                            "line {line_no}: unrecognised FCM value '{value}'; timecodes are read as non-drop-frame"
                        ));
                    }
                }
                "AUD" | "VID" => {}
                _ => {
                    return Err(format!(
                        "line {line_no}: unrecognised EDL line '{trimmed}'"
                    ));
                }
            }
            continue;
        }
        if tokens.len() < 8 {
            return Err(format!(
                "line {line_no}: expected an EDL event (number, reel, channel, transition, source in/out, record in/out), found '{trimmed}'"
            ));
        }
        let number: u32 = tokens[0]
            .parse()
            .map_err(|_| format!("line {line_no}: invalid event number '{}'", tokens[0]))?;
        if number == 0 || number as usize > MAX_EDL_EVENTS {
            return Err(format!(
                "line {line_no}: event number {number} is outside 1..={MAX_EDL_EVENTS}"
            ));
        }
        let reel = tokens[1].to_string();
        if reel.is_empty() {
            return Err(format!("line {line_no}: event {number} has no reel name"));
        }
        let channel = tokens[2].to_ascii_uppercase();
        parse_channel(&channel).map_err(|err| format!("line {line_no}: {err}"))?;
        let transition = tokens[3].to_ascii_uppercase();
        let rest = &tokens[4..];
        let timecodes: &[&str] = match rest.len() {
            4 => rest,
            5 => {
                // `TRANS` is followed by a three-character transition duration
                // such as `024`; cuts do not use it.
                if !rest[0].chars().all(|c| c.is_ascii_digit()) {
                    return Err(format!(
                        "line {line_no}: unexpected token '{}' after the transition code",
                        rest[0]
                    ));
                }
                &rest[1..]
            }
            _ => {
                return Err(format!(
                    "line {line_no}: expected 4 timecodes (source in/out, record in/out) after the transition code, found '{}'",
                    rest.join(" ")
                ));
            }
        };
        let mut values = [0i64; 4];
        for (slot, tc) in timecodes.iter().enumerate() {
            values[slot] = timecode_to_frame(tc, fps)
                .map_err(|err| format!("line {line_no}: event {number}: {err}"))?;
        }
        let [src_in, src_out, rec_in, rec_out] = values;
        if rec_out <= rec_in {
            return Err(format!(
                "line {line_no}: event {number} has a non-positive record range ({} to {})",
                timecodes[2], timecodes[3]
            ));
        }
        if src_out < src_in {
            return Err(format!(
                "line {line_no}: event {number} has a negative source range ({} to {})",
                timecodes[0], timecodes[1]
            ));
        }
        if transition != "C" {
            let name = match transition.as_str() {
                "D" => "dissolve",
                "W" => "wipe",
                "K" => "key",
                _ => "non-cut transition",
            };
            warnings.push(format!(
                "event {number} uses transition '{transition}' ({name}) which CMX3600 import cannot represent; imported as a straight cut"
            ));
        }
        let duration = rec_out - rec_in;
        if src_out - src_in != duration {
            warnings.push(format!(
                "event {number}: source range is {} frame(s) but the record range is {duration} frame(s); using the record duration at normal speed",
                src_out - src_in
            ));
        }
        events.push(EdlEvent {
            number,
            reel,
            channel,
            transition,
            src_in,
            src_out,
            rec_in,
            rec_out,
            clip_name: None,
            source_file: None,
        });
    }

    Ok(ParsedEdl {
        title,
        fcm,
        events,
        warnings,
    })
}

pub(crate) fn normalise_resource(resource: &str) -> String {
    resource.trim().replace('\\', "/")
}

fn same_text(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

pub(crate) fn matches_clip_name(source: &Source, name: &str) -> bool {
    let needle = name.trim();
    if needle.is_empty() {
        return false;
    }
    if source.caption.as_deref().is_some_and(|c| same_text(c, needle)) {
        return true;
    }
    if same_text(&source.id, needle) {
        return true;
    }
    let resource = source.resource.trim();
    if resource.is_empty() {
        return false;
    }
    let base = resource
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(resource);
    if same_text(base, needle) {
        return true;
    }
    match base.rsplit_once('.') {
        Some((stem, _ext)) if !stem.is_empty() => same_text(stem, needle),
        _ => false,
    }
}

/// Find the bin source for an EDL event, adding a new bin source when the
/// `* SOURCE FILE:` comment names a file that exists on disk.
fn resolve_event_source(
    project: &Project,
    new_sources: &mut Vec<Source>,
    next_source: &mut usize,
    event: &EdlEvent,
    base_dir: Option<&Path>,
    warnings: &mut Vec<String>,
) -> Option<String> {
    if let Some(file) = event
        .source_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let raw = PathBuf::from(file);
        let candidate = if raw.is_absolute() {
            raw.clone()
        } else if let Some(dir) = base_dir {
            dir.join(&raw)
        } else {
            raw.clone()
        };
        // Match the literal `SOURCE FILE` path and, for relative paths, the
        // same file resolved against the EDL's directory.
        let mut wanted = vec![normalise_resource(file)];
        let candidate_norm = normalise_resource(&candidate.display().to_string());
        if candidate_norm != wanted[0] {
            wanted.push(candidate_norm);
        }
        if let Some(source) = project
            .bin
            .iter()
            .chain(new_sources.iter())
            .find(|source| {
                let resource = normalise_resource(&source.resource);
                !resource.is_empty() && wanted.iter().any(|w| *w == resource)
            })
        {
            return Some(source.id.clone());
        }
        let existing = if raw.is_file() {
            Some((raw.clone(), raw.display().to_string()))
        } else if candidate.is_file() {
            Some((candidate.clone(), candidate.display().to_string()))
        } else {
            None
        };
        if let Some((path, stored)) = existing {
            let mut id = format!("edl-src-{next_source}");
            while project
                .bin
                .iter()
                .chain(new_sources.iter())
                .any(|source| source.id == id)
            {
                *next_source += 1;
                id = format!("edl-src-{next_source}");
            }
            *next_source += 1;
            let caption = event
                .clip_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                });
            new_sources.push(Source {
                id: id.clone(),
                service: "avformat-novalidate".into(),
                resource: stored,
                length: Some(Frame(event.src_out.max(1))),
                caption,
                hash: None,
                extra: Default::default(),
                title: None,
            });
            return Some(id);
        }
        warnings.push(format!(
            "event {}: media file '{}' was not found",
            event.number,
            candidate.display()
        ));
    }
    // Match by reel name next (CMX reel names are upper-case; compare
    // case-insensitively).
    let wanted_reel = event.reel.trim().to_ascii_uppercase();
    if let Some(source) = project.bin.iter().chain(new_sources.iter()).find(|source| {
        let resource = source.resource.trim();
        !resource.is_empty() && reel_name(Some(resource), false) == wanted_reel
    }) {
        return Some(source.id.clone());
    }
    // Finally match the `FROM CLIP NAME` comment against captions, ids and
    // file names of bin sources.
    if let Some(name) = event.clip_name.as_deref() {
        if let Some(source) = project
            .bin
            .iter()
            .chain(new_sources.iter())
            .find(|source| matches_clip_name(source, name))
        {
            return Some(source.id.clone());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ensure_channel_track(
    kind: TrackKind,
    index: usize,
    video_ids: &mut Vec<String>,
    audio_ids: &mut Vec<String>,
    used_ids: &mut HashSet<String>,
    new_tracks: &mut Vec<Track>,
) -> String {
    let (prefix_id, prefix_name) = match kind {
        TrackKind::Video => ("v", "V"),
        TrackKind::Audio => ("a", "A"),
    };
    let list = match kind {
        TrackKind::Video => &mut *video_ids,
        TrackKind::Audio => &mut *audio_ids,
    };
    while list.len() < index {
        let number = list.len() + 1;
        let mut suffix = number;
        let mut id = format!("{prefix_id}{suffix}");
        while used_ids.contains(&id) {
            suffix += 1;
            id = format!("{prefix_id}{suffix}");
        }
        used_ids.insert(id.clone());
        new_tracks.push(Track {
            id: id.clone(),
            kind,
            name: format!("{prefix_name}{number}"),
            muted: false,
            hidden: false,
            locked: false,
            height: 67,
            clips: Vec::new(),
            effects: Vec::new(),
        });
        list.push(id);
    }
    list[index - 1].clone()
}

/// Import a CMX3600 EDL as typed operations for `project`.
///
/// Each event is matched to a source in the bin (or a new source when its
/// `SOURCE FILE` exists, resolved against `base_dir` for relative paths) and
/// added to the track of its channel: `V`/`V1` is the first video track, `V2`
/// the second, `A` is the first audio track, `A2` the second, and so on;
/// missing tracks up to the channel number are created (`AddTrack`). Events on
/// the `AX` (generator/title) reel and events with no matching source are
/// skipped with warnings. Overlaps with existing clips or between events, and
/// malformed input, are refused before anything is changed.
pub fn import_edl(
    project: &Project,
    text: &str,
    base_dir: Option<&Path>,
) -> Result<EdlImport, String> {
    let fps = nominal_frame_rate(project.profile.frame_rate);
    let parsed = parse_edl(text, fps)?;
    if parsed.events.is_empty() {
        return Err("EDL contains no events".into());
    }
    let mut warnings = parsed.warnings;
    let mut new_sources: Vec<Source> = Vec::new();
    let mut next_source = 1usize;
    let mut skipped = 0usize;

    struct Ready {
        event: EdlEvent,
        kind: TrackKind,
        channel_index: usize,
        source_id: String,
        track_id: String,
    }

    let mut ready: Vec<Ready> = Vec::new();
    for event in &parsed.events {
        if event.reel.eq_ignore_ascii_case("AX") {
            skipped += 1;
            warnings.push(format!(
                "event {} uses reel AX (title/generator) with no media file and was skipped",
                event.number
            ));
            continue;
        }
        let (kind, channel_index) = parse_channel(&event.channel)
            .map_err(|err| format!("event {}: {err}", event.number))?;
        match resolve_event_source(
            project,
            &mut new_sources,
            &mut next_source,
            event,
            base_dir,
            &mut warnings,
        ) {
            Some(source_id) => ready.push(Ready {
                event: event.clone(),
                kind,
                channel_index,
                source_id,
                track_id: String::new(),
            }),
            None => {
                skipped += 1;
                let name = event
                    .clip_name
                    .as_deref()
                    .map(|name| format!(" / clip '{name}'"))
                    .unwrap_or_default();
                warnings.push(format!(
                    "event {}: no bin source matches reel '{}'{name} and no media file was found; skipped",
                    event.number, event.reel
                ));
            }
        }
    }
    if ready.is_empty() {
        return Err(format!(
            "EDL has no importable events: {}",
            warnings.join("; ")
        ));
    }

    // Allocate target tracks for the channels the importable events use.
    let mut video_ids: Vec<String> = project
        .sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
        .map(|track| track.id.clone())
        .collect();
    let mut audio_ids: Vec<String> = project
        .sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .map(|track| track.id.clone())
        .collect();
    let mut used_ids: HashSet<String> = project
        .sequence
        .tracks
        .iter()
        .map(|track| track.id.clone())
        .collect();
    let mut new_tracks: Vec<Track> = Vec::new();
    for entry in &mut ready {
        entry.track_id = ensure_channel_track(
            entry.kind,
            entry.channel_index,
            &mut video_ids,
            &mut audio_ids,
            &mut used_ids,
            &mut new_tracks,
        );
    }

    // Refuse overlaps before building any operation: with existing clips on
    // the target track, and between imported events.
    let existing: Vec<(String, i64, i64, String)> = project
        .sequence
        .tracks
        .iter()
        .flat_map(|track| {
            track.clips.iter().map(move |clip| {
                (
                    track.id.clone(),
                    clip.start.0,
                    clip.start.0 + clip.duration.0,
                    clip.id.clone(),
                )
            })
        })
        .collect();
    let mut placed: Vec<(String, i64, i64, u32)> = Vec::new();
    for entry in &ready {
        let (start, end) = (entry.event.rec_in, entry.event.rec_out);
        for (track_id, clip_start, clip_end, clip_id) in &existing {
            if *track_id == entry.track_id && start < *clip_end && *clip_start < end {
                return Err(format!(
                    "EDL event {} [{} , {}) overlaps existing clip '{}' [{} , {}) on track '{}'",
                    entry.event.number, start, end, clip_id, clip_start, clip_end, entry.track_id
                ));
            }
        }
        for (track_id, other_start, other_end, other_number) in &placed {
            if *track_id == entry.track_id && start < *other_end && *other_start < end {
                return Err(format!(
                    "EDL event {} [{} , {}) overlaps event {} [{} , {}) on track '{}'",
                    entry.event.number, start, end, other_number, other_start, other_end,
                    entry.track_id
                ));
            }
        }
        placed.push((entry.track_id.clone(), start, end, entry.event.number));
    }

    let mut operations: Vec<Operation> = Vec::new();
    for track in &new_tracks {
        operations.push(Operation::AddTrack {
            track: track.clone(),
        });
    }
    for source in &new_sources {
        operations.push(Operation::AddSource {
            source: source.clone(),
        });
    }
    // Clips in channel order (video channels first), then by record-in.
    ready.sort_by_key(|entry| {
        (
            entry.kind == TrackKind::Audio,
            entry.channel_index,
            entry.event.rec_in,
            entry.event.number,
        )
    });
    let mut clip_ids: HashSet<String> = project
        .sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter().map(|clip| clip.id.clone()))
        .collect();
    for entry in &ready {
        let mut id = format!("edl-{:03}", entry.event.number);
        let mut suffix = 2usize;
        while !clip_ids.insert(id.clone()) {
            id = format!("edl-{:03}-{suffix}", entry.event.number);
            suffix += 1;
        }
        let label = entry
            .event
            .clip_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        let clip = Clip {
            id,
            source_id: Some(entry.source_id.clone()),
            resource: None,
            start: Frame(entry.event.rec_in),
            duration: Frame(entry.event.rec_out - entry.event.rec_in),
            source_in: Frame(entry.event.src_in),
            speed: 1.0,
            effects: Vec::new(),
            label,
            color: None,
        };
        operations.push(Operation::AddClip {
            track_id: entry.track_id.clone(),
            clip,
        });
    }

    Ok(EdlImport {
        title: parsed.title,
        fps,
        operations,
        events: ready.len(),
        skipped,
        sources_created: new_sources.len(),
        tracks_created: new_tracks.len(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_project() -> Project {
        serde_json::from_value(json!({
            "id": "p-edl",
            "name": "EDL Test: Cut & Colour",
            "profile": {
                "width": 1920, "height": 1080,
                "frame_rate": { "num": 25, "den": 1 },
                "progressive": true,
                "sample_aspect_num": 1, "sample_aspect_den": 1,
                "display_aspect_num": 16, "display_aspect_den": 9,
                "colorspace": 709
            },
            "bin": [
                {
                    "id": "s-a", "service": "avformat-novalidate",
                    "resource": "/media/Shots/A001_C003.mov",
                    "length": 500
                },
                {
                    "id": "s-b", "service": "avformat-novalidate",
                    "resource": "C:\\media\\b-roll.mp4",
                    "length": 500
                }
            ],
            "sequence": {
                "id": "seq",
                "tracks": [
                    {
                        "id": "a1", "kind": "audio", "name": "A1",
                        "clips": [
                            {
                                "id": "a-clip", "source_id": "s-a",
                                "start": 0, "duration": 50, "source_in": 25
                            }
                        ]
                    },
                    {
                        "id": "v1", "kind": "video", "name": "V1",
                        "clips": [
                            {
                                "id": "v-clip", "source_id": "s-a", "label": "Opening shot",
                                "start": 0, "duration": 75, "source_in": 0
                            },
                            {
                                "id": "v-title", "source_id": "s-title",
                                "start": 75, "duration": 25, "source_in": 0
                            },
                            {
                                "id": "v-fast", "source_id": "s-b",
                                "start": 125, "duration": 25, "source_in": 10, "speed": 2.0
                            }
                        ]
                    }
                ],
                "transitions": [
                    {
                        "id": "t1", "service": "luma",
                        "from_track": "a1", "to_track": "v1",
                        "params": {}
                    }
                ]
            }
        }))
        .expect("valid test project")
    }

    #[test]
    fn timecode_formats_frames_and_rejects_bad_values() {
        assert_eq!(frame_to_timecode(0, 25).unwrap(), "00:00:00:00");
        assert_eq!(frame_to_timecode(24, 25).unwrap(), "00:00:00:24");
        assert_eq!(frame_to_timecode(25, 25).unwrap(), "00:00:01:00");
        assert_eq!(frame_to_timecode(25 * 60 * 60, 25).unwrap(), "01:00:00:00");
        assert_eq!(frame_to_timecode(90000, 30).unwrap(), "00:50:00:00");
        assert_eq!(frame_to_timecode(30 * 3600, 30).unwrap(), "01:00:00:00");
        assert_eq!(frame_to_timecode(1, 30).unwrap(), "00:00:00:01");
        assert!(frame_to_timecode(-1, 25).unwrap_err().contains("negative"));
        assert!(frame_to_timecode(0, 0).unwrap_err().contains("rate"));
        assert!(frame_to_timecode(100 * 3600 * 25, 25)
            .unwrap_err()
            .contains("99 hours"));
    }

    #[test]
    fn reel_names_sanitise_paths_and_generators() {
        assert_eq!(reel_name(Some("C:\\media\\A001_C003.mov"), false), "A001_C00");
        assert_eq!(reel_name(Some("/x/my clip.mp4"), false), "MYCLIP");
        assert_eq!(reel_name(None, true), "AX");
        assert_eq!(reel_name(Some(""), false), "AX");
        assert_eq!(reel_name(Some("???.mp4"), false), "AX");
    }

    #[test]
    fn edl_lists_cuts_in_record_order_with_comments_and_warnings() {
        let project = test_project();
        let result = export_edl(&project, None).unwrap();
        assert_eq!(result.title, "EDL Test: Cut & Colour");
        assert_eq!(result.fps, 25);
        assert_eq!(result.events, 4);
        let lines: Vec<&str> = result.edl.lines().collect();
        assert_eq!(lines[0], "TITLE: EDL Test: Cut & Colour");
        assert_eq!(lines[1], "FCM: NON-DROP FRAME");
        assert_eq!(lines[2], "");
        // Record-order: v-clip (0), a-clip (0, video first), v-title (75),
        // v-fast (125).
        assert_eq!(
            lines[3],
            "001  A001_C00 V     C        00:00:00:00 00:00:03:00 00:00:00:00 00:00:03:00"
        );
        assert_eq!(lines[4], "* FROM CLIP NAME: Opening shot");
        assert_eq!(lines[5], "* SOURCE FILE: /media/Shots/A001_C003.mov");
        assert_eq!(
            lines[6],
            "002  A001_C00 A     C        00:00:01:00 00:00:03:00 00:00:00:00 00:00:02:00"
        );
        // Title clip: AX reel, duration 25 frames, no source file comment.
        assert_eq!(
            lines[9],
            "003  AX       V     C        00:00:00:00 00:00:01:00 00:00:03:00 00:00:04:00"
        );
        // 2x clip: consumed source is 25 * 2 = 50 frames (10..60 = 00:00:00:10
        // .. 00:00:02:10).
        assert_eq!(
            lines[11],
            "004  BROLL    V     C        00:00:00:10 00:00:02:10 00:00:05:00 00:00:06:00"
        );
        assert_eq!(lines.len(), 14);
        assert!(result.edl.ends_with('\n'));
        assert_eq!(result.warnings.len(), 3, "{:?}", result.warnings);
        assert!(result.warnings[0].contains("1 transition(s)"));
        assert!(result.warnings[1].contains("1 clip(s) run at non-1x speed"));
        assert!(result.warnings[2].contains("AX reel"));
    }

    #[test]
    fn edl_audio_channels_pad_and_reject_too_many_clips() {
        let mut project = test_project();
        let audio = project.sequence.tracks[0].clone();
        let mut tracks = Vec::new();
        let mut last = audio.clone();
        last.id = "a1".into();
        tracks.push(last);
        for n in 2..=3 {
            let mut t = audio.clone();
            t.id = format!("a{n}");
            t.clips = Vec::new();
            tracks.push(t);
        }
        tracks.push(project.sequence.tracks[1].clone());
        project.sequence.tracks = tracks;
        let clip = project.sequence.tracks[3].clips[0].clone();
        project.sequence.tracks[1].clips = vec![clip];
        project.sequence.tracks[2].clips.clear();
        project.sequence.tracks[3].clips.clear();
        project.sequence.transitions.clear();
        let result = export_edl(&project, Some("  My\nTitle  ")).unwrap();
        assert_eq!(result.title, "My Title");
        assert!(result.edl.contains(" A     C"), "{}", result.edl);
        assert!(result.edl.contains(" A2    C"), "{}", result.edl);
        assert!(!result.edl.contains(" A3 "));

        // More than 999 clips is refused.
        let mut crowded = test_project();
        crowded.sequence.transitions.clear();
        let v1 = &mut crowded.sequence.tracks[1];
        let template = v1.clips[0].clone();
        v1.clips = (0..1000)
            .map(|i| {
                let mut c = template.clone();
                c.id = format!("c{i}");
                c.start = Frame(i as i64 * 100);
                c
            })
            .collect();
        crowded.sequence.tracks[0].clips.clear();
        let err = export_edl(&crowded, None).unwrap_err();
        assert!(err.contains("at most 999 events"), "{err}");
    }

    #[test]
    fn edl_handles_empty_timeline_and_fractional_rate() {
        let mut project = test_project();
        project.sequence.transitions.clear();
        project.sequence.tracks.iter_mut().for_each(|t| t.clips.clear());
        let result = export_edl(&project, None).unwrap();
        assert_eq!(result.events, 0);
        assert_eq!(result.edl, "TITLE: EDL Test: Cut & Colour\nFCM: NON-DROP FRAME\n\n");
        assert!(result.warnings.is_empty());

        // 29.97 uses a 30 fps nominal non-drop timecode.
        let mut ntsc = test_project();
        ntsc.profile.frame_rate = FrameRate::new(30000, 1001).unwrap();
        let result = export_edl(&ntsc, None).unwrap();
        assert_eq!(result.fps, 30);
        assert!(result.edl.contains(" 00:00:02:15 "), "{}", result.edl);
    }

    fn empty_project() -> Project {
        let mut project = test_project();
        project.sequence.transitions.clear();
        for track in &mut project.sequence.tracks {
            track.clips.clear();
        }
        project
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("widevideo-edl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn clip_ops(imported: &EdlImport) -> Vec<&Clip> {
        imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddClip { clip, .. } => Some(clip),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn timecode_to_frame_round_trips_and_rejects_bad_values() {
        for frame in [0i64, 1, 24, 25, 149, 1500, 89999, 90000, 123456] {
            let tc = frame_to_timecode(frame, 25).unwrap();
            assert_eq!(timecode_to_frame(&tc, 25).unwrap(), frame, "{tc}");
        }
        assert_eq!(timecode_to_frame(" 00:00:01:00 ", 30).unwrap(), 30);
        assert!(timecode_to_frame("00:00:00;00", 30)
            .unwrap_err()
            .contains("drop-frame"));
        assert!(timecode_to_frame("00:00:60:00", 25)
            .unwrap_err()
            .contains("above 59"));
        assert!(timecode_to_frame("00:00:01:25", 25)
            .unwrap_err()
            .contains("outside the nominal 25 fps"));
        assert!(timecode_to_frame("00:01", 25)
            .unwrap_err()
            .contains("HH:MM:SS:FF"));
        assert!(timecode_to_frame("aa:00:00:00", 25)
            .unwrap_err()
            .contains("HH:MM:SS:FF"));
        assert!(timecode_to_frame("00:00:00:00", 0)
            .unwrap_err()
            .contains("rate 0"));
    }

    #[test]
    fn channels_map_to_video_and_audio_track_numbers() {
        assert_eq!(parse_channel("V").unwrap(), (TrackKind::Video, 1));
        assert_eq!(parse_channel("v2").unwrap(), (TrackKind::Video, 2));
        assert_eq!(parse_channel("V1").unwrap(), (TrackKind::Video, 1));
        assert_eq!(parse_channel("A").unwrap(), (TrackKind::Audio, 1));
        assert_eq!(parse_channel("A12").unwrap(), (TrackKind::Audio, 12));
        assert!(parse_channel("X").unwrap_err().contains("unsupported channel"));
        assert!(parse_channel("V0").unwrap_err().contains("1..=99"));
        assert!(parse_channel("V100").unwrap_err().contains("1..=99"));
        assert!(parse_channel("VA").unwrap_err().contains("unsupported channel"));
    }

    #[test]
    fn parse_edl_reads_headers_comments_and_reports_simplifications() {
        let text = "\u{feff}TITLE: Parse Me\r\nFCM: NON-DROP FRAME\r\nAUD: 1\r\nVID: 1\r\n\r\n* leading comment ignored\r\n001  A001_C00 V     D    024 00:00:01:00 00:00:02:00 00:00:00:00 00:00:02:00\r\n* from clip name: Hello: World\r\n* SOURCE FILE: C:\\media\\hello.mp4\r\n\r\n002  A001_C00 A2    C        00:00:00:00 00:00:01:00 00:00:01:00 00:00:02:00\r\n";
        let parsed = parse_edl(text, 25).unwrap();
        assert_eq!(parsed.title.as_deref(), Some("Parse Me"));
        assert_eq!(parsed.fcm.as_deref(), Some("NON-DROP FRAME"));
        assert_eq!(parsed.events.len(), 2);
        let first = &parsed.events[0];
        assert_eq!(first.number, 1);
        assert_eq!(first.reel, "A001_C00");
        assert_eq!(first.channel, "V");
        assert_eq!(first.transition, "D");
        assert_eq!((first.src_in, first.src_out), (25, 50));
        assert_eq!((first.rec_in, first.rec_out), (0, 50));
        assert_eq!(first.clip_name.as_deref(), Some("Hello: World"));
        assert_eq!(first.source_file.as_deref(), Some("C:\\media\\hello.mp4"));
        let second = &parsed.events[1];
        assert_eq!(second.channel, "A2");
        assert_eq!(second.transition, "C");
        assert_eq!((second.src_in, second.src_out), (0, 25));
        assert_eq!((second.rec_in, second.rec_out), (25, 50));
        assert_eq!(second.clip_name, None);
        assert_eq!(parsed.warnings.len(), 2, "{:?}", parsed.warnings);
        assert!(parsed.warnings[0].contains("dissolve"), "{:?}", parsed.warnings);
        assert!(parsed.warnings[1].contains("using the record duration"));

        // Unrecognised FCM still parses with a warning; empty FCM is refused.
        let odd_fcm = parse_edl("FCM: SOMETHING\n", 25).unwrap();
        assert_eq!(odd_fcm.warnings.len(), 1);
        assert!(odd_fcm.warnings[0].contains("unrecognised FCM"));
        assert!(parse_edl("FCM:\n", 25).unwrap_err().contains("no value"));
        assert!(parse_edl("FCM: DROP FRAME\n", 25)
            .unwrap_err()
            .contains("drop-frame"));
        assert!(parse_edl("GARBAGE LINE\n", 25)
            .unwrap_err()
            .contains("line 1: unrecognised EDL line"));
    }

    #[test]
    fn parse_edl_refuses_malformed_events() {
        let ok = "001  A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n";
        assert_eq!(parse_edl(ok, 25).unwrap().events.len(), 1);

        let short = "001 A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00\n";
        assert!(parse_edl(short, 25)
            .unwrap_err()
            .contains("expected an EDL event"));
        let junk = "001 A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00 XX\n";
        assert!(parse_edl(junk, 25)
            .unwrap_err()
            .contains("unexpected token '00:00:00:00'"));
        let drop_tc = "001 A001_C00 V C 00:00:00;05 00:00:01:00 00:00:00:00 00:00:01:00\n";
        assert!(parse_edl(drop_tc, 25)
            .unwrap_err()
            .contains("drop-frame timecode"));
        let bad_rate = "001 A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:25\n";
        assert!(parse_edl(bad_rate, 25)
            .unwrap_err()
            .contains("outside the nominal 25 fps"));
        let zero_rec = "001 A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:00:00\n";
        assert!(parse_edl(zero_rec, 25)
            .unwrap_err()
            .contains("non-positive record range"));
        let negative_src = "001 A001_C00 V C 00:00:02:00 00:00:01:00 00:00:00:00 00:00:01:00\n";
        assert!(parse_edl(negative_src, 25)
            .unwrap_err()
            .contains("negative source range"));
        let zero_number = "000 A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n";
        assert!(parse_edl(zero_number, 25)
            .unwrap_err()
            .contains("outside 1..=999"));
        let big_number = "1000 A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n";
        assert!(parse_edl(big_number, 25)
            .unwrap_err()
            .contains("outside 1..=999"));
        let bad_channel = "001 A001_C00 X C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n";
        assert!(parse_edl(bad_channel, 25)
            .unwrap_err()
            .contains("unsupported channel 'X'"));
    }

    #[test]
    fn import_edl_matches_sources_adds_tracks_and_orders_clips() {
        let edl = "TITLE: Import Test\nFCM: NON-DROP FRAME\nAUD: 1\nVID: 1\n\n001  A001_C00 V     C        00:00:00:10 00:00:02:10 00:00:00:00 00:00:02:00\n* FROM CLIP NAME: Opening shot\n* SOURCE FILE: /media/Shots/A001_C003.mov\n002  BROLL    A     C        00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n003  TAPE9    V2    C        00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n* FROM CLIP NAME: b-roll\n004  AX       V     C        00:00:00:00 00:00:01:00 00:00:05:00 00:00:06:00\n";
        let project = empty_project();
        let imported = import_edl(&project, edl, None).unwrap();
        assert_eq!(imported.title.as_deref(), Some("Import Test"));
        assert_eq!(imported.fps, 25);
        assert_eq!(imported.events, 3);
        assert_eq!(imported.skipped, 1);
        assert_eq!(imported.sources_created, 0);
        assert_eq!(imported.tracks_created, 1);
        assert_eq!(imported.warnings.len(), 1, "{:?}", imported.warnings);
        assert!(imported.warnings[0].contains("reel AX"));

        // First operation adds the V2 track, then the clips: video channels
        // first (V1 then V2), audio after.
        assert!(matches!(&imported.operations[0], Operation::AddTrack { track } if track.id == "v2" && track.name == "V2" && track.kind == TrackKind::Video));
        let mut clips = Vec::new();
        for op in &imported.operations[1..] {
            match op {
                Operation::AddClip { track_id, clip } => clips.push((track_id.as_str(), clip.clone())),
                other => panic!("unexpected operation {other:?}"),
            }
        }
        assert_eq!(clips.len(), 3);
        assert_eq!(clips[0].0, "v1");
        assert_eq!(clips[0].1.id, "edl-001");
        assert_eq!(clips[0].1.source_id.as_deref(), Some("s-a"));
        assert_eq!(clips[0].1.start, Frame(0));
        assert_eq!(clips[0].1.duration, Frame(50));
        assert_eq!(clips[0].1.source_in, Frame(10));
        assert_eq!(clips[0].1.speed, 1.0);
        assert_eq!(clips[0].1.label.as_deref(), Some("Opening shot"));

        assert_eq!(clips[1].0, "v2");
        assert_eq!(clips[1].1.id, "edl-003");
        assert_eq!(clips[1].1.source_id.as_deref(), Some("s-b"));
        assert_eq!(clips[1].1.start, Frame(0));
        assert_eq!(clips[1].1.duration, Frame(25));
        assert_eq!(clips[1].1.source_in, Frame(0));
        assert_eq!(clips[1].1.label.as_deref(), Some("b-roll"));

        assert_eq!(clips[2].0, "a1");
        assert_eq!(clips[2].1.id, "edl-002");
        assert_eq!(clips[2].1.source_id.as_deref(), Some("s-b"));
        assert_eq!(clips[2].1.label, None);

        let mut engine = widevideo_core::Engine::new(project).unwrap();
        engine
            .apply(widevideo_core::Transaction::new(
                "import edl",
                "test",
                imported.operations.clone(),
            ))
            .unwrap();
        let project = engine.project();
        assert_eq!(project.sequence.track("v1").unwrap().clips.len(), 1);
        assert_eq!(project.sequence.track("v2").unwrap().clips.len(), 1);
        assert_eq!(project.sequence.track("a1").unwrap().clips.len(), 1);
    }

    #[test]
    fn import_edl_creates_sources_for_existing_files_and_refuses_overlaps() {
        let dir = temp_dir("files");
        let media = dir.join("shot one.mp4");
        std::fs::write(&media, b"not really a video").unwrap();
        let edl = "TITLE: Files\nFCM: NON-DROP FRAME\n\n001  TAPE1 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n* FROM CLIP NAME: Shot One\n* SOURCE FILE: shot one.mp4\n";
        let project = empty_project();
        let imported = import_edl(&project, edl, Some(&dir)).unwrap();
        assert_eq!(imported.events, 1);
        assert_eq!(imported.skipped, 0);
        assert_eq!(imported.sources_created, 1);
        assert_eq!(imported.tracks_created, 0);
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let source = match &imported.operations[0] {
            Operation::AddSource { source } => source.clone(),
            other => panic!("expected AddSource first, got {other:?}"),
        };
        assert_eq!(source.id, "edl-src-1");
        assert_eq!(source.service, "avformat-novalidate");
        assert_eq!(PathBuf::from(&source.resource), media);
        assert_eq!(source.length, Some(Frame(25)));
        assert_eq!(source.caption.as_deref(), Some("Shot One"));
        let clips = clip_ops(&imported);
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].id, "edl-001");
        assert_eq!(clips[0].source_id.as_deref(), Some("edl-src-1"));
        assert_eq!(clips[0].label.as_deref(), Some("Shot One"));

        // Applying the import lets a second EDL reuse the added source by its
        // resolved path; an overlapping event is refused.
        let mut engine = widevideo_core::Engine::new(project).unwrap();
        engine
            .apply(widevideo_core::Transaction::new(
                "import edl",
                "test",
                imported.operations.clone(),
            ))
            .unwrap();
        let project_after = engine.project().clone();
        let later = "FCM: NON-DROP FRAME\n\n001  TAPE1 V C 00:00:00:00 00:00:01:00 00:00:02:00 00:00:03:00\n* SOURCE FILE: shot one.mp4\n";
        let second = import_edl(&project_after, later, Some(&dir)).unwrap();
        assert_eq!(second.sources_created, 0);
        assert_eq!(second.events, 1);
        let clips = clip_ops(&second);
        assert_eq!(clips[0].source_id.as_deref(), Some("edl-src-1"));
        assert_eq!(clips[0].start, Frame(50));
        let overlap = import_edl(&project_after, edl, Some(&dir)).unwrap_err();
        assert!(overlap.contains("overlaps existing clip 'edl-001'"), "{overlap}");

        // A SOURCE FILE that does not exist is reported and the event skipped.
        let missing = "FCM: NON-DROP FRAME\n\n001  TAPE2 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n* SOURCE FILE: missing.mp4\n";
        let err = import_edl(&empty_project(), missing, Some(&dir)).unwrap_err();
        assert!(err.contains("no importable events"), "{err}");
        assert!(err.contains("was not found"), "{err}");
        assert!(err.contains("no bin source matches reel 'TAPE2'"), "{err}");

        // Two events overlapping on the same channel are refused.
        let clash = "FCM: NON-DROP FRAME\n\n001  A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n002  A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:10 00:00:01:10\n";
        let err = import_edl(&empty_project(), clash, None).unwrap_err();
        assert!(err.contains("EDL event 2") && err.contains("overlaps event 1"), "{err}");

        // Existing fixture clips are protected too.
        let mut busy = test_project();
        busy.sequence.transitions.clear();
        let err = import_edl(&busy, edl_ok_line(), None).unwrap_err();
        assert!(err.contains("overlaps existing clip 'v-clip'"), "{err}");

        // No events, or only skipped events, is an error.
        let err = import_edl(&empty_project(), "TITLE: Empty\nFCM: NON-DROP FRAME\n", None).unwrap_err();
        assert!(err.contains("EDL contains no events"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn edl_ok_line() -> &'static str {
        "FCM: NON-DROP FRAME\n\n001  A001_C00 V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n"
    }

    #[test]
    fn edl_export_import_round_trip_maps_tracks_and_skips_generators() {
        let source_project = test_project();
        let exported = export_edl(&source_project, None).unwrap();
        assert_eq!(exported.events, 4);
        let target = empty_project();
        let imported = import_edl(&target, &exported.edl, None).unwrap();
        assert_eq!(imported.title.as_deref(), Some("EDL Test: Cut & Colour"));
        assert_eq!(imported.fps, 25);
        assert_eq!(imported.events, 3);
        assert_eq!(imported.skipped, 1);
        assert_eq!(imported.sources_created, 0);
        assert_eq!(imported.tracks_created, 0);
        assert!(imported.warnings.iter().any(|w| w.contains("reel AX")));
        assert!(
            imported
                .warnings
                .iter()
                .any(|w| w.contains("using the record duration")),
            "{:?}",
            imported.warnings
        );

        let mut engine = widevideo_core::Engine::new(target).unwrap();
        engine
            .apply(widevideo_core::Transaction::new(
                "import edl",
                "test",
                imported.operations.clone(),
            ))
            .unwrap();
        let project = engine.project();
        let v1 = project.sequence.track("v1").unwrap();
        assert_eq!(v1.clips.len(), 2);
        assert_eq!(v1.clips[0].id, "edl-001");
        assert_eq!(v1.clips[0].source_id.as_deref(), Some("s-a"));
        assert_eq!(v1.clips[0].start, Frame(0));
        assert_eq!(v1.clips[0].duration, Frame(75));
        assert_eq!(v1.clips[0].source_in, Frame(0));
        assert_eq!(v1.clips[0].label.as_deref(), Some("Opening shot"));
        assert_eq!(v1.clips[1].id, "edl-004");
        assert_eq!(v1.clips[1].source_id.as_deref(), Some("s-b"));
        assert_eq!(v1.clips[1].start, Frame(125));
        assert_eq!(v1.clips[1].duration, Frame(25));
        assert_eq!(v1.clips[1].source_in, Frame(10));
        assert_eq!(v1.clips[1].speed, 1.0);
        let a1 = project.sequence.track("a1").unwrap();
        assert_eq!(a1.clips.len(), 1);
        assert_eq!(a1.clips[0].id, "edl-002");
        assert_eq!(a1.clips[0].source_id.as_deref(), Some("s-a"));
        assert_eq!(a1.clips[0].start, Frame(0));
        assert_eq!(a1.clips[0].duration, Frame(50));
        assert_eq!(a1.clips[0].source_in, Frame(25));
    }
}
