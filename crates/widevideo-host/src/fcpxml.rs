//! Final Cut Pro XML (FCPXML 1.10) export from the project timeline.
//!
//! The document is a one-library, one-event, one-project FCPXML file that
//! Final Cut Pro and DaVinci Resolve can import. The primary video track (the
//! video track with the most clips) becomes the spine, with `<gap>` elements
//! filling the holes; clips on other video tracks and on audio tracks are
//! attached as connected clips (`lane` positive above the spine, negative for
//! audio) inside the spine item that covers their start frame. Times are
//! rational seconds at the project's exact frame rate.
//!
//! FCPXML cannot be written faithfully for everything the timeline can hold,
//! so clips the exporter cannot represent are skipped or simplified and
//! reported in `warnings` instead of being silently lost: title/generator
//! clips without a media file are skipped, transitions and clip effects are
//! not exported, and speed changes are exported at normal speed.

use widevideo_core::{Clip, Frame, FrameRate, Project, Source, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FCPXML_VERSION: &str = "1.10";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FcpxmlResult {
    /// The FCPXML document text (LF line endings, trailing newline).
    pub fcpxml: String,
    pub title: String,
    /// The video format name written to `<format name="...">`.
    pub format: String,
    pub frame_rate: FrameRate,
    /// Sequence length in frames (the latest clip end on the timeline).
    pub duration_frames: i64,
    /// Media-backed clips written (spine + connected).
    pub clips: usize,
    /// Unique media assets referenced by the document.
    pub assets: usize,
    /// Human-readable notes about timeline features FCPXML export cannot carry.
    pub warnings: Vec<String>,
}

fn clean_title(raw: &str) -> String {
    let line: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = line.chars().take(120).collect::<String>();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed
    }
}

fn escape_xml(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() || *c == '\t' || *c == '\n')
        .collect();
    cleaned
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Format `frames` at `rate` as an FCPXML rational-seconds value: `0s`,
/// `20s`, `1/25s`, `1001/30000s`. The value is reduced to lowest terms.
fn time_value(frames: i64, rate: FrameRate) -> String {
    if frames == 0 {
        return "0s".to_string();
    }
    let numerator = i128::from(frames) * i128::from(rate.den);
    let denominator = i128::from(rate.num);
    let negative = numerator < 0;
    let mut a = numerator.abs();
    let mut b = denominator.max(1);
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    let gcd = a.max(1);
    let num = numerator.abs() / gcd;
    let den = denominator / gcd;
    let sign = if negative { "-" } else { "" };
    if den == 1 {
        format!("{sign}{num}s")
    } else {
        format!("{sign}{num}/{den}s")
    }
}

/// FCPXML `FFVideoFormat...` name for the project raster and frame rate.
fn format_name(rate: FrameRate, width: u32, height: u32) -> String {
    let _ = width;
    if rate.den == 1 {
        format!("FFVideoFormat{height}p{}", rate.num)
    } else {
        let hundredths = (u64::from(rate.num) * 100 + u64::from(rate.den) / 2) / u64::from(rate.den);
        format!("FFVideoFormat{height}p{hundredths:04}")
    }
}

/// Convert a media resource path to a `file://` URL. Relative paths are made
/// absolute-looking so the document stays syntactically valid; Windows drive
/// paths become `file:///C:/...`.
fn file_url(resource: &str) -> String {
    let normalised = resource.replace('\\', "/");
    if normalised.starts_with("file:") {
        return normalised;
    }
    let mut encoded = String::new();
    for ch in normalised.chars() {
        match ch {
            ' ' => encoded.push_str("%20"),
            '%' => encoded.push_str("%25"),
            '#' => encoded.push_str("%23"),
            '?' => encoded.push_str("%3F"),
            '"' => encoded.push_str("%22"),
            _ => encoded.push(ch),
        }
    }
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn base_name(resource: &str) -> Option<&str> {
    resource
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .filter(|s| !s.is_empty())
}

fn clip_name(clip: &Clip, source_caption: Option<&str>, resource: Option<&str>) -> String {
    let raw = clip
        .label
        .as_deref()
        .or(source_caption)
        .or_else(|| resource.and_then(base_name))
        .unwrap_or(&clip.id);
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim().chars().take(120).collect::<String>();
    if trimmed.is_empty() {
        clip.id.clone()
    } else {
        trimmed
    }
}

/// A media-backed clip resolved for export.
struct ExportClip<'a> {
    track_index: usize,
    track_id: String,
    source_index: usize,
    clip: &'a Clip,
    name: String,
}

/// True for sources that generate pictures rather than point at a media file
/// (titles, colour clips, blipflash test generators). FCPXML export skips
/// them because there is no original media to reference.
pub(crate) fn is_generator_source(source: &Source) -> bool {
    let resource = source.resource.trim();
    let lower = resource.to_ascii_lowercase();
    resource.is_empty()
        || resource.starts_with('<')
        || resource.starts_with('#')
        || matches!(lower.as_str(), "black" | "white" | "color" | "colour")
        || matches!(
            source.service.as_str(),
            "blipflash" | "color" | "colour" | "kdenlivetitle" | "pango" | "qtext" | "qimage"
        )
}

fn media_resource<'a>(_clip: &'a Clip, source: Option<&'a Source>) -> Option<&'a str> {
    match source {
        Some(source) if !source.resource.trim().is_empty() && !is_generator_source(source) => {
            Some(source.resource.as_str())
        }
        _ => None,
    }
}

/// Export the project timeline as an FCPXML 1.10 library document.
///
/// `title` overrides the event/project name (defaults to the project name).
pub fn export_fcpxml(project: &Project, title: Option<&str>) -> Result<FcpxmlResult, String> {
    let rate = project.profile.frame_rate;
    if rate.num == 0 || rate.den == 0 {
        return Err("project frame rate is zero".to_string());
    }
    let title = clean_title(title.unwrap_or(&project.name));
    let format = format_name(rate, project.profile.width, project.profile.height);

    let mut warnings: Vec<String> = Vec::new();
    let mut skipped_unsupported = 0usize;
    let mut speed_clips = 0usize;
    let mut effect_clips = 0usize;
    let transitions = project.sequence.transitions.len();

    // Resolve every clip on every track; collect media-backed clips and the
    // per-source facts needed for the asset list.
    let mut clips: Vec<ExportClip> = Vec::new();
    let mut total_frames: i64 = 0;
    let mut has_video = vec![false; project.bin.len()];
    let mut has_audio = vec![false; project.bin.len()];
    let mut asset_frames: Vec<i64> = vec![0; project.bin.len()];
    for (track_index, track) in project.sequence.tracks.iter().enumerate() {
        for clip in &track.clips {
            let end = clip.start.0 + clip.duration.0;
            if clip.start.0 < 0 || clip.duration.0 <= 0 {
                return Err(format!(
                    "clip '{}' has an invalid range [{}, {})",
                    clip.id, clip.start.0, end
                ));
            }
            total_frames = total_frames.max(end);
            let source_pos = clip
                .source_id
                .as_deref()
                .and_then(|id| project.bin.iter().position(|source| source.id == id));
            let Some(source_index) = source_pos else {
                skipped_unsupported += 1;
                warnings.push(format!(
                    "clip '{}' on {} has no media source and was not exported",
                    clip.id, track.id
                ));
                continue;
            };
            let source = &project.bin[source_index];
            if media_resource(clip, Some(source)).is_none() {
                skipped_unsupported += 1;
                warnings.push(format!(
                    "clip '{}' on {} is a title or generator and was not exported (FCPXML export writes media-backed clips only)",
                    clip.id, track.id
                ));
                continue;
            }
            if (clip.speed - 1.0).abs() > 1e-9 {
                speed_clips += 1;
            }
            if !clip.effects.is_empty() {
                effect_clips += clip.effects.len();
            }
            match track.kind {
                TrackKind::Video => has_video[source_index] = true,
                TrackKind::Audio => has_audio[source_index] = true,
            }
            let consumed = ((clip.duration.0 as f64) * clip.speed.clamp(0.01, 100.0)).round() as i64;
            let source_in = clip.source_in.0.max(0);
            asset_frames[source_index] = asset_frames[source_index].max(source_in + consumed.max(1));
            clips.push(ExportClip {
                track_index,
                track_id: track.id.clone(),
                source_index,
                clip,
                name: clip_name(
                    clip,
                    source.caption.as_deref(),
                    media_resource(clip, Some(source)),
                ),
            });
        }
    }
    if skipped_unsupported > 0 {
        let _ = skipped_unsupported;
    }
    let _ = speed_clips;

    // Primary video track: most clips, ties to the first; fall back to the
    // first video track so an audio-only timeline still gets a (gap) spine.
    let mut primary: Option<usize> = None;
    let mut primary_clips = 0usize;
    for (index, track) in project.sequence.tracks.iter().enumerate() {
        if track.kind != TrackKind::Video {
            continue;
        }
        let count = clips
            .iter()
            .filter(|entry| entry.track_index == index)
            .count();
        if primary.is_none() || count > primary_clips {
            primary = Some(index);
            primary_clips = count;
        }
    }
    let primary_index = primary;

    // Assign asset ids in bin order so the resources block is deterministic.
    let mut asset_ids: Vec<Option<String>> = vec![None; project.bin.len()];
    let mut resource_xml = String::new();
    resource_xml.push_str(&format!(
        "        <format id=\"r1\" name=\"{}\" frameDuration=\"{}\" width=\"{}\" height=\"{}\"/>\n",
        escape_xml(&format),
        time_value(1, rate),
        project.profile.width,
        project.profile.height
    ));
    let mut next_resource = 2usize;
    let mut asset_count = 0usize;
    for (index, source) in project.bin.iter().enumerate() {
        let used = clips.iter().any(|entry| entry.source_index == index);
        if !used {
            continue;
        }
        let resource = source.resource.as_str();
        let id = format!("r{next_resource}");
        next_resource += 1;
        asset_ids[index] = Some(id.clone());
        asset_count += 1;
        let mut duration_frames = asset_frames[index].max(1);
        if let Some(length) = source.length {
            if length.0 > 0 {
                duration_frames = duration_frames.max(length.0);
            }
        }
        let mut attrs = String::new();
        attrs.push_str(&format!(
            " start=\"0s\" duration=\"{}\"",
            time_value(duration_frames, rate)
        ));
        if has_video[index] {
            attrs.push_str(" hasVideo=\"1\" format=\"r1\" videoSources=\"1\"");
        }
        if has_audio[index] {
            attrs.push_str(" hasAudio=\"1\" audioSources=\"1\" audioChannels=\"2\" audioRate=\"48000\"");
        }
        resource_xml.push_str(&format!(
            "        <asset id=\"{id}\" name=\"{}\"{attrs}>\n            <media-rep kind=\"original-media\" src=\"{}\"/>\n        </asset>\n",
            escape_xml(&clip_name_like(source)),
            escape_xml(&file_url(resource))
        ));
    }

    // Build spine items (primary track in record order) and attach connected
    // clips from every other track to the spine item covering their start.
    struct SpineItem {
        start: i64,
        duration: i64,
        clip: Option<usize>,
        connected: Vec<usize>,
    }
    let mut primary_positions: Vec<usize> = clips
        .iter()
        .enumerate()
        .filter(|(_, entry)| Some(entry.track_index) == primary_index)
        .map(|(index, _)| index)
        .collect();
    primary_positions.sort_by_key(|&index| (clips[index].clip.start.0, clips[index].clip.id.clone()));
    let mut spine: Vec<SpineItem> = Vec::new();
    let mut cursor = 0i64;
    for &position in &primary_positions {
        let start = clips[position].clip.start.0;
        if start > cursor {
            spine.push(SpineItem {
                start: cursor,
                duration: start - cursor,
                clip: None,
                connected: Vec::new(),
            });
        }
        let duration = clips[position].clip.duration.0;
        spine.push(SpineItem {
            start,
            duration,
            clip: Some(position),
            connected: Vec::new(),
        });
        cursor = start + duration;
    }
    if cursor < total_frames {
        spine.push(SpineItem {
            start: cursor,
            duration: total_frames - cursor,
            clip: None,
            connected: Vec::new(),
        });
    }

    // Lane numbers: non-primary video tracks get 1.., audio tracks get -1..
    let mut video_lane = 0i32;
    let mut audio_lane = 0i32;
    let mut track_lanes: BTreeMap<usize, i32> = BTreeMap::new();
    for (index, track) in project.sequence.tracks.iter().enumerate() {
        if Some(index) == primary_index {
            track_lanes.insert(index, 0);
            continue;
        }
        match track.kind {
            TrackKind::Video => {
                video_lane += 1;
                track_lanes.insert(index, video_lane);
            }
            TrackKind::Audio => {
                audio_lane += 1;
                track_lanes.insert(index, -audio_lane);
            }
        }
    }
    let mut connected: Vec<usize> = clips
        .iter()
        .enumerate()
        .filter(|(_, entry)| Some(entry.track_index) != primary_index)
        .map(|(index, _)| index)
        .collect();
    connected.sort_by_key(|&index| {
        (
            clips[index].clip.start.0,
            track_lanes.get(&clips[index].track_index).copied().unwrap_or(0),
            clips[index].clip.id.clone(),
        )
    });
    let mut orphan_clips = 0usize;
    for position in connected {
        let start = clips[position].clip.start.0;
        let target = spine
            .iter_mut()
            .find(|item| start >= item.start && start < item.start + item.duration);
        match target {
            Some(item) => item.connected.push(position),
            None => {
                orphan_clips += 1;
                warnings.push(format!(
                    "clip '{}' on {} starts outside the exported spine range and was not exported",
                    clips[position].clip.id, clips[position].track_id
                ));
            }
        }
    }

    let mut spine_xml = String::new();
    for item in &spine {
        match item.clip {
            Some(position) => {
                let entry = &clips[position];
                let source_index = entry.source_index;
                let asset_id = asset_ids[source_index]
                    .clone()
                    .unwrap_or_else(|| "r2".to_string());
                let clip = entry.clip;
                let attributes = format!(
                    "ref=\"{asset_id}\" offset=\"{}\" name=\"{}\" start=\"{}\" duration=\"{}\" format=\"r1\" tcFormat=\"NDF\"",
                    time_value(item.start, rate),
                    escape_xml(&entry.name),
                    time_value(clip.source_in.0.max(0), rate),
                    time_value(clip.duration.0, rate)
                );
                spine_xml.push_str(&format!("                        <asset-clip {attributes}"));
                if item.connected.is_empty() {
                    spine_xml.push_str("/>\n");
                } else {
                    spine_xml.push_str(">\n");
                    for &child_position in &item.connected {
                        spine_xml.push_str(&connected_clip_xml(
                            &clips[child_position],
                            &asset_ids,
                            track_lanes
                                .get(&clips[child_position].track_index)
                                .copied()
                                .unwrap_or(1),
                            clips[child_position].clip.start.0 - item.start,
                            rate,
                            &project.sequence.tracks[clips[child_position].track_index].kind,
                        ));
                    }
                    spine_xml.push_str("                        </asset-clip>\n");
                }
            }
            None => {
                if item.connected.is_empty() {
                    spine_xml.push_str(&format!(
                        "                        <gap offset=\"{}\" duration=\"{}\"/>\n",
                        time_value(item.start, rate),
                        time_value(item.duration, rate)
                    ));
                } else {
                    spine_xml.push_str(&format!(
                        "                        <gap offset=\"{}\" duration=\"{}\">\n",
                        time_value(item.start, rate),
                        time_value(item.duration, rate)
                    ));
                    for &child_position in &item.connected {
                        spine_xml.push_str(&connected_clip_xml(
                            &clips[child_position],
                            &asset_ids,
                            track_lanes
                                .get(&clips[child_position].track_index)
                                .copied()
                                .unwrap_or(1),
                            clips[child_position].clip.start.0 - item.start,
                            rate,
                            &project.sequence.tracks[clips[child_position].track_index].kind,
                        ));
                    }
                    spine_xml.push_str("                        </gap>\n");
                }
            }
        }
    }
    if spine.is_empty() {
        // Empty timeline: an empty spine is still a valid sequence.
        spine_xml.push_str(&format!(
            "                        <gap offset=\"0s\" duration=\"{}\"/>\n",
            time_value(total_frames.max(1), rate)
        ));
    }
    let _ = orphan_clips;

    // Summarise what the exporter could not carry.
    let mut notes: Vec<String> = Vec::new();
    if transitions > 0 {
        notes.push(format!(
            "{transitions} transition(s) were not exported: FCPXML export writes hard cuts only"
        ));
    }
    if effect_clips > 0 {
        notes.push(format!(
            "{effect_clips} clip effect(s) (grades, LUTs, motion, other filters) were not exported"
        ));
    }
    if speed_clips > 0 {
        notes.push(format!(
            "{speed_clips} clip(s) with speed changes were exported at normal speed"
        ));
    }
    if project.sequence.tracks.iter().any(|track| {
        track.kind == TrackKind::Audio
            && project
                .track_mix
                .get(&track.id)
                .is_some_and(|mix| mix.gain_db.abs() > 1e-9 || mix.pan.abs() > 1e-9)
    }) {
        notes.push("audio mixer gain/pan settings were not exported".to_string());
    }
    if project.markers.iter().any(|marker| marker.frame.0 >= Frame::ZERO.0) && !project.markers.is_empty() {
        notes.push(format!(
            "{} marker(s) were not exported",
            project.markers.len()
        ));
    }
    if !warnings.is_empty() {
        // Clip-level notes (skipped titles/generators, orphan clips) stay first.
        let skipped = warnings.len();
        let _ = skipped;
        let mut combined = warnings;
        combined.extend(notes);
        warnings = combined;
    } else {
        warnings = notes;
    }

    let mut document = String::new();
    document.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    document.push_str("<!DOCTYPE fcpxml>\n");
    document.push_str(&format!("<fcpxml version=\"{FCPXML_VERSION}\">\n"));
    document.push_str("    <resources>\n");
    document.push_str(&resource_xml);
    document.push_str("    </resources>\n");
    document.push_str("    <library>\n");
    document.push_str(&format!("        <event name=\"{}\">\n", escape_xml(&title)));
    document.push_str(&format!("            <project name=\"{}\">\n", escape_xml(&title)));
    document.push_str(&format!(
        "                <sequence format=\"r1\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\" audioLayout=\"stereo\" audioRate=\"48k\">\n",
        time_value(total_frames, rate)
    ));
    document.push_str("                    <spine>\n");
    document.push_str(&spine_xml);
    document.push_str("                    </spine>\n");
    document.push_str("                </sequence>\n");
    document.push_str("            </project>\n");
    document.push_str("        </event>\n");
    document.push_str("    </library>\n");
    document.push_str("</fcpxml>\n");

    Ok(FcpxmlResult {
        fcpxml: document,
        title,
        format,
        frame_rate: rate,
        duration_frames: total_frames,
        clips: clips.len(),
        assets: asset_count,
        warnings,
    })
}

fn clip_name_like(source: &Source) -> String {
    source
        .caption
        .clone()
        .filter(|caption| !caption.trim().is_empty())
        .or_else(|| base_name(&source.resource).map(str::to_string))
        .unwrap_or_else(|| source.id.clone())
}

#[allow(clippy::too_many_arguments)]
fn connected_clip_xml(
    entry: &ExportClip<'_>,
    asset_ids: &[Option<String>],
    lane: i32,
    offset: i64,
    rate: FrameRate,
    kind: &TrackKind,
) -> String {
    let asset_id = asset_ids[entry.source_index]
        .clone()
        .unwrap_or_else(|| "r2".to_string());
    let format_attr = match kind {
        TrackKind::Video => " format=\"r1\"",
        TrackKind::Audio => "",
    };
    let role_attr = match kind {
        TrackKind::Audio => " audioRole=\"dialogue\"",
        TrackKind::Video => "",
    };
    format!(
        "                            <asset-clip ref=\"{asset_id}\" lane=\"{lane}\" offset=\"{}\" name=\"{}\" start=\"{}\" duration=\"{}\"{format_attr} tcFormat=\"NDF\"{role_attr}/>\n",
        time_value(offset, rate),
        escape_xml(&entry.name),
        time_value(entry.clip.source_in.0.max(0), rate),
        time_value(entry.clip.duration.0, rate)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::{Marker, Profile, Sequence, Title, Track, Transition};
    use std::collections::BTreeMap;

    fn rate() -> FrameRate {
        FrameRate::new(25, 1).unwrap()
    }

    fn source(id: &str, resource: &str, length: i64) -> Source {
        Source {
            id: id.into(),
            service: "avformat-novalidate".into(),
            resource: resource.into(),
            length: Some(Frame(length)),
            caption: None,
            hash: None,
            extra: BTreeMap::new(),
            title: None,
        }
    }

    fn clip(id: &str, source_id: &str, start: i64, duration: i64) -> Clip {
        Clip {
            id: id.into(),
            source_id: Some(source_id.into()),
            resource: None,
            start: Frame(start),
            duration: Frame(duration),
            source_in: Frame(0),
            speed: 1.0,
            effects: Vec::new(),
            label: None,
            color: None,
        }
    }

    fn track(id: &str, kind: TrackKind, clips: Vec<Clip>) -> Track {
        Track {
            id: id.into(),
            kind,
            name: String::new(),
            muted: false,
            hidden: false,
            locked: false,
            height: 67,
            clips,
            effects: Vec::new(),
        }
    }

    fn project(tracks: Vec<Track>) -> Project {
        Project {
            id: "p".into(),
            name: "My Cut".into(),
            profile: Profile::hd_1080p25(),
            revision: 0,
            zone: None,
            settings: BTreeMap::new(),
            bin: vec![
                source("s1", "D:/media/Opening Shot.mp4", 250),
                source("s2", "D:/media/music.wav", 500),
            ],
            sequence: Sequence {
                id: "seq".into(),
                tracks,
                transitions: Vec::new(),
            },
            markers: Vec::new(),
            marker_categories: Vec::new(),
            guides: Vec::new(),
            track_mix: BTreeMap::new(),
        }
    }

    #[test]
    fn time_values_are_rational_seconds() {
        assert_eq!(time_value(0, rate()), "0s");
        assert_eq!(time_value(500, rate()), "20s");
        assert_eq!(time_value(1, rate()), "1/25s");
        assert_eq!(time_value(7, rate()), "7/25s");
        assert_eq!(time_value(37, rate()), "37/25s");
        assert_eq!(time_value(-5, rate()), "-1/5s");
        // 30000/1001: one frame is 1001/30000 s, 30000 frames are 1001 s.
        let ntsc = FrameRate::new(30000, 1001).unwrap();
        assert_eq!(time_value(1, ntsc), "1001/30000s");
        assert_eq!(time_value(30000, ntsc), "1001s");
        assert_eq!(time_value(30, ntsc), "1001/1000s");
        assert_eq!(time_value(3, FrameRate::new(24, 1).unwrap()), "1/8s");
    }

    #[test]
    fn format_names_raster_and_rate() {
        assert_eq!(format_name(rate(), 1920, 1080), "FFVideoFormat1080p25");
        assert_eq!(
            format_name(FrameRate::new(30, 1).unwrap(), 1280, 720),
            "FFVideoFormat720p30"
        );
        assert_eq!(
            format_name(FrameRate::new(30000, 1001).unwrap(), 1920, 1080),
            "FFVideoFormat1080p2997"
        );
        assert_eq!(
            format_name(FrameRate::new(24000, 1001).unwrap(), 3840, 2160),
            "FFVideoFormat2160p2398"
        );
        assert_eq!(
            format_name(FrameRate::new(25, 2).unwrap(), 640, 360),
            "FFVideoFormat360p1250"
        );
    }

    #[test]
    fn file_urls_are_escaped_and_windows_friendly() {
        assert_eq!(
            file_url("D:\\media\\Opening Shot.mp4"),
            "file:///D:/media/Opening%20Shot.mp4"
        );
        assert_eq!(file_url("/home/user/a#b.mov"), "file:///home/user/a%23b.mov");
        assert_eq!(file_url("file:///D:/x.mp4"), "file:///D:/x.mp4");
        assert_eq!(file_url("rel%20dir/x.mp4"), "file:///rel%2520dir/x.mp4");
    }

    #[test]
    fn export_writes_spine_gaps_and_connected_audio() {
        let mut opening = clip("c1", "s1", 0, 50);
        opening.label = Some("Opening shot".into());
        let mut p = project(vec![
            track("v1", TrackKind::Video, vec![opening, clip("c2", "s1", 75, 25)]),
            track("a1", TrackKind::Audio, vec![clip("a0", "s2", 0, 100)]),
        ]);
        p.bin[0].caption = Some("Opening.mp4".into());
        let result = export_fcpxml(&p, None).unwrap();
        let xml = &result.fcpxml;
        assert_eq!(result.title, "My Cut");
        assert_eq!(result.format, "FFVideoFormat1080p25");
        assert_eq!(result.frame_rate, rate());
        assert_eq!(result.duration_frames, 100);
        assert_eq!(result.clips, 3);
        assert_eq!(result.assets, 2);
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        assert!(xml.starts_with(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">\n"
        ));
        assert!(xml.ends_with("</fcpxml>\n"));
        assert!(xml.contains("<format id=\"r1\" name=\"FFVideoFormat1080p25\" frameDuration=\"1/25s\" width=\"1920\" height=\"1080\"/>"));
        // Assets: first source is video-only (even though clips carry no
        // audio track), second is audio-only.
        assert!(xml.contains("<asset id=\"r2\" name=\"Opening.mp4\" start=\"0s\" duration=\"10s\" hasVideo=\"1\" format=\"r1\" videoSources=\"1\">"), "{xml}");
        assert!(xml.contains("<media-rep kind=\"original-media\" src=\"file:///D:/media/Opening%20Shot.mp4\"/>"));
        assert!(xml.contains("<asset id=\"r3\" name=\"music.wav\" start=\"0s\" duration=\"20s\" hasAudio=\"1\" audioSources=\"1\" audioChannels=\"2\" audioRate=\"48000\">"), "{xml}");
        assert!(!xml.contains("r2\" name=\"Opening.mp4\" start=\"0s\" duration=\"10s\" hasVideo=\"1\" format=\"r1\" videoSources=\"1\" hasAudio"));
        // Sequence and spine: clip, gap, clip, trailing gap to cover audio.
        assert!(xml.contains("<sequence format=\"r1\" duration=\"4s\" tcStart=\"0s\" tcFormat=\"NDF\" audioLayout=\"stereo\" audioRate=\"48k\">"), "{xml}");
        assert!(xml.contains("<asset-clip ref=\"r2\" offset=\"0s\" name=\"Opening shot\" start=\"0s\" duration=\"2s\" format=\"r1\" tcFormat=\"NDF\">"), "{xml}");
        assert!(xml.contains("<asset-clip ref=\"r3\" lane=\"-1\" offset=\"0s\" name=\"music.wav\" start=\"0s\" duration=\"4s\" tcFormat=\"NDF\" audioRole=\"dialogue\"/>"), "{xml}");
        assert!(xml.contains("<gap offset=\"2s\" duration=\"1s\"/>"), "{xml}");
        assert!(xml.contains("<asset-clip ref=\"r2\" offset=\"3s\" name=\"Opening.mp4\" start=\"0s\" duration=\"1s\" format=\"r1\" tcFormat=\"NDF\"/>"), "{xml}");
        assert!(xml.contains("<project name=\"My Cut\">"));
        // Spine clips plus the connected audio clip.
        assert_eq!(xml.matches("<asset-clip ").count(), 3);
    }

    #[test]
    fn multi_track_lanes_and_title_override() {
        let mut p = project(vec![
            track("v1", TrackKind::Video, vec![clip("c1", "s1", 0, 100)]),
            track("v2", TrackKind::Video, vec![clip("c2", "s1", 25, 25)]),
            track("v3", TrackKind::Video, vec![clip("c3", "s1", 0, 50)]),
            track("a1", TrackKind::Audio, vec![clip("a1", "s2", 10, 20)]),
            track("a2", TrackKind::Audio, vec![clip("a2", "s2", 0, 100)]),
        ]);
        p.name = "Ignored".into();
        let result = export_fcpxml(&p, Some("Cut <1> & \"draft\"")).unwrap();
        assert_eq!(result.title, "Cut <1> & \"draft\"");
        let xml = &result.fcpxml;
        assert!(xml.contains("<event name=\"Cut &lt;1&gt; &amp; &quot;draft&quot;\">"), "{xml}");
        assert!(xml.contains("<project name=\"Cut &lt;1&gt; &amp; &quot;draft&quot;\">"));
        // v2 -> lane 1, v3 -> lane 2, a1 -> lane -1, a2 -> lane -2.
        assert!(xml.contains("ref=\"r2\" lane=\"1\" offset=\"1s\" name=\"Opening Shot.mp4\""), "{xml}");
        assert!(xml.contains("ref=\"r2\" lane=\"2\" offset=\"0s\" name=\"Opening Shot.mp4\""), "{xml}");
        assert!(xml.contains("ref=\"r3\" lane=\"-1\" offset=\"2/5s\" name=\"music.wav\""), "{xml}");
        assert!(xml.contains("lane=\"-2\" offset=\"0s\""), "{xml}");
    }

    #[test]
    fn warnings_cover_titles_effects_speed_transitions_and_markers() {
        let mut title = Source {
            id: "t1".into(),
            service: "kdenlivetitle".into(),
            resource: String::new(),
            length: Some(Frame(75)),
            caption: None,
            hash: None,
            extra: BTreeMap::new(),
            title: Some(Title {
                text: "Hello".into(),
                font_size: 48,
                color: "#ffffffff".into(),
            }),
        };
        title.caption = Some("Title".into());
        let mut fast = clip("fast", "s1", 0, 50);
        fast.speed = 2.0;
        fast.effects.push(widevideo_core::Effect {
            id: "grade-lgg".into(),
            service: "lift_gamma_gain".into(),
            params: BTreeMap::new(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: None,
        });
        let mut audio = clip("a", "s2", 0, 100);
        audio.effects.push(widevideo_core::Effect {
            id: "fx-vol".into(),
            service: "volume".into(),
            params: BTreeMap::new(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: None,
        });
        let mut p = project(vec![
            track("v1", TrackKind::Video, vec![fast, clip("title", "t1", 50, 25)]),
            track("a1", TrackKind::Audio, vec![audio]),
        ]);
        p.bin.push(title);
        p.sequence.transitions.push(Transition {
            id: "tr".into(),
            service: "luma".into(),
            from_track: Some("v1".into()),
            to_track: "a1".into(),
            params: BTreeMap::new(),
            disabled: false,
        });
        p.markers.push(Marker {
            id: "m1".into(),
            frame: Frame(10),
            text: "Mark".into(),
            category: None,
            color: None,
            duration: None,
        });
        p.track_mix.insert(
            "a1".into(),
            widevideo_core::TrackMix {
                gain_db: -6.0,
                pan: 0.0,
            },
        );
        let result = export_fcpxml(&p, None).unwrap();
        // The title clip is skipped, the two media clips remain.
        assert_eq!(result.clips, 2);
        assert_eq!(result.assets, 2);
        let joined = result.warnings.join("\n");
        assert!(joined.contains("clip 'title' on v1 is a title or generator and was not exported"), "{joined}");
        assert!(joined.contains("1 transition(s) were not exported"), "{joined}");
        assert!(joined.contains("2 clip effect(s)"), "{joined}");
        assert!(joined.contains("1 clip(s) with speed changes were exported at normal speed"), "{joined}");
        assert!(joined.contains("audio mixer gain/pan settings were not exported"), "{joined}");
        assert!(joined.contains("1 marker(s) were not exported"), "{joined}");
        // Skipped title leaves a gap on the spine for its range.
        let xml = &result.fcpxml;
        assert!(xml.contains("<gap offset=\"2s\" duration=\"2s\"/>"), "{xml}");
        assert!(!xml.contains("ref=\"r4\""), "{xml}");
    }

    #[test]
    fn empty_and_audio_only_timelines_export_a_gap_spine() {
        let empty = project(vec![
            track("v1", TrackKind::Video, vec![]),
            track("a1", TrackKind::Audio, vec![]),
        ]);
        let result = export_fcpxml(&empty, None).unwrap();
        assert_eq!(result.clips, 0);
        assert_eq!(result.assets, 0);
        assert_eq!(result.duration_frames, 0);
        assert!(result.fcpxml.contains("<spine>\n                        <gap offset=\"0s\" duration=\"1/25s\"/>\n                    </spine>"), "{}", result.fcpxml);
        assert!(!result.fcpxml.contains("<asset "));

        // Audio-only: the spine is one gap with the audio as a connected clip.
        let audio_only = project(vec![
            track("v1", TrackKind::Video, vec![]),
            track("a1", TrackKind::Audio, vec![clip("a", "s2", 25, 50)]),
        ]);
        let result = export_fcpxml(&audio_only, Some("  ")).unwrap();
        assert_eq!(result.title, "Untitled");
        assert_eq!(result.clips, 1);
        let xml = &result.fcpxml;
        assert!(xml.contains("<spine>\n                        <gap offset=\"0s\" duration=\"3s\">"), "{xml}");
        assert!(xml.contains("<asset-clip ref=\"r2\" lane=\"-1\" offset=\"1s\" name=\"music.wav\""), "{xml}");
        // Zero-rate projects are refused.
        let mut broken = project(vec![]);
        broken.profile.frame_rate = FrameRate { num: 0, den: 1 };
        assert!(export_fcpxml(&broken, None).unwrap_err().contains("frame rate is zero"));
    }

    #[test]
    fn asset_duration_covers_longest_source_use_and_captions_win() {
        // Two clips from one source: source_in 50 + 75 frames beats the
        // declared 100-frame length; the asset duration is 125/25 = 5 s.
        let mut second = clip("b", "s1", 100, 75);
        second.source_in = Frame(50);
        let mut p = project(vec![track("v1", TrackKind::Video, vec![clip("a", "s1", 0, 50), second])]);
        p.bin[0].length = Some(Frame(100));
        p.bin[0].caption = Some("My Clip & More".into());
        let result = export_fcpxml(&p, None).unwrap();
        let xml = &result.fcpxml;
        assert!(xml.contains("name=\"My Clip &amp; More\" start=\"0s\" duration=\"5s\""), "{xml}");
        // Clip names follow label > source caption > file basename.
        p.sequence.tracks[0].clips[0].label = Some("Renamed \"A\"".into());
        let result = export_fcpxml(&p, None).unwrap();
        assert!(result.fcpxml.contains("name=\"Renamed &quot;A&quot;\""));
        assert!(result.fcpxml.contains("start=\"2s\" duration=\"3s\""), "{}", result.fcpxml);
    }
}
