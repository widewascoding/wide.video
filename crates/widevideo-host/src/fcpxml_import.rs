//! FCPXML 1.10 import: read a Final Cut Pro XML library document (the shape
//! `export_fcpxml` writes, plus the common FCP/Resolve spine + connected-lane
//! layout) back into typed edit operations for a project.
//!
//! The spine maps to the first video track, positive lanes (`lane="1"`,
//! `lane="2"`, ...) to the next video tracks and negative lanes (`lane="-1"`,
//! ...) to audio tracks, mirroring `export_fcpxml`. Media is matched against
//! the project bin by file URL path or file name; a referenced file that
//! exists next to the FCPXML (or at its absolute path) is added to the bin as
//! a new source. Titles, generators, multicam/audition clips and other
//! non-media spine items are skipped with warnings, and overlapping clips are
//! refused before anything changes.

use crate::edl::{ensure_channel_track, matches_clip_name, normalise_resource};
use widevideo_core::{Clip, Frame, Operation, Project, Source, Track, TrackKind};
use roxmltree::{Document, Node, ParsingOptions};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Prefix of bin source ids created for media files referenced by an FCPXML
/// document that were not already in the bin.
pub const FCPXML_IMPORT_SOURCE_PREFIX: &str = "fcpxml-src-";
/// Prefix of clip ids created by `import_fcpxml`.
pub const FCPXML_IMPORT_CLIP_PREFIX: &str = "fcpxml-";

/// Result of importing an FCPXML document into typed edit operations: apply
/// `operations` as one transaction to place the tracks, sources and clips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FcpxmlImport {
    /// Project name from the document (`project name`), or a fallback.
    pub title: String,
    /// Nominal integer frame rate of the sequence format.
    pub fps: u32,
    /// AddTrack / AddSource / AddClip operations, tracks and sources first.
    pub operations: Vec<Operation>,
    /// Media clips turned into `AddClip` operations.
    pub clips: usize,
    /// Spine/connected items skipped (non-media items, unknown assets,
    /// missing media).
    pub skipped: usize,
    /// Bin sources added for media files found on disk.
    pub sources_created: usize,
    /// Tracks added because the project had no track for that lane.
    pub tracks_created: usize,
    /// Notes about what the importer simplified or ignored.
    pub warnings: Vec<String>,
}

/// A frame duration as `(numerator, denominator)` seconds (e.g. `1/25s` is
/// `(1, 25)`, `1001/30000s` is `(1001, 30000)`).
type FrameDuration = (i64, i64);

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Convert an FCPXML media `src` (`file:///D:/media/Shot%20One.mp4`, a UNC
/// `file://server/share/clip.mov`, or a plain path) to a filesystem path.
fn file_url_to_path(src: &str) -> Option<String> {
    let raw = src.trim();
    if raw.is_empty() {
        return None;
    }
    let Some(after) = raw.strip_prefix("file://") else {
        return Some(percent_decode(raw));
    };
    let after = after.strip_prefix("localhost").unwrap_or(after);
    let decoded = percent_decode(after);
    let bytes = decoded.as_bytes();
    // Windows drive URL: `/D:/media/...` -> `D:/media/...`.
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return Some(decoded[1..].to_string());
    }
    // UNC share: `server/share/...` -> `\\server\share\...`.
    if !decoded.starts_with('/') && decoded.contains('/') {
        return Some(format!("\\\\{}", decoded.replace('/', "\\")));
    }
    Some(decoded)
}

/// Parse an FCPXML `frameDuration` attribute (`1/25s`, `1001/30000s`, `1s`).
fn parse_frame_duration(text: &str) -> Result<FrameDuration, String> {
    let trimmed = text.trim();
    let body = trimmed
        .strip_suffix('s')
        .ok_or_else(|| format!("frameDuration '{trimmed}' must end with 's'"))?;
    let (num, den) = match body.split_once('/') {
        Some((num, den)) => (
            num.trim()
                .parse::<i64>()
                .map_err(|_| format!("invalid frameDuration '{trimmed}'"))?,
            den.trim()
                .parse::<i64>()
                .map_err(|_| format!("invalid frameDuration '{trimmed}'"))?,
        ),
        None => (
            body.trim()
                .parse::<i64>()
                .map_err(|_| format!("invalid frameDuration '{trimmed}'"))?,
            1,
        ),
    };
    if num <= 0 || den <= 0 {
        return Err(format!("frameDuration '{trimmed}' must be positive"));
    }
    Ok((num, den))
}

/// Convert an FCPXML rational-seconds time value (`0s`, `20s`, `1/25s`,
/// `100/2500s`) to whole frames at the given frame duration, rounding halves
/// up. Negative values are refused.
fn parse_time_frames(text: &str, frame_duration: FrameDuration) -> Result<i64, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("empty time value".to_string());
    }
    let body = trimmed
        .strip_suffix('s')
        .ok_or_else(|| format!("time value '{trimmed}' must end with 's'"))?;
    let (num, den) = match body.split_once('/') {
        Some((num, den)) => (
            num.trim()
                .parse::<i128>()
                .map_err(|_| format!("invalid time value '{trimmed}'"))?,
            den.trim()
                .parse::<i128>()
                .map_err(|_| format!("invalid time value '{trimmed}'"))?,
        ),
        None => (
            body.trim()
                .parse::<i128>()
                .map_err(|_| format!("invalid time value '{trimmed}'"))?,
            1,
        ),
    };
    if den <= 0 || frame_duration.0 <= 0 || frame_duration.1 <= 0 {
        return Err(format!("invalid time value '{trimmed}'"));
    }
    if num < 0 {
        return Err(format!("negative time value '{trimmed}' is not supported"));
    }
    // frames = (num / den) / (fd.0 / fd.1)
    let numerator = num * i128::from(frame_duration.1);
    let denominator = den * i128::from(frame_duration.0);
    let frames = (numerator * 2 + denominator) / (denominator * 2);
    i64::try_from(frames).map_err(|_| format!("time value '{trimmed}' is too large"))
}

/// Nominal integer frame rate for a frame duration (25 for `1/25s`, 30 for
/// `1001/30000s`).
fn nominal_fps(frame_duration: FrameDuration) -> u32 {
    let fps = (frame_duration.1 as f64 / frame_duration.0 as f64).round();
    fps.clamp(1.0, 240.0) as u32
}

#[derive(Debug, Clone, Default)]
struct AssetDef {
    name: Option<String>,
    src: Option<String>,
    duration: Option<String>,
}

#[derive(Debug, Clone)]
struct RawClip {
    label: Option<String>,
    asset_ref: String,
    lane: i32,
    start: i64,
    duration: i64,
    source_in: i64,
    order: usize,
}

impl RawClip {
    fn display(&self) -> String {
        self.label.clone().unwrap_or_else(|| self.asset_ref.clone())
    }
}

fn parse_clip_node(
    node: &Node,
    parent_start: i64,
    frame_duration: FrameDuration,
    order: &mut usize,
    forced_lane: Option<i32>,
) -> Result<RawClip, String> {
    let asset_ref = node
        .attribute("ref")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "clip has no 'ref' asset".to_string())?
        .to_string();
    let lane = match forced_lane {
        Some(lane) => lane,
        None => match node.attribute("lane") {
            Some(raw) => raw
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("clip has an invalid lane '{raw}'"))?,
            None => 0,
        },
    };
    let offset = match node.attribute("offset") {
        Some(raw) => parse_time_frames(raw, frame_duration)?,
        None => 0,
    };
    let start = parent_start
        .checked_add(offset)
        .filter(|start| *start >= 0)
        .ok_or_else(|| "clip offset is out of range".to_string())?;
    let duration_raw = node
        .attribute("duration")
        .ok_or_else(|| "clip is missing its 'duration' attribute".to_string())?;
    let duration = parse_time_frames(duration_raw, frame_duration)?;
    if duration <= 0 {
        return Err("clip has zero duration".to_string());
    }
    let source_in = match node.attribute("start") {
        Some(raw) => parse_time_frames(raw, frame_duration)?,
        None => 0,
    };
    let label = node
        .attribute("name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let entry = RawClip {
        label,
        asset_ref,
        lane,
        start,
        duration,
        source_in,
        order: *order,
    };
    *order += 1;
    Ok(entry)
}

fn source_basename_lower(resource: &str) -> String {
    resource
        .trim()
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

/// Find the bin source for an FCPXML asset: match the file URL path or file
/// name against existing (and newly added) bin sources, add a new source when
/// the referenced file exists on disk (relative paths resolve against the
/// FCPXML's directory), or fall back to the asset name. `None` means no media
/// was found and the clip should be skipped.
#[allow(clippy::too_many_arguments)]
fn resolve_asset_source(
    project: &Project,
    new_sources: &mut Vec<Source>,
    next_source: &mut usize,
    asset: &AssetDef,
    needed_frames: i64,
    asset_frames: Option<i64>,
    base_dir: Option<&Path>,
    warnings: &mut Vec<String>,
    display: &str,
) -> Option<String> {
    let src = asset
        .src
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut searched: Option<String> = None;
    if let Some(src) = src {
        let Some(path) = file_url_to_path(src) else {
            return None;
        };
        let candidate_paths: Vec<String> = vec![
            normalise_resource(src).to_lowercase(),
            normalise_resource(&path).to_lowercase(),
        ];
        let basenames: Vec<String> = {
            let mut names = vec![source_basename_lower(&path)];
            if !src.starts_with("file:") {
                names.push(source_basename_lower(src));
            }
            names.retain(|name| !name.is_empty());
            names
        };
        if let Some(source) = project.bin.iter().chain(new_sources.iter()).find(|source| {
            let resource = source.resource.trim();
            if resource.is_empty() {
                return false;
            }
            let resource_lower = normalise_resource(resource).to_lowercase();
            candidate_paths.iter().any(|wanted| *wanted == resource_lower)
                || basenames.iter().any(|name| *name == source_basename_lower(resource))
        }) {
            return Some(source.id.clone());
        }
        // An existing file on disk (absolute, or relative to the FCPXML's
        // directory) is added to the bin as a new media source.
        let raw = PathBuf::from(&path);
        let candidate = if raw.is_absolute() {
            raw.clone()
        } else if let Some(dir) = base_dir {
            dir.join(&raw)
        } else {
            raw.clone()
        };
        searched = Some(candidate.display().to_string());
        let existing = if raw.is_file() {
            Some((raw.clone(), raw.display().to_string()))
        } else if candidate.is_file() {
            Some((candidate.clone(), candidate.display().to_string()))
        } else {
            None
        };
        if let Some((found_path, stored)) = existing {
            let mut id = format!("{FCPXML_IMPORT_SOURCE_PREFIX}{next_source}");
            while project
                .bin
                .iter()
                .chain(new_sources.iter())
                .any(|source| source.id == id)
            {
                *next_source += 1;
                id = format!("{FCPXML_IMPORT_SOURCE_PREFIX}{next_source}");
            }
            *next_source += 1;
            let caption = asset
                .name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    found_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                });
            let length = needed_frames
                .max(asset_frames.unwrap_or(0))
                .max(1);
            new_sources.push(Source {
                id: id.clone(),
                service: "avformat-novalidate".into(),
                resource: stored,
                length: Some(Frame(length)),
                caption,
                hash: None,
                extra: Default::default(),
                title: None,
            });
            return Some(id);
        }
    }
    // Fall back to the asset / clip name against captions, ids and file names.
    if let Some(name) = asset.name.as_deref().filter(|n| !n.trim().is_empty()) {
        let source = project
            .bin
            .iter()
            .chain(new_sources.iter())
            .find(|source| matches_clip_name(source, name));
        if let Some(source) = source {
        return Some(source.id.clone());
        }
    }
    let where_ = searched
        .map(|path| format!("media file '{path}'"))
        .unwrap_or_else(|| "the asset media".to_string());
    warnings.push(format!(
        "clip '{display}': {where_} was not found and no bin source matches; skipped"
    ));
    None
}

/// Import an FCPXML library document as typed operations for `project`.
///
/// The first project/sequence in the document is read. Spine `asset-clip`s
/// land on the first video track, spine `gap`s leave room, connected
/// `asset-clip`s with `lane="N"` (N > 0) land on video channel N+1 and
/// `lane="-N"` on audio channel N; missing tracks are created in order up to
/// the highest channel used (`AddTrack`). Clip `offset`s on the spine are
/// absolute sequence frames and offsets on connected clips are relative to
/// their parent spine item, as FCPXML defines. Each asset is matched to the
/// bin by its `file://` URL path or file name, or added as a new source when
/// the file exists (relative paths resolve against `base_dir`). Non-media
/// spine items (`title`, `clip`, `mc-clip`, ...), clips whose asset is unknown
/// or whose media cannot be found are skipped and counted in `skipped`.
/// Overlaps with existing clips or between imported clips, malformed XML,
/// malformed time values and documents without importable clips are refused
/// before anything is changed.
pub fn import_fcpxml(
    project: &Project,
    text: &str,
    base_dir: Option<&Path>,
) -> Result<FcpxmlImport, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let document = Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: true,
            ..ParsingOptions::default()
        },
    )
    .map_err(|err| format!("not a valid FCPXML document: {err}"))?;
    let root = document.root_element();
    if root.tag_name().name() != "fcpxml" {
        return Err(format!(
            "not an FCPXML document: root element is <{}>",
            root.tag_name().name()
        ));
    }

    // Resources: formats (frame durations) and assets (media file URLs).
    let mut formats: HashMap<String, FrameDuration> = HashMap::new();
    let mut assets: HashMap<String, AssetDef> = HashMap::new();
    let mut format_warnings: Vec<String> = Vec::new();
    if let Some(resources) = root
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == "resources")
    {
        for node in resources.children().filter(Node::is_element) {
            let Some(id) = node.attribute("id").map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            match node.tag_name().name() {
                "format" => {
                    if let Some(raw) = node.attribute("frameDuration") {
                        match parse_frame_duration(raw) {
                            Ok(duration) => {
                                formats.insert(id.to_string(), duration);
                            }
                            Err(err) => format_warnings.push(format!("format '{id}': {err}")),
                        }
                    }
                }
                "asset" => {
                    let mut src = node
                        .attribute("src")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    if src.is_none() {
                        let media_reps: Vec<Node> = node
                            .children()
                            .filter(|child| child.is_element() && child.tag_name().name() == "media-rep")
                            .collect();
                        let preferred = media_reps
                            .iter()
                            .find(|rep| rep.attribute("kind") == Some("original-media"))
                            .or_else(|| media_reps.first());
                        src = preferred
                            .and_then(|rep| rep.attribute("src"))
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    assets.insert(
                        id.to_string(),
                        AssetDef {
                            name: node
                                .attribute("name")
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                            src,
                            duration: node
                                .attribute("duration")
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                        },
                    );
                }
                _ => {}
            }
        }
    }

    // The first project with a sequence and spine.
    let mut projects: Vec<Node> = Vec::new();
    fn collect_projects<'a, 'input>(node: Node<'a, 'input>, out: &mut Vec<Node<'a, 'input>>) {
        for child in node.children().filter(Node::is_element) {
            if child.tag_name().name() == "project" {
                out.push(child);
            } else if child.tag_name().name() == "library" || child.tag_name().name() == "event" {
                collect_projects(child, out);
            }
        }
    }
    collect_projects(root, &mut projects);
    let project_node = projects.first().copied().ok_or_else(|| {
        "FCPXML contains no project to import (only library/event/project resources are read)".to_string()
    })?;
    let mut warnings: Vec<String> = format_warnings;
    if projects.len() > 1 {
        warnings.push(format!(
            "FCPXML contains {} projects; only the first one was imported",
            projects.len()
        ));
    }
    let title = project_node
        .attribute("name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "Imported FCPXML".to_string());
    let sequence = project_node
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == "sequence")
        .ok_or_else(|| format!("FCPXML project '{title}' has no sequence"))?;
    let spine = sequence
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == "spine")
        .ok_or_else(|| format!("FCPXML project '{title}' has no spine"))?;

    let project_fps = crate::edl::nominal_frame_rate(project.profile.frame_rate);
    let sequence_format = sequence
        .attribute("format")
        .map(str::trim)
        .and_then(|id| formats.get(id).copied());
    let frame_duration = match sequence_format {
        Some(duration) => duration,
        None => {
            warnings.push(format!(
                "sequence format has no frameDuration; times were read at the project rate ({project_fps} fps)"
            ));
            (1, i64::from(project_fps))
        }
    };
    let fps = nominal_fps(frame_duration);
    if fps != project_fps {
        warnings.push(format!(
            "FCPXML sequence format is {fps} fps but the project is {project_fps} fps; clip frames were kept as written"
        ));
    }

    // Walk the spine: its own clips/gaps and the connected clips attached to
    // each item.
    let mut raw: Vec<RawClip> = Vec::new();
    let mut skipped = 0usize;
    let mut order = 0usize;
    let mut cursor = 0i64;
    for item in spine.children().filter(Node::is_element) {
        let tag = item.tag_name().name();
        match tag {
            "asset-clip" => {
                let parsed = parse_clip_node(&item, 0, frame_duration, &mut order, Some(0));
                let spine_clip = match parsed {
                    Ok(clip) => clip,
                    Err(err) => {
                        skipped += 1;
                        let name = item
                            .attribute("name")
                            .map(|name| format!(" '{name}'"))
                            .unwrap_or_default();
                        warnings.push(format!("spine clip{name} was skipped: {err}"));
                        continue;
                    }
                };
                let parent_start = spine_clip.start;
                cursor = parent_start + spine_clip.duration;
                raw.push(spine_clip);
                for child in item.children().filter(Node::is_element) {
                    if child.tag_name().name() != "asset-clip" {
                        continue;
                    }
                    if child.attribute("lane").is_none() {
                        skipped += 1;
                        warnings.push(
                            "a connected clip without a lane attribute was skipped".to_string(),
                        );
                        continue;
                    }
                    match parse_clip_node(&child, parent_start, frame_duration, &mut order, None) {
                        Ok(clip) if clip.lane != 0 => raw.push(clip),
                        Ok(_) => {
                            skipped += 1;
                            warnings.push(
                                "a connected clip with lane 0 was skipped".to_string(),
                            );
                        }
                        Err(err) => {
                            skipped += 1;
                            warnings.push(format!("a connected clip was skipped: {err}"));
                        }
                    }
                }
            }
            "gap" => {
                let gap_start = match item.attribute("offset") {
                    Some(raw) => match parse_time_frames(raw, frame_duration) {
                        Ok(value) => value,
                        Err(err) => {
                            warnings.push(format!("gap item was ignored: {err}"));
                            cursor
                        }
                    },
                    None => cursor,
                };
                let gap_duration = item
                    .attribute("duration")
                    .and_then(|raw| parse_time_frames(raw, frame_duration).ok())
                    .unwrap_or(0);
                if gap_duration > 0 {
                    cursor = gap_start + gap_duration;
                }
                for child in item.children().filter(Node::is_element) {
                    if child.tag_name().name() != "asset-clip" {
                        continue;
                    }
                    if child.attribute("lane").is_none() {
                        skipped += 1;
                        warnings.push(
                            "a connected clip without a lane attribute was skipped".to_string(),
                        );
                        continue;
                    }
                    match parse_clip_node(&child, gap_start, frame_duration, &mut order, None) {
                        Ok(clip) if clip.lane != 0 => raw.push(clip),
                        Ok(_) => {
                            skipped += 1;
                            warnings.push(
                                "a connected clip with lane 0 was skipped".to_string(),
                            );
                        }
                        Err(err) => {
                            skipped += 1;
                            warnings.push(format!("a connected clip was skipped: {err}"));
                        }
                    }
                }
            }
            other => {
                skipped += 1;
                let name = item
                    .attribute("name")
                    .map(|name| format!(" '{name}'"))
                    .unwrap_or_default();
                warnings.push(format!(
                    "spine item <{other}>{name} is not a media clip and was skipped"
                ));
            }
        }
    }
    let _ = cursor;
    if raw.is_empty() {
        return Err(if warnings.is_empty() {
            "FCPXML sequence has no media clips".to_string()
        } else {
            format!("FCPXML has no importable clips: {}", warnings.join("; "))
        });
    }

    // Resolve every clip to a target channel and a bin source.
    struct Ready {
        raw: RawClip,
        kind: TrackKind,
        channel_index: usize,
        source_id: String,
        track_id: String,
    }
    let mut new_sources: Vec<Source> = Vec::new();
    let mut next_source = 1usize;
    let mut ready: Vec<Ready> = Vec::new();
    for clip in raw {
        let Some(asset) = assets.get(&clip.asset_ref) else {
            skipped += 1;
            warnings.push(format!(
                "clip '{}' references unknown asset '{}' and was skipped",
                clip.display(),
                clip.asset_ref
            ));
            continue;
        };
        let (kind, channel_index) = if clip.lane == 0 {
            (TrackKind::Video, 1usize)
        } else if clip.lane > 0 {
            if clip.lane > 98 {
                skipped += 1;
                warnings.push(format!(
                    "clip '{}' uses lane {} which is outside 1..=98 and was skipped",
                    clip.display(),
                    clip.lane
                ));
                continue;
            }
            (TrackKind::Video, clip.lane as usize + 1)
        } else {
            let channel = clip.lane.unsigned_abs() as usize;
            if channel > 99 {
                skipped += 1;
                warnings.push(format!(
                    "clip '{}' uses lane {} which is outside -99..=-1 and was skipped",
                    clip.display(),
                    clip.lane
                ));
                continue;
            }
            (TrackKind::Audio, channel)
        };
        let asset_frames = asset
            .duration
            .as_deref()
            .and_then(|raw| parse_time_frames(raw, frame_duration).ok());
        let needed_frames = clip.source_in.saturating_add(clip.duration);
        let display = clip.display();
        match resolve_asset_source(
            project,
            &mut new_sources,
            &mut next_source,
            asset,
            needed_frames,
            asset_frames,
            base_dir,
            &mut warnings,
            &display,
        ) {
            Some(source_id) => ready.push(Ready {
                raw: clip,
                kind,
                channel_index,
                source_id,
                track_id: String::new(),
            }),
            None => skipped += 1,
        }
    }
    if ready.is_empty() {
        return Err(format!(
            "FCPXML has no importable clips: {}",
            warnings.join("; ")
        ));
    }

    // Allocate target tracks for the channels the importable clips use.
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
    // the target track, and between imported clips.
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
    let mut placed: Vec<(String, i64, i64, String)> = Vec::new();
    for entry in &ready {
        let (start, end) = (entry.raw.start, entry.raw.start + entry.raw.duration);
        let display = entry.raw.display();
        for (track_id, clip_start, clip_end, clip_id) in &existing {
            if *track_id == entry.track_id && start < *clip_end && *clip_start < end {
                return Err(format!(
                    "FCPXML clip '{display}' [{start} , {end}) overlaps existing clip '{clip_id}' [{clip_start} , {clip_end}) on track '{}'",
                    entry.track_id
                ));
            }
        }
        for (track_id, other_start, other_end, other_name) in &placed {
            if *track_id == entry.track_id && start < *other_end && *other_start < end {
                return Err(format!(
                    "FCPXML clip '{display}' [{start} , {end}) overlaps clip '{other_name}' [{other_start} , {other_end}) on track '{}'",
                    entry.track_id
                ));
            }
        }
        placed.push((entry.track_id.clone(), start, end, display));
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
    // Clips in channel order (video channels first), then by start frame.
    ready.sort_by_key(|entry| {
        (
            entry.kind == TrackKind::Audio,
            entry.channel_index,
            entry.raw.start,
            entry.raw.order,
        )
    });
    let mut clip_ids: HashSet<String> = project
        .sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter().map(|clip| clip.id.clone()))
        .collect();
    for (index, entry) in ready.iter().enumerate() {
        let number = index + 1;
        let mut id = format!("{FCPXML_IMPORT_CLIP_PREFIX}{number:03}");
        let mut suffix = 2usize;
        while !clip_ids.insert(id.clone()) {
            id = format!("{FCPXML_IMPORT_CLIP_PREFIX}{number:03}-{suffix}");
            suffix += 1;
        }
        let clip = Clip {
            id,
            source_id: Some(entry.source_id.clone()),
            resource: None,
            start: Frame(entry.raw.start),
            duration: Frame(entry.raw.duration),
            source_in: Frame(entry.raw.source_in),
            speed: 1.0,
            effects: Vec::new(),
            label: entry.raw.label.clone(),
            color: None,
        };
        operations.push(Operation::AddClip {
            track_id: entry.track_id.clone(),
            clip,
        });
    }

    Ok(FcpxmlImport {
        title,
        fps,
        operations,
        clips: ready.len(),
        skipped,
        sources_created: new_sources.len(),
        tracks_created: new_tracks.len(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fcpxml::export_fcpxml;
    use widevideo_core::{Engine, Transaction};
    use serde_json::json;

    fn test_project() -> Project {
        serde_json::from_value(json!({
            "id": "p-fcpxml",
            "name": "FCPXML Test",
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
                    "resource": "C:\\media\\A001_C003.mov",
                    "length": 500
                },
                {
                    "id": "s-b", "service": "avformat-novalidate",
                    "resource": "/media/b-roll.mp4",
                    "length": 500
                }
            ],
            "sequence": {
                "id": "seq",
                "tracks": [
                    { "id": "v1", "kind": "video", "name": "V1", "clips": [] },
                    { "id": "a1", "kind": "audio", "name": "A1", "clips": [] }
                ]
            }
        }))
        .expect("valid test project")
    }

    const RESOURCES: &str = r#"<resources>
        <format id="r1" name="FFVideoFormat1080p25" frameDuration="1/25s" width="1920" height="1080"/>
        <asset id="r2" name="A001_C003" start="0s" duration="20s">
            <media-rep kind="original-media" src="file:///C:/media/A001_C003.mov"/>
        </asset>
        <asset id="r3" name="b-roll" start="0s" duration="1/5s" hasVideo="1">
            <media-rep kind="original-media" src="file:///media/b-roll.mp4"/>
        </asset>
    </resources>"#;

    fn doc_with_spine(spine: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.10">
{RESOURCES}
    <library>
        <event name="Event One">
            <project name="Round Trip">
                <sequence format="r1" duration="2s" tcStart="0s" tcFormat="NDF">
                    <spine>
{spine}
                    </spine>
                </sequence>
            </project>
        </event>
    </library>
</fcpxml>
"#
        )
    }

    #[test]
    fn frame_durations_and_time_values_convert_to_frames() {
        assert_eq!(parse_frame_duration("1/25s").unwrap(), (1, 25));
        assert_eq!(parse_frame_duration("1001/30000s").unwrap(), (1001, 30000));
        assert_eq!(parse_frame_duration("1s").unwrap(), (1, 1));
        assert!(parse_frame_duration("1/25").unwrap_err().contains("must end with 's'"));
        assert!(parse_frame_duration("0s").unwrap_err().contains("positive"));
        assert!(parse_frame_duration("1/0s").unwrap_err().contains("positive"));
        assert!(parse_frame_duration("x/25s").unwrap_err().contains("invalid"));

        let fd = (1, 25);
        assert_eq!(parse_time_frames("0s", fd).unwrap(), 0);
        assert_eq!(parse_time_frames("1/25s", fd).unwrap(), 1);
        assert_eq!(parse_time_frames("20s", fd).unwrap(), 500);
        assert_eq!(parse_time_frames("6/25s", fd).unwrap(), 6);
        assert_eq!(parse_time_frames("100/2500s", fd).unwrap(), 1);
        assert!(parse_time_frames("1/2 5s", fd).unwrap_err().contains("invalid"));
        assert_eq!(parse_time_frames("1/100s", fd).unwrap(), 0);
        assert_eq!(parse_time_frames("3/200s", fd).unwrap(), 0);
        assert_eq!(parse_time_frames("5/200s", fd).unwrap(), 1);
        // NTSC: 1001/30000s is one frame; one second is 29.97 frames -> 30.
        let ntsc = (1001, 30000);
        assert_eq!(parse_time_frames("1001/30000s", ntsc).unwrap(), 1);
        assert_eq!(parse_time_frames("1s", ntsc).unwrap(), 30);
        assert!(parse_time_frames("1/25", fd).unwrap_err().contains("must end with 's'"));
        assert!(parse_time_frames("-1/25s", fd).unwrap_err().contains("negative"));
        assert!(parse_time_frames("1/0s", fd).unwrap_err().contains("invalid"));
        assert!(parse_time_frames("", fd).unwrap_err().contains("empty"));
        assert_eq!(nominal_fps((1, 25)), 25);
        assert_eq!(nominal_fps((1001, 30000)), 30);
        assert_eq!(nominal_fps((1, 24)), 24);
    }

    #[test]
    fn file_urls_decode_percent_escapes_drive_paths_and_shares() {
        assert_eq!(
            file_url_to_path("file:///D:/media/Shot%20One.mp4").unwrap(),
            "D:/media/Shot One.mp4"
        );
        assert_eq!(
            file_url_to_path("file:///C:/a%25b%23c%3Fd.mp4").unwrap(),
            "C:/a%b#c?d.mp4"
        );
        assert_eq!(
            file_url_to_path("file://localhost/E:/clips/clip.mov").unwrap(),
            "E:/clips/clip.mov"
        );
        assert_eq!(
            file_url_to_path("file://server/share/clip.mov").unwrap(),
            "\\\\server\\share\\clip.mov"
        );
        assert_eq!(file_url_to_path("clips/plain.mp4").unwrap(), "clips/plain.mp4");
        assert!(file_url_to_path("  ").is_none());
    }

    #[test]
    fn import_maps_spine_lanes_gaps_and_source_ranges() {
        let project = test_project();
        let text = doc_with_spine(
            r#"                        <gap offset="0s" duration="1/5s"/>
                        <asset-clip ref="r2" offset="1/5s" name="Opening shot" start="1/25s" duration="1s" format="r1">
                            <asset-clip ref="r3" lane="1" offset="0s" name="Overlay" start="0s" duration="1/25s" format="r1"/>
                            <asset-clip ref="r2" lane="-1" offset="1/5s" name="Dialogue" start="2/25s" duration="1s" audioRole="dialogue"/>
                        </asset-clip>
                        <asset-clip ref="r3" offset="6/5s" name="Tail" start="1/25s" duration="2/5s" format="r1"/>"#,
        );
        let imported = import_fcpxml(&project, &text, None).unwrap();
        assert_eq!(imported.title, "Round Trip");
        assert_eq!(imported.fps, 25);
        assert_eq!(imported.clips, 4);
        assert_eq!(imported.skipped, 0);
        assert_eq!(imported.sources_created, 0);
        assert_eq!(imported.tracks_created, 1, "v2 is created");
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);

        // AddTrack v2, then four AddClips: v1 (spine), v2 (lane 1), a1
        // (lane -1), v1 (tail).
        let tracks: Vec<&Track> = imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddTrack { track } => Some(track),
                _ => None,
            })
            .collect();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "v2");
        assert_eq!(tracks[0].kind, TrackKind::Video);
        assert_eq!(tracks[0].name, "V2");

        let clips: Vec<(String, &Clip)> = imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddClip { track_id, clip } => Some((track_id.clone(), clip)),
                _ => None,
            })
            .collect();
        let summary: Vec<(String, String, String, Option<String>, i64, i64, i64)> = clips
            .iter()
            .map(|(track, clip)| {
                (
                    clip.id.clone(),
                    track.clone(),
                    clip.source_id.clone().unwrap_or_default(),
                    clip.label.clone(),
                    clip.start.0,
                    clip.duration.0,
                    clip.source_in.0,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                // Spine clip after the 5-frame gap, source_in 1, 25 frames.
                ("fcpxml-001".into(), "v1".into(), "s-a".into(), Some("Opening shot".into()), 5, 25, 1),
                // Tail spine clip: offset 30, source_in 1, 10 frames.
                ("fcpxml-002".into(), "v1".into(), "s-b".into(), Some("Tail".into()), 30, 10, 1),
                // Lane 1 connected clip: offset 0 relative to parent start 5.
                ("fcpxml-003".into(), "v2".into(), "s-b".into(), Some("Overlay".into()), 5, 1, 0),
                // Lane -1: audio channel 1, parent start 5 + offset 5.
                ("fcpxml-004".into(), "a1".into(), "s-a".into(), Some("Dialogue".into()), 10, 25, 2),
            ]
        );

        // The operations apply cleanly in one transaction.
        let mut engine = Engine::new(project).unwrap();
        let applied = engine
            .apply(Transaction::new("import fcpxml", "human", imported.operations))
            .unwrap();
        let model = engine.project();
        let v2 = model.sequence.tracks.iter().find(|t| t.id == "v2").unwrap();
        assert_eq!(v2.clips.len(), 1);
        assert_eq!(v2.clips[0].start.0, 5);
        let a1 = model.sequence.tracks.iter().find(|t| t.id == "a1").unwrap();
        assert_eq!(a1.clips.len(), 1);
        assert_eq!(a1.clips[0].label.as_deref(), Some("Dialogue"));
        let _ = applied;
    }

    #[test]
    fn import_creates_sources_for_files_skips_unsupported_and_refuses_overlaps() {
        let project = test_project();
        let dir = std::env::temp_dir().join(format!("widevideo-fcpxml-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("new shot.mp4"), b"bytes").unwrap();

        let text = doc_with_spine(
            r#"                        <title ref="r9" offset="0s" name="Lower third" duration="1s"/>
                        <asset-clip ref="r4" offset="0s" name="Fresh Shot" start="0s" duration="3/5s" format="r1"/>
                        <asset-clip ref="r5" offset="3/5s" name="Missing Shot" start="0s" duration="3/5s" format="r1"/>
                        <asset-clip ref="r6" offset="2s" name="Unknown Asset" start="0s" duration="3/5s" format="r1">
                            <asset-clip ref="r7" lane="1" offset="0s" name="Unknown Overlay" start="0s" duration="3/5s"/>
                        </asset-clip>"#,
        )
        .replace(
            RESOURCES,
            r#"<resources>
        <format id="r1" name="FFVideoFormat1080p25" frameDuration="1/25s" width="1920" height="1080"/>
        <asset id="r4" name="Fresh Shot" start="0s" duration="4/5s" hasVideo="1">
            <media-rep kind="original-media" src="new%20shot.mp4"/>
        </asset>
        <asset id="r5" name="Missing Shot" start="0s" duration="4/5s" hasVideo="1">
            <media-rep kind="original-media" src="file:///Z:/nowhere/missing%20shot.mp4"/>
        </asset>
    </resources>"#,
        );
        let imported = import_fcpxml(&project, &text, Some(&dir)).unwrap();
        assert_eq!(imported.clips, 1);
        // title, Missing Shot, Unknown Asset (with its unknown connected overlay).
        assert_eq!(imported.skipped, 4, "{:?}", imported.warnings);
        assert_eq!(imported.sources_created, 1);
        assert_eq!(imported.tracks_created, 0);
        let warnings = imported.warnings.join("\n");
        assert!(warnings.contains("<title> 'Lower third' is not a media clip"), "{warnings}");
        assert!(warnings.contains("media file 'Z:/nowhere/missing shot.mp4' was not found"), "{warnings}");
        assert!(warnings.contains("unknown asset 'r6'"), "{warnings}");
        assert!(warnings.contains("unknown asset 'r7'"), "{warnings}");

        let source = imported
            .operations
            .iter()
            .find_map(|op| match op {
                Operation::AddSource { source } => Some(source),
                _ => None,
            })
            .expect("added source");
        assert_eq!(source.id, "fcpxml-src-1");
        assert_eq!(source.service, "avformat-novalidate");
        assert_eq!(source.caption.as_deref(), Some("Fresh Shot"));
        assert_eq!(source.length, Some(Frame(20)), "asset duration wins over 15 used frames");
        assert_eq!(PathBuf::from(&source.resource), dir.join("new shot.mp4"));

        let clip = imported
            .operations
            .iter()
            .find_map(|op| match op {
                Operation::AddClip { clip, .. } => Some(clip.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(clip.id, "fcpxml-001");
        assert_eq!(clip.source_id.as_deref(), Some("fcpxml-src-1"));
        assert_eq!(clip.label.as_deref(), Some("Fresh Shot"));
        assert_eq!((clip.start.0, clip.duration.0), (0, 15));

        // Overlap with an existing clip is refused.
        let mut occupied = test_project();
        let mut existing = clip.clone();
        existing.id = "existing".into();
        existing.start = Frame(10);
        occupied.sequence.tracks[0].clips.push(existing);
        let err = import_fcpxml(&occupied, &text, Some(&dir)).unwrap_err();
        assert!(
            err.contains("overlaps existing clip 'existing' [10 , 25) on track 'v1'"),
            "{err}"
        );

        // Overlap between two imported spine clips is refused.
        let overlapping = doc_with_spine(
            r#"                        <asset-clip ref="r2" offset="0s" name="First" start="0s" duration="1s"/>
                        <asset-clip ref="r3" offset="3/5s" name="Second" start="0s" duration="1/5s"/>"#,
        );
        let err = import_fcpxml(&project, &overlapping, None).unwrap_err();
        assert!(
            err.contains("FCPXML clip 'Second' [15 , 20) overlaps clip 'First' [0 , 25) on track 'v1'"),
            "{err}"
        );

        // Malformed XML, wrong root, no project and an empty spine are refused.
        assert!(import_fcpxml(&project, "<not-xml", None).unwrap_err().contains("not a valid FCPXML"));
        assert!(import_fcpxml(&project, "<kdenlive/>", None).unwrap_err().contains("not an FCPXML document"));
        assert!(import_fcpxml(&project, "<fcpxml version=\"1.10\"><resources/></fcpxml>", None)
            .unwrap_err()
            .contains("no project"));
        let empty = doc_with_spine("                        <gap offset=\"0s\" duration=\"1s\"/>");
        assert!(import_fcpxml(&project, &empty, None)
            .unwrap_err()
            .contains("has no media clips"));
        let only_titles = doc_with_spine(
            "                        <title ref=\"r9\" offset=\"0s\" name=\"T\" duration=\"1s\"/>",
        );
        let err = import_fcpxml(&project, &only_titles, None).unwrap_err();
        assert!(err.contains("no importable clips") && err.contains("<title> 'T'"), "{err}");

        // Malformed time values on a spine clip skip that clip with a warning.
        let bad_time = doc_with_spine(
            r#"                        <asset-clip ref="r2" offset="nope" name="Bad" start="0s" duration="1s"/>
                        <asset-clip ref="r2" offset="1s" name="Good" start="0s" duration="1s"/>"#,
        );
        let imported = import_fcpxml(&project, &bad_time, None).unwrap();
        assert_eq!(imported.clips, 1);
        assert_eq!(imported.skipped, 1);
        assert!(imported.warnings[0].contains("spine clip 'Bad' was skipped"), "{:?}", imported.warnings);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exported_fcpxml_round_trips_through_import() {
        let source: Project = serde_json::from_value(json!({
            "id": "p-rt",
            "name": "Studio Cut",
            "profile": {
                "width": 1920, "height": 1080,
                "frame_rate": { "num": 25, "den": 1 },
                "progressive": true,
                "sample_aspect_num": 1, "sample_aspect_den": 1,
                "display_aspect_num": 16, "display_aspect_den": 9,
                "colorspace": 709
            },
            "bin": [
                { "id": "s-a", "service": "avformat-novalidate", "resource": "C:\\media\\A001_C003.mov", "length": 500 },
                { "id": "s-b", "service": "avformat-novalidate", "resource": "C:\\media\\b-roll.mp4", "length": 500 }
            ],
            "sequence": {
                "id": "seq",
                "tracks": [
                    {
                        "id": "v1", "kind": "video", "name": "V1",
                        "clips": [
                            { "id": "v-one", "source_id": "s-a", "label": "Opening shot", "start": 0, "duration": 15, "source_in": 0 },
                            { "id": "v-two", "source_id": "s-b", "start": 15, "duration": 25, "source_in": 7 }
                        ]
                    },
                    {
                        "id": "v2", "kind": "video", "name": "V2",
                        "clips": [
                            { "id": "overlay", "source_id": "s-b", "label": "Overlay", "start": 10, "duration": 5, "source_in": 2 }
                        ]
                    },
                    {
                        "id": "a1", "kind": "audio", "name": "A1",
                        "clips": [
                            { "id": "a-clip", "source_id": "s-a", "start": 0, "duration": 20, "source_in": 5 }
                        ]
                    }
                ]
            }
        }))
        .expect("valid source project");
        let exported = export_fcpxml(&source, Some("Studio Cut")).unwrap();
        assert_eq!(exported.clips, 4, "{exported:?}");

        // Import into the same track/bin layout (empty timeline).
        let mut target = source.clone();
        for track in &mut target.sequence.tracks {
            track.clips.clear();
        }
        let imported = import_fcpxml(&target, &exported.fcpxml, None).unwrap();
        assert_eq!(imported.title, "Studio Cut");
        assert_eq!(imported.fps, 25);
        assert_eq!(imported.clips, 4, "{:?}", imported.warnings);
        assert_eq!(imported.skipped, 0, "{:?}", imported.warnings);
        assert_eq!(imported.sources_created, 0);
        assert_eq!(imported.tracks_created, 0);
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);

        let mut engine = Engine::new(target).unwrap();
        engine
            .apply(Transaction::new("import fcpxml", "human", imported.operations))
            .unwrap();
        let after = engine.project();
        // Placement, source ranges and sources survive the round trip. Clips
        // without a label pick up the exported clip name as their label.
        let summary = |project: &Project| -> Vec<(String, i64, i64, i64, Option<String>)> {
            let mut out = Vec::new();
            for track in &project.sequence.tracks {
                for clip in &track.clips {
                    out.push((
                        track.id.clone(),
                        clip.start.0,
                        clip.duration.0,
                        clip.source_in.0,
                        clip.source_id.clone(),
                    ));
                }
            }
            out.sort();
            out
        };
        assert_eq!(summary(after), summary(&source));
        let mut labels: Vec<(String, i64, String)> = after
            .sequence
            .tracks
            .iter()
            .flat_map(|track| {
                track.clips.iter().map(|clip| {
                    (
                        track.id.clone(),
                        clip.start.0,
                        clip.label.clone().unwrap_or_default(),
                    )
                })
            })
            .collect();
        labels.sort();
        assert_eq!(
            labels,
            vec![
                ("a1".to_string(), 0, "A001_C003.mov".to_string()),
                ("v1".to_string(), 0, "Opening shot".to_string()),
                ("v1".to_string(), 15, "b-roll.mp4".to_string()),
                ("v2".to_string(), 10, "Overlay".to_string()),
            ]
        );
    }
}
