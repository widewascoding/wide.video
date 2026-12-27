//! Automatic re-cut to a reference or template pacing: the "pacing half" of
//! copying an edit style. `recut_operations_from_profile` takes a measured
//! `StyleProfile` (from `style::analyze_style`) and
//! `recut_operations_from_template` takes a `StyleTemplate`; both lay the
//! project's own media sources end to end on a new or empty video track,
//! cutting them into shots whose lengths follow the reference's shot rhythm,
//! and optionally apply the reference's dominant grade, motion and transition
//! services to the new clips and track. Nothing here edits a project directly:
//! callers commit the returned `Operation`s through the normal controlled edit
//! path.

use crate::style::{StyleCount, StyleProfile, StyleTemplate};
use widevideo_core::color::ColorGrade;
use widevideo_core::motion::Motion;
use widevideo_core::{
    Clip, Frame, FrameRate, Operation, Project, Source, Track, TrackKind, Transition,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Prefix of clip ids created by an auto re-cut (`recut-001`, `recut-002`, ...).
pub const RECUT_CLIP_PREFIX: &str = "recut-";

/// Prefix of transition ids created by an auto re-cut (`recut-tr-001`, ...).
pub const RECUT_TRANSITION_PREFIX: &str = "recut-tr-";

/// Audio-only file extensions that are never used for the video re-cut.
const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "flac", "ogg", "m4a", "aac", "opus", "wma", "aiff", "aif",
];

/// Generator services that are never used as re-cut footage.
const GENERATOR_SERVICES: &[&str] = &[
    "blipflash",
    "color",
    "colour",
    "kdenlivetitle",
    "pango",
    "qtext",
    "qimage",
];

/// The planned result of an automatic re-cut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecutPlan {
    pub operations: Vec<Operation>,
    /// The video track the new clips land on.
    pub track_id: String,
    /// True when a new video track is added by the plan.
    pub new_track: bool,
    pub shots: usize,
    /// Record frames covered by the new clips (always starting at frame 0).
    pub total_frames: i64,
    pub sources_used: usize,
    /// Shot lengths in project frames (the cycling pattern).
    pub pattern_frames: Vec<i64>,
    /// Number of `SetClipGrade` operations appended.
    pub grades: usize,
    /// Number of `SetClipMotion` operations appended.
    pub motions: usize,
    /// Number of `AddTransition` operations appended.
    pub transitions: usize,
    /// Distinct transition services from the reference, in replication order
    /// (most common first).
    pub transition_services: Vec<String>,
    pub warnings: Vec<String>,
}

fn fps_value(rate: FrameRate) -> f64 {
    rate.num as f64 / rate.den.max(1) as f64
}

fn convert_frames(frames: i64, from: FrameRate, to: FrameRate) -> i64 {
    let from_fps = fps_value(from);
    let to_fps = fps_value(to);
    if from_fps <= 0.0 {
        return frames.max(1);
    }
    (((frames as f64) * to_fps / from_fps).round() as i64).max(1)
}

fn is_media_source(source: &Source) -> bool {
    if source.is_title() {
        return false;
    }
    let resource = source.resource.trim();
    if resource.is_empty() || resource.starts_with('<') || resource.starts_with('#') {
        return false;
    }
    if matches!(
        resource.to_ascii_lowercase().as_str(),
        "black" | "white" | "color" | "colour"
    ) {
        return false;
    }
    !GENERATOR_SERVICES.contains(&source.service.as_str())
}

fn is_audio_extension(resource: &str) -> bool {
    let name = resource
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(resource);
    match name.rsplit_once('.') {
        Some((_, ext)) => AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()),
        None => false,
    }
}

fn next_clip_id(used: &mut BTreeSet<String>, next: &mut usize) -> String {
    loop {
        let candidate = format!("{RECUT_CLIP_PREFIX}{:03}", *next);
        *next += 1;
        if !used.contains(&candidate) {
            used.insert(candidate.clone());
            return candidate;
        }
    }
}

fn next_transition_id(used: &mut BTreeSet<String>, next: &mut usize) -> String {
    loop {
        let candidate = format!("{RECUT_TRANSITION_PREFIX}{:03}", *next);
        *next += 1;
        if !used.contains(&candidate) {
            used.insert(candidate.clone());
            return candidate;
        }
    }
}

fn choose_track(
    project: &Project,
    track_filter: Option<&str>,
) -> Result<(String, bool, Track), String> {
    match track_filter {
        Some(id) => {
            let track = project
                .sequence
                .tracks
                .iter()
                .find(|track| track.id == id)
                .ok_or_else(|| format!("unknown track '{id}'"))?;
            if track.kind != TrackKind::Video {
                return Err(format!(
                    "auto re-cut inserts video clips; {id} is not a video track"
                ));
            }
            if track.locked {
                return Err(format!("track {id} is locked"));
            }
            if !track.clips.is_empty() {
                return Err(format!(
                    "track {id} already has clips; auto re-cut needs an empty video track"
                ));
            }
            Ok((track.id.clone(), false, track.clone()))
        }
        None => {
            if let Some(track) = project
                .sequence
                .tracks
                .iter()
                .find(|track| {
                    track.kind == TrackKind::Video && !track.locked && track.clips.is_empty()
                })
            {
                return Ok((track.id.clone(), false, track.clone()));
            }
            let used: BTreeSet<&str> = project
                .sequence
                .tracks
                .iter()
                .map(|track| track.id.as_str())
                .collect();
            let mut number = project
                .sequence
                .tracks
                .iter()
                .filter(|track| track.kind == TrackKind::Video)
                .count()
                + 1;
            let mut id = format!("v{number}");
            while used.contains(id.as_str()) {
                number += 1;
                id = format!("v{number}");
            }
            let track = Track {
                id: id.clone(),
                kind: TrackKind::Video,
                name: format!("Video {number}"),
                muted: false,
                hidden: false,
                locked: false,
                height: 67,
                clips: Vec::new(),
                effects: Vec::new(),
            };
            Ok((id, true, track))
        }
    }
}

fn build_recut(
    project: &Project,
    pattern_frames: &[i64],
    grade: Option<ColorGrade>,
    motion: Option<Motion>,
    transitions: &[StyleCount],
    track_filter: Option<&str>,
) -> Result<RecutPlan, String> {
    if pattern_frames.is_empty() {
        return Err("no shot lengths to re-cut with".to_string());
    }
    let (track_id, new_track, track) = choose_track(project, track_filter)?;

    let mut warnings = Vec::new();
    let mut footage: Vec<(String, String, i64)> = Vec::new();
    for source in &project.bin {
        if !is_media_source(source) {
            continue;
        }
        if is_audio_extension(&source.resource) {
            warnings.push(format!(
                "source '{}' is an audio file and was skipped",
                source.id
            ));
            continue;
        }
        let length = source.length.map(|frame| frame.0).unwrap_or(0);
        if length <= 0 {
            warnings.push(format!(
                "source '{}' has no known length and was skipped",
                source.id
            ));
            continue;
        }
        footage.push((source.id.clone(), source.resource.clone(), length));
    }
    if footage.is_empty() {
        return Err(
            "no video sources with a known length in the bin to re-cut; import footage first"
                .to_string(),
        );
    }

    let mut used: BTreeSet<String> = BTreeSet::new();
    used.insert(project.id.clone());
    used.insert(project.sequence.id.clone());
    used.extend(project.bin.iter().map(|source| source.id.clone()));
    used.extend(project.markers.iter().map(|marker| marker.id.clone()));
    used.extend(project.guides.iter().map(|guide| guide.id.clone()));
    used.extend(
        project
            .sequence
            .transitions
            .iter()
            .map(|transition| transition.id.clone()),
    );
    for track in &project.sequence.tracks {
        used.insert(track.id.clone());
        used.extend(track.effects.iter().map(|effect| effect.id.clone()));
        for clip in &track.clips {
            used.insert(clip.id.clone());
            used.extend(clip.effects.iter().map(|effect| effect.id.clone()));
        }
    }
    let mut next_clip = 1usize;
    let mut next_transition = 1usize;
    let mut operations: Vec<Operation> = Vec::new();
    if new_track {
        operations.push(Operation::AddTrack {
            track: track.clone(),
        });
    }
    let mut cursor = 0i64;
    let mut pattern_index = 0usize;
    let mut shots = 0usize;
    let mut sources_used = 0usize;
    let mut grades = 0usize;
    let mut motions = 0usize;
    for (source_id, _resource, length) in &footage {
        let mut position = 0i64;
        let mut used_source = false;
        while position < *length {
            let wanted = pattern_frames[pattern_index % pattern_frames.len()];
            let chunk = wanted.min(*length - position);
            if chunk <= 0 {
                break;
            }
            let clip_id = next_clip_id(&mut used, &mut next_clip);
            let clip = Clip {
                id: clip_id.clone(),
                source_id: Some(source_id.clone()),
                resource: None,
                start: Frame(cursor),
                duration: Frame(chunk),
                source_in: Frame(position),
                speed: 1.0,
                effects: Vec::new(),
                label: None,
                color: None,
            };
            operations.push(Operation::AddClip {
                track_id: track_id.clone(),
                clip,
            });
            if let Some(grade) = grade {
                operations.push(Operation::SetClipGrade {
                    track_id: track_id.clone(),
                    clip_id: clip_id.clone(),
                    grade,
                });
                grades += 1;
            }
            if let Some(motion) = motion {
                operations.push(Operation::SetClipMotion {
                    track_id: track_id.clone(),
                    clip_id,
                    motion,
                });
                motions += 1;
            }
            cursor += chunk;
            position += chunk;
            pattern_index += 1;
            shots += 1;
            used_source = true;
        }
        if used_source {
            sources_used += 1;
        }
    }

    // Replicate the reference's transition services as track blends on the
    // re-cut track: one transition per distinct service (the model is
    // track-level, so repeated counts collapse to a single blend), from the
    // video track immediately below the re-cut track in track order, or from
    // the background when there is none.
    let mut transition_services: Vec<String> = Vec::new();
    for entry in transitions {
        let service = entry.service.trim();
        if service.is_empty() || transition_services.iter().any(|known| known == service) {
            continue;
        }
        transition_services.push(service.to_string());
    }
    let mut transition_count = 0usize;
    if !transition_services.is_empty() && shots > 0 {
        let lower_video = {
            let position = project
                .sequence
                .tracks
                .iter()
                .position(|track| track.id == track_id);
            let before = match position {
                Some(position) => project.sequence.tracks[..position].iter().rev(),
                // A new track is appended after every existing track.
                None => project.sequence.tracks.iter().rev(),
            };
            before
                .filter(|track| track.kind == TrackKind::Video)
                .map(|track| track.id.clone())
                .next()
        };
        if lower_video.is_none() {
            warnings.push(format!(
                "transition(s) {} on {track_id} blend over background: no video track below {track_id}",
                transition_services.join(", ")
            ));
        }
        for service in &transition_services {
            let id = next_transition_id(&mut used, &mut next_transition);
            operations.push(Operation::AddTransition {
                transition: Transition {
                    id,
                    service: service.clone(),
                    from_track: lower_video.clone(),
                    to_track: track_id.clone(),
                    params: BTreeMap::new(),
                    disabled: false,
                },
            });
            transition_count += 1;
        }
    }

    Ok(RecutPlan {
        operations,
        track_id,
        new_track,
        shots,
        total_frames: cursor,
        sources_used,
        pattern_frames: pattern_frames.to_vec(),
        grades,
        motions,
        transitions: transition_count,
        transition_services: if transition_count > 0 {
            transition_services
        } else {
            Vec::new()
        },
        warnings,
    })
}

/// Plan an automatic re-cut to the pacing measured in `profile`. Shot lengths
/// come from the profile's `shot_durations` (scaled to the project frame rate
/// and cycled), or its average shot length when no individual shot lengths
/// were recorded; the reference must have at least one shot. When `with_look`
/// is true the profile's dominant non-neutral grade and motion are applied to
/// every new clip.
pub fn recut_operations_from_profile(
    project: &Project,
    profile: &StyleProfile,
    track_filter: Option<&str>,
    with_look: bool,
) -> Result<RecutPlan, String> {
    let raw: Vec<i64> = if !profile.shot_durations.is_empty() {
        profile.shot_durations.clone()
    } else if profile.shots > 0 && profile.average_shot_frames > 0.0 {
        vec![profile.average_shot_frames.round().max(1.0) as i64]
    } else {
        return Err("the reference has no shots to copy pacing from".to_string());
    };
    let target = project.profile.frame_rate;
    let pattern: Vec<i64> = raw
        .into_iter()
        .map(|frames| convert_frames(frames, profile.frame_rate, target))
        .collect();
    let grade = if with_look {
        profile.dominant_grade.filter(|grade| !grade.is_neutral())
    } else {
        None
    };
    let motion = if with_look {
        profile.dominant_motion.filter(|motion| !motion.is_neutral())
    } else {
        None
    };
    // `with_look` false means a plain re-cut: clips and pacing only, no grade,
    // motion or transition replication.
    let transitions: &[StyleCount] = if with_look {
        &profile.transitions
    } else {
        &[]
    };
    build_recut(project, &pattern, grade, motion, transitions, track_filter)
}

/// Plan an automatic re-cut to a style template's pacing: every clip gets the
/// template's average shot length (seconds converted to project frames, with
/// the rhythm tag as a fallback when the average is missing), and when
/// `with_look` is true the template's grade and motion are applied to every
/// new clip.
pub fn recut_operations_from_template(
    project: &Project,
    template: &StyleTemplate,
    track_filter: Option<&str>,
    with_look: bool,
) -> Result<RecutPlan, String> {
    let fps = fps_value(project.profile.frame_rate).max(1.0);
    let seconds = template.average_shot_seconds.filter(|s| *s > 0.0).or_else(|| {
        match template.rhythm.as_deref() {
            Some("fast") => Some(1.0),
            Some("medium") => Some(2.0),
            Some("slow") => Some(4.0),
            _ => None,
        }
    });
    let seconds = seconds.ok_or_else(|| {
        format!("template '{}' has no pacing to re-cut to", template.name)
    })?;
    let frames = ((seconds * fps).round() as i64).max(1);
    let grade = if with_look {
        template.grade.filter(|grade| !grade.is_neutral())
    } else {
        None
    };
    let motion = if with_look {
        template.motion.filter(|motion| !motion.is_neutral())
    } else {
        None
    };
    let transitions: &[StyleCount] = if with_look {
        &template.transitions
    } else {
        &[]
    };
    build_recut(project, &[frames], grade, motion, transitions, track_filter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::{lookup_motion_preset, lookup_preset, Profile, Sequence, Source};
    use crate::style::{analyze_style, lookup_template};

    fn media_source(id: &str, resource: &str, length: i64) -> Source {
        Source {
            id: id.into(),
            service: "avformat-novalidate".into(),
            resource: resource.into(),
            length: Some(Frame(length)),
            caption: Some(id.into()),
            hash: None,
            extra: Default::default(),
            title: None,
        }
    }

    fn project(bin: Vec<Source>, tracks: Vec<Track>) -> Project {
        Project {
            id: "recut-test".into(),
            name: "Recut Test".into(),
            profile: Profile::hd_1080p25(),
            revision: 0,
            zone: None,
            settings: Default::default(),
            bin,
            sequence: Sequence {
                id: "seq".into(),
                tracks,
                transitions: Vec::new(),
            },
            markers: Vec::new(),
            marker_categories: Vec::new(),
            guides: Vec::new(),
            track_mix: Default::default(),
        }
    }

    fn video_track(id: &str, clips: Vec<Clip>) -> Track {
        Track {
            id: id.into(),
            kind: TrackKind::Video,
            name: id.to_uppercase(),
            muted: false,
            hidden: false,
            locked: false,
            height: 67,
            clips,
            effects: Vec::new(),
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

    #[test]
    fn recut_lays_footage_end_to_end_at_reference_pacing() {
        // Reference at 30 fps with 0.5 s and 1 s shots; target is 25 fps, so
        // the pattern scales to 12 and 25 frames.
        let mut reference = project(
            vec![media_source("r1", "ref.mp4", 200)],
            vec![video_track(
                "v1",
                vec![
                    clip("a", "r1", 0, 15),
                    clip("b", "r1", 15, 30),
                    clip("c", "r1", 45, 15),
                ],
            )],
        );
        reference.profile.frame_rate = FrameRate::new(30, 1).unwrap();
        reference.bin[0].length = Some(Frame(200));
        let grade = lookup_preset("warm").unwrap().grade;
        let motion = lookup_motion_preset("zoom-in").unwrap().motion;
        let mut reference_clip = clip("a", "r1", 0, 15);
        reference_clip.effects.push(grade.effect());
        reference_clip.effects.push(motion.effect());
        reference.sequence.tracks[0].clips[0] = reference_clip;
        let profile = analyze_style(&reference);
        assert_eq!(profile.shot_durations, vec![15, 30, 15]);

        let target = project(
            vec![
                media_source("s1", "C:/media/a.mp4", 30),
                media_source("s2", "C:/media/b.mov", 25),
                // Generators, titles and audio files are skipped.
                Source {
                    id: "gen".into(),
                    service: "blipflash".into(),
                    resource: "<producer>".into(),
                    length: Some(Frame(100)),
                    caption: None,
                    hash: None,
                    extra: Default::default(),
                    title: None,
                },
                media_source("music", "C:/media/track.mp3", 500),
            ],
            vec![],
        );
        let plan = recut_operations_from_profile(&target, &profile, None, true).unwrap();
        assert_eq!(plan.pattern_frames, vec![13, 25, 13]);
        assert!(plan.new_track);
        assert_eq!(plan.track_id, "v1");
        assert_eq!(plan.sources_used, 2);
        // The 13/25/13 pattern cycles across sources and each shot is capped
        // by the source's remaining frames: source 1 (30 frames) gets 13 + 17
        // and source 2 (25 frames) gets 13 (pattern[2]) + 12.
        assert_eq!(plan.shots, 4);
        assert_eq!(plan.total_frames, 55);
        assert_eq!(plan.grades, 4);
        assert_eq!(plan.motions, 4);
        assert_eq!(plan.warnings, vec!["source 'music' is an audio file and was skipped"]);

        let adds: Vec<&Clip> = plan
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddClip { clip, .. } => Some(clip),
                _ => None,
            })
            .collect();
        let layout: Vec<(&str, &str, i64, i64, i64)> = adds
            .iter()
            .map(|clip| {
                (
                    clip.id.as_str(),
                    clip.source_id.as_deref().unwrap(),
                    clip.start.0,
                    clip.duration.0,
                    clip.source_in.0,
                )
            })
            .collect();
        assert_eq!(
            layout,
            vec![
                ("recut-001", "s1", 0, 13, 0),
                ("recut-002", "s1", 13, 17, 13),
                ("recut-003", "s2", 30, 13, 0),
                ("recut-004", "s2", 43, 12, 13),
            ]
        );
        // Every SetClipGrade/SetClipMotion targets its own new clip.
        let decorated: Vec<(&str, &str, &str)> = plan
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::SetClipGrade { clip_id, .. } => Some(("grade", clip_id.as_str(), "")),
                Operation::SetClipMotion { clip_id, .. } => Some(("motion", clip_id.as_str(), "")),
                _ => None,
            })
            .collect();
        assert_eq!(decorated.len(), 8);
        assert_eq!(decorated[0], ("grade", "recut-001", ""));
        assert_eq!(decorated[1], ("motion", "recut-001", ""));
        assert_eq!(decorated[6], ("grade", "recut-004", ""));
        assert_eq!(decorated[7], ("motion", "recut-004", ""));
    }

    #[test]
    fn recut_reuses_an_empty_track_skips_colliding_ids_and_refuses_bad_targets() {
        let template = lookup_template("social-fast").unwrap();
        let existing_clip = clip("recut-001", "s1", 0, 5);
        let mut bin = vec![media_source("s1", "C:/media/a.mp4", 20)];
        bin.push(media_source("s2", "C:/media/b.mp4", 0));
        let base = project(
            bin.clone(),
            vec![
                video_track("v1", vec![existing_clip]),
                video_track("v2", vec![]),
            ],
        );
        // v2 is the first empty video track; the pattern is 0.8 s = 20 frames.
        // Clip id recut-001 is taken on v1, so the new clip gets recut-002.
        let plan = recut_operations_from_template(&base, &template, None, true).unwrap();
        assert_eq!(plan.track_id, "v2");
        assert!(!plan.new_track);
        assert_eq!(plan.pattern_frames, vec![20]);
        assert_eq!(plan.shots, 1, "20 frames = one 0.8 s shot");
        assert_eq!(plan.total_frames, 20);
        assert!(plan
            .warnings
            .contains(&"source 's2' has no known length and was skipped".to_string()));
        let first = plan
            .operations
            .iter()
            .find_map(|op| match op {
                Operation::AddClip { clip, .. } => Some(clip.id.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(first, "recut-002");

        // A locked or audio track and a track with clips are refused.
        let err = recut_operations_from_template(&base, &template, Some("a1"), false)
            .unwrap_err();
        assert!(err.contains("unknown track 'a1'"), "{err}");
        let mut with_audio = base.clone();
        let mut audio = video_track("a1", vec![]);
        audio.kind = TrackKind::Audio;
        with_audio.sequence.tracks.push(audio);
        let err = recut_operations_from_template(&with_audio, &template, Some("a1"), false)
            .unwrap_err();
        assert!(err.contains("not a video track"), "{err}");
        let err = recut_operations_from_template(&base, &template, Some("v1"), false)
            .unwrap_err();
        assert!(err.contains("already has clips"), "{err}");
        let mut locked = base.clone();
        locked.sequence.tracks[1].locked = true;
        let err = recut_operations_from_template(&locked, &template, Some("v2"), false)
            .unwrap_err();
        assert!(err.contains("locked"), "{err}");

        // No usable footage: empty bin, or only generators/titles.
        let empty = project(vec![], vec![]);
        let err = recut_operations_from_template(&empty, &template, None, false).unwrap_err();
        assert!(err.contains("no video sources"), "{err}");
        let only_gen = project(
            vec![media_source("music", "C:/media/track.wav", 50)],
            vec![],
        );
        let err = recut_operations_from_template(&only_gen, &template, None, false).unwrap_err();
        assert!(err.contains("no video sources"), "{err}");

        // Without look, no grade/motion operations are emitted.
        let plain = recut_operations_from_template(&base, &template, Some("v2"), false).unwrap();
        assert_eq!(plain.grades, 0);
        assert_eq!(plain.motions, 0);
        assert!(!plain
            .operations
            .iter()
            .any(|op| matches!(op, Operation::SetClipGrade { .. } | Operation::SetClipMotion { .. })));

        // A reference with no shots has no pacing to copy.
        let profile = analyze_style(&project(vec![], vec![video_track("v1", vec![])]));
        assert_eq!(profile.shots, 0);
        let err = recut_operations_from_profile(&base, &profile, None, true).unwrap_err();
        assert!(err.contains("no shots"), "{err}");
    }

    #[test]
    fn recut_replicates_reference_transitions_as_track_blends() {
        use crate::style::{template_from_profile, StyleCount};
        use widevideo_core::Transition;

        // Reference: two luma blends between v1 and v2 and one mix transition.
        let mut reference = project(
            vec![media_source("r1", "ref.mp4", 200)],
            vec![
                video_track("v1", vec![clip("a", "r1", 0, 25), clip("b", "r1", 25, 25)]),
                video_track("v2", vec![clip("c", "r1", 0, 10)]),
            ],
        );
        for (id, service, from, to) in [
            ("t1", "luma", Some("v1"), "v2"),
            ("t2", "luma", Some("v1"), "v2"),
            ("t3", "mix", None, "v1"),
        ] {
            reference.sequence.transitions.push(Transition {
                id: id.into(),
                service: service.into(),
                from_track: from.map(str::to_string),
                to_track: to.into(),
                params: BTreeMap::new(),
                disabled: false,
            });
        }
        let profile = analyze_style(&reference);
        assert_eq!(
            profile.transitions,
            vec![
                StyleCount {
                    service: "luma".into(),
                    count: 2
                },
                StyleCount {
                    service: "mix".into(),
                    count: 1
                },
            ]
        );
        // Derived templates carry the reference's transitions; built-ins do not.
        let template = template_from_profile(&profile);
        assert_eq!(template.transitions, profile.transitions);
        assert!(lookup_template("social-fast").unwrap().transitions.is_empty());

        // Target: v1 holds a clip and v2 is empty, so the re-cut lands on v2
        // and blends from v1. `recut-tr-001` is taken and must be skipped.
        let mut target = project(
            vec![media_source("m1", "C:/media/a.mp4", 40)],
            vec![
                video_track("v1", vec![clip("old", "m1", 0, 10)]),
                video_track("v2", vec![]),
            ],
        );
        target.sequence.transitions.push(Transition {
            id: "recut-tr-001".into(),
            service: "qtblend".into(),
            from_track: Some("v1".into()),
            to_track: "v2".into(),
            params: BTreeMap::new(),
            disabled: false,
        });
        let plan = recut_operations_from_profile(&target, &profile, Some("v2"), true).unwrap();
        assert_eq!(plan.shots, 2, "25 + 15 frames");
        assert_eq!(plan.transitions, 2);
        assert_eq!(
            plan.transition_services,
            vec!["luma".to_string(), "mix".to_string()]
        );
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
        let adds: Vec<&Transition> = plan
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddTransition { transition } => Some(transition),
                _ => None,
            })
            .collect();
        assert_eq!(adds.len(), 2);
        assert_eq!(adds[0].id, "recut-tr-002");
        assert_eq!(adds[0].service, "luma");
        assert_eq!(adds[0].from_track.as_deref(), Some("v1"));
        assert_eq!(adds[0].to_track, "v2");
        assert!(adds[0].params.is_empty());
        assert_eq!(adds[1].id, "recut-tr-003");
        assert_eq!(adds[1].service, "mix");
        assert_eq!(adds[1].from_track.as_deref(), Some("v1"));
        assert_eq!(adds[1].to_track, "v2");
        // Transitions come after every clip operation so the track exists.
        let last_clip_op = plan
            .operations
            .iter()
            .rposition(|op| matches!(op, Operation::AddClip { .. }))
            .unwrap();
        let first_transition_op = plan
            .operations
            .iter()
            .position(|op| matches!(op, Operation::AddTransition { .. }))
            .unwrap();
        assert!(last_clip_op < first_transition_op);

        // Without the look (plain re-cut), transitions are not replicated.
        let plain = recut_operations_from_template(&target, &template, Some("v2"), false).unwrap();
        assert_eq!(plain.transitions, 0);
        assert!(plain.transition_services.is_empty());
        assert!(!plain
            .operations
            .iter()
            .any(|op| matches!(op, Operation::AddTransition { .. })));

        // A new track at the bottom of a clip-less project has no lower video
        // track, so the blends come from the background and warn.
        let bare = project(vec![media_source("m1", "C:/media/a.mp4", 30)], vec![]);
        let plan = recut_operations_from_template(&bare, &template, None, true).unwrap();
        assert!(plan.new_track);
        assert_eq!(plan.transitions, 2);
        let first = plan
            .operations
            .iter()
            .find_map(|op| match op {
                Operation::AddTransition { transition } => Some(transition),
                _ => None,
            })
            .unwrap();
        assert!(first.from_track.is_none());
        assert_eq!(first.to_track, "v1");
        assert_eq!(plan.warnings.len(), 1);
        assert!(
            plan.warnings[0].contains("luma, mix") && plan.warnings[0].contains("no video track below"),
            "{:?}",
            plan.warnings
        );
    }
}
