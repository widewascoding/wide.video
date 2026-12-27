//! SRT caption export and import helpers.
//!
//! Captions are plain title clips (`kdenlivetitle` with the `Title` model):
//! export walks title clips on video tracks and writes an `.srt` document;
//! import turns SRT cues into one title source + timeline clip per cue on a
//! chosen track, applied as a normal journaled transaction.

use widevideo_core::{
    format_srt, parse_srt, CaptionCue, Clip, Frame, FrameRate, Operation, Project, Source, Title,
    TrackKind, MLT_TITLE_SERVICE,
};

/// The default caption track: the highest-index (topmost) video track.
pub fn default_caption_track(project: &Project) -> Option<String> {
    project
        .sequence
        .tracks
        .iter()
        .rev()
        .find(|track| track.kind == TrackKind::Video)
        .map(|track| track.id.clone())
}

/// Collect caption cues from title clips on video tracks (optionally only one
/// track), in timeline order. Split title clips become separate cues carrying
/// the same text; non-title clips and opaque imported titles are skipped.
pub fn export_cues(project: &Project, track_filter: Option<&str>) -> Vec<CaptionCue> {
    let mut cues: Vec<(Frame, Frame, String)> = Vec::new();
    for track in &project.sequence.tracks {
        if track.kind != TrackKind::Video {
            continue;
        }
        if let Some(wanted) = track_filter {
            if track.id != wanted {
                continue;
            }
        }
        for clip in &track.clips {
            let Some(source_id) = clip.source_id.as_deref() else {
                continue;
            };
            let Some(source) = project.bin.iter().find(|s| s.id == source_id) else {
                continue;
            };
            let Some(title) = source.title.as_ref().filter(|_| source.is_title()) else {
                continue;
            };
            cues.push((clip.start, clip.start + clip.duration, title.text.clone()));
        }
    }
    cues.sort_by_key(|(start, end, _)| (*start, *end));
    cues.into_iter()
        .map(|(start, end, text)| CaptionCue { start, end, text })
        .collect()
}

/// Format the project's title clips as an SRT document at the project fps.
pub fn export_srt(project: &Project, track_filter: Option<&str>) -> (String, usize) {
    let cues = export_cues(project, track_filter);
    (format_srt(&cues, project.profile.frame_rate), cues.len())
}

/// Parse an SRT document at the project fps.
pub fn parse_srt_for_project(project: &Project, text: &str) -> Result<Vec<CaptionCue>, String> {
    parse_srt(text, project.profile.frame_rate).map_err(|err| err.to_string())
}

fn summary_caption(text: &str) -> String {
    let first = text.lines().next().unwrap_or("Caption").trim();
    let summary: String = first.chars().take(40).collect();
    if summary.is_empty() {
        "Caption".into()
    } else {
        summary
    }
}

/// Next free `{prefix}-{n}` id (starting at 1), recording it as used.
fn next_numbered_id(prefix: &str, used: &mut std::collections::HashSet<String>) -> String {
    let mut n = 1usize;
    loop {
        let candidate = format!("{prefix}-{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

/// Build the operations that add one title source + timeline clip per cue.
///
/// `track_id` must be an existing video track; cues must not overlap each
/// other or any clip already on that track. IDs are `caption-N` /
/// `caption-clip-N`, skipping ids already used anywhere in the project.
pub fn import_operations(
    project: &Project,
    cues: &[CaptionCue],
    track_id: &str,
    font_size: u32,
    color: &str,
) -> Result<Vec<Operation>, String> {
    if cues.is_empty() {
        return Err("SRT file contains no caption cues".into());
    }
    let track = project
        .sequence
        .tracks
        .iter()
        .find(|t| t.id == track_id)
        .ok_or_else(|| format!("unknown caption track '{track_id}'"))?;
    if track.kind != TrackKind::Video {
        return Err(format!(
            "caption track '{track_id}' is not a video track (titles render on video tracks)"
        ));
    }
    if track.locked {
        return Err(format!("track '{track_id}' is locked"));
    }
    let template_title = Title {
        text: "Caption".into(),
        font_size,
        color: color.to_string(),
    };
    let template_title = template_title
        .normalized()
        .map_err(|err| format!("invalid caption title style: {err}"))?;

    for (index, cue) in cues.iter().enumerate() {
        if cue.start < Frame::ZERO || cue.end <= cue.start {
            return Err(format!(
                "caption cue {} has an invalid range [{} , {})",
                index + 1,
                cue.start,
                cue.end
            ));
        }
        for existing in &track.clips {
            let existing_end = existing.start + existing.duration;
            if cue.start < existing_end && existing.start < cue.end {
                return Err(format!(
                    "caption cue {} [{} , {}) overlaps clip '{}' [{} , {}) on track '{track_id}'",
                    index + 1,
                    cue.start,
                    cue.end,
                    existing.id,
                    existing.start,
                    existing_end
                ));
            }
        }
    }

    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    for source in &project.bin {
        used.insert(source.id.clone());
    }
    used.insert(project.sequence.id.clone());
    for track in &project.sequence.tracks {
        used.insert(track.id.clone());
        for clip in &track.clips {
            used.insert(clip.id.clone());
        }
    }

    let mut operations = Vec::with_capacity(cues.len() * 2);
    for cue in cues {
        let title = Title {
            text: cue.text.clone(),
            ..template_title.clone()
        };
        title
            .normalized()
            .map_err(|err| format!("caption text is not a valid title: {err}"))?;
        let duration = cue.end - cue.start;
        let source_id = next_numbered_id("caption", &mut used);
        let clip_id = next_numbered_id("caption-clip", &mut used);
        operations.push(Operation::AddSource {
            source: Source {
                id: source_id.clone(),
                service: MLT_TITLE_SERVICE.to_string(),
                resource: String::new(),
                length: Some(duration),
                caption: Some(summary_caption(&title.text)),
                hash: None,
                extra: std::collections::BTreeMap::new(),
                title: Some(title),
            },
        });
        operations.push(Operation::AddClip {
            track_id: track_id.to_string(),
            clip: Clip {
                id: clip_id,
                source_id: Some(source_id),
                resource: None,
                start: cue.start,
                duration,
                source_in: Frame::ZERO,
                speed: 1.0,
                effects: Vec::new(),
                label: None,
                color: None,
            },
        });
    }
    Ok(operations)
}

/// Parse SRT and build import operations in one step.
pub fn import_srt(
    project: &Project,
    text: &str,
    track_id: Option<&str>,
    font_size: u32,
    color: &str,
) -> Result<(String, Vec<Operation>, usize), String> {
    let track = match track_id {
        Some(id) => id.to_string(),
        None => default_caption_track(project)
            .ok_or_else(|| "project has no video track for captions".to_string())?,
    };
    let cues = parse_srt_for_project(project, text)?;
    let count = cues.len();
    let operations = import_operations(project, &cues, &track, font_size, color)?;
    Ok((track, operations, count))
}

/// Total duration in frames spanned by a cue list (0 when empty).
pub fn cues_span(cues: &[CaptionCue]) -> Frame {
    cues.iter()
        .map(|cue| cue.end)
        .max()
        .unwrap_or(Frame::ZERO)
}

/// Frame rate helper exported for callers formatting their own timestamps.
pub fn project_rate(project: &Project) -> FrameRate {
    project.profile.frame_rate
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::{Profile, Project};


    fn track(id: &str, kind: TrackKind) -> widevideo_core::Track {
        widevideo_core::Track {
            id: id.into(),
            kind,
            name: id.into(),
            muted: false,
            hidden: false,
            locked: false,
            height: 67,
            clips: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn base_project() -> Project {
        let mut project = Project::empty("Captions", Profile::hd_1080p25());
        project.sequence.tracks = vec![
            track("a1", TrackKind::Audio),
            track("v1", TrackKind::Video),
            track("v2", TrackKind::Video),
        ];
        project
    }

    fn project_with_caption() -> Project {
        let project = base_project();
        let text = "1\n00:00:00,000 --> 00:00:01,000\nHello\n\n2\n00:00:02,000 --> 00:00:03,000\n<i>World</i> &amp; friends\n";
        let (track, ops, count) = import_srt(&project, text, None, 48, "#ffffff").unwrap();
        assert_eq!(track, "v2");
        assert_eq!(count, 2);
        let mut engine = widevideo_core::Engine::new(project).unwrap();
        engine
            .apply(widevideo_core::Transaction::new("captions", "test", ops))
            .unwrap();
        engine.project().clone()
    }

    #[test]
    fn srt_import_creates_title_clips_and_export_round_trips() {
        let project = project_with_caption();
        let v2 = project.sequence.track("v2").unwrap();
        assert_eq!(v2.clips.len(), 2);
        let first = &v2.clips[0];
        assert_eq!(first.start, Frame(0));
        assert_eq!(first.duration, Frame(25));
        let source = project
            .bin
            .iter()
            .find(|s| s.id == first.source_id.clone().unwrap())
            .unwrap();
        assert_eq!(source.title.as_ref().unwrap().text, "Hello");
        assert_eq!(source.service, MLT_TITLE_SERVICE);
        assert_eq!(source.caption.as_deref(), Some("Hello"));

        let (srt, count) = export_srt(&project, None);
        assert_eq!(count, 2);
        assert!(srt.contains("1\n00:00:00,000 --> 00:00:01,000\nHello\n"), "{srt}");
        assert!(srt.contains("2\n00:00:02,000 --> 00:00:03,000\nWorld & friends\n"), "{srt}");

        // A second import appends fresh non-colliding ids on another track.
        let text = "00:00:04,000 --> 00:00:05,000\nAgain\n";
        let (_, ops, _) = import_srt(&project, text, Some("v2"), 48, "#ffffff").unwrap();
        let mut engine = widevideo_core::Engine::new(project.clone()).unwrap();
        engine
            .apply(widevideo_core::Transaction::new("captions 2", "test", ops))
            .unwrap();
        let ids: Vec<String> = engine
            .project()
            .bin
            .iter()
            .map(|s| s.id.clone())
            .collect();
        assert_eq!(ids.iter().filter(|id| id.starts_with("caption-")).count(), 3);
        assert_eq!(export_cues(engine.project(), Some("v2")).len(), 3);
    }

    #[test]
    fn srt_import_rejects_overlaps_locked_or_audio_tracks_and_bad_style() {
        let project = project_with_caption();
        // Cue overlapping an existing caption on the same track.
        let text = "00:00:00,500 --> 00:00:01,500\nOverlap\n";
        let err = import_srt(&project, text, Some("v2"), 48, "#ffffff").unwrap_err();
        assert!(err.contains("overlaps clip"), "{err}");
        // Audio track.
        let err = import_srt(&project, "00:00:10,000 --> 00:00:11,000\nHi\n", Some("a1"), 48, "#ffffff")
            .unwrap_err();
        assert!(err.contains("not a video track"), "{err}");
        // Unknown track.
        assert!(import_srt(&project, "00:00:10,000 --> 00:00:11,000\nHi\n", Some("v9"), 48, "#ffffff")
            .unwrap_err()
            .contains("unknown caption track"));
        // Bad style and empty file.
        let err = import_srt(&project, "00:00:10,000 --> 00:00:11,000\nHi\n", Some("v2"), 2, "#ffffff")
            .unwrap_err();
        assert!(err.contains("invalid caption title style"), "{err}");
        let err = import_srt(&project, "  \n", Some("v2"), 48, "#ffffff").unwrap_err();
        assert!(err.contains("no caption cues"), "{err}");

        // Locked track: lock v2 on a fresh project.
        let mut fresh = base_project();
        fresh.sequence.tracks[2].locked = true;
        let err = import_srt(&fresh, "00:00:10,000 --> 00:00:11,000\nHi\n", Some("v2"), 48, "#ffffff")
            .unwrap_err();
        assert!(err.contains("locked"), "{err}");
    }
}
