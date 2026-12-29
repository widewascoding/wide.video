//! Reference-timeline style analysis for "copy the edit style of a reference
//! video". `analyze_style` is read-only: it turns any project timeline (a
//! session, a saved `.kdenlive`, or a reference session) into a deterministic
//! `StyleProfile` describing pacing, shot lengths, cuts, transitions, speed
//! changes, colour grades, LUTs, motion, titles/captions (timing, dominant
//! colour and font size, sample strings) and audio mix density. Title clips
//! are reported as text but never counted as shots or allowed to pick the
//! primary footage track. Nothing in this module edits a project directly.

use widevideo_core::color::{ColorGrade, COLOR_GRADE_EFFECT_ID, LUT_EFFECT_ID, LUT_FILE_PARAM};
use widevideo_core::motion::MOTION_EFFECT_ID;
use widevideo_core::{Clip, Effect, FrameRate, Motion, ParamValue, Project, Source, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One counted service (transition, effect) in a style profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleCount {
    pub service: String,
    pub count: usize,
}

/// Maximum number of distinct title/caption strings carried as samples.
pub const MAX_TEXT_SAMPLES: usize = 8;

/// Text style of a reference timeline: how much on-screen text there is
/// (titles and SRT-style captions), when it appears, its most common look
/// (`#rrggbb` colour and font size) and a few sample strings. Measured from
/// editable `Title` sources on title clips; opaque `kdenlivetitle` bin sources
/// still count as title clips but carry no editable text/colour/font metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TextAnalysis {
    /// Title clips including captions (a caption is a title clip too).
    pub title_clips: usize,
    pub caption_clips: usize,
    /// Total time in seconds with at least one title clip on screen;
    /// overlapping title clips are counted once.
    pub title_seconds: f64,
    /// Total time in seconds with at least one caption clip on screen;
    /// overlapping captions are counted once.
    pub caption_seconds: f64,
    /// Earliest title clip start frame and latest title clip end frame.
    pub first_frame: Option<i64>,
    pub last_frame: Option<i64>,
    /// Most common title colour (`#rrggbb`) across editable titles; ties
    /// keep the first in timeline order.
    pub dominant_color: Option<String>,
    /// Distinct title colours in sorted order.
    pub colors: Vec<String>,
    /// Most common title font size across editable titles.
    pub dominant_font_size: Option<u32>,
    /// Distinct title font sizes in ascending order.
    pub font_sizes: Vec<u32>,
    /// Distinct non-empty title strings in timeline order (at most
    /// [`MAX_TEXT_SAMPLES`]); never the full transcript.
    pub samples: Vec<String>,
}

/// Total frames covered by the union of half-open `[start, end)` intervals:
/// overlapping or touching intervals count once and empty intervals are ignored.
fn union_frames(intervals: &mut Vec<(i64, i64)>) -> i64 {
    intervals.retain(|(start, end)| end > start);
    intervals.sort_unstable();
    let mut total = 0i64;
    let mut current: Option<(i64, i64)> = None;
    for (start, end) in intervals.iter().copied() {
        match current {
            Some((cur_start, cur_end)) if start <= cur_end => {
                current = Some((cur_start, cur_end.max(end)));
            }
            Some((cur_start, cur_end)) => {
                total += cur_end - cur_start;
                current = Some((start, end));
            }
            None => current = Some((start, end)),
        }
    }
    if let Some((cur_start, cur_end)) = current {
        total += cur_end - cur_start;
    }
    total
}

fn resource_names_title(clip: &Clip) -> bool {
    clip.resource
        .as_deref()
        .is_some_and(|resource| resource.contains("kdenlivetitle"))
}

/// The bin source behind a title clip: a `kdenlivetitle` generator source
/// (editable `Title` or opaque) or a clip resource naming `kdenlivetitle`.
fn title_source<'a>(project: &'a Project, clip: &Clip) -> Option<&'a Source> {
    let source = clip
        .source_id
        .as_deref()
        .and_then(|id| project.bin.iter().find(|source| source.id == id))?;
    if source.service == widevideo_core::MLT_TITLE_SERVICE || resource_names_title(clip) {
        Some(source)
    } else {
        None
    }
}

/// Whether a video clip is a title/caption clip. A bare generator clip whose
/// resource names `kdenlivetitle` but which has no bin source still counts
/// (as an opaque title without text metadata).
fn is_title_clip(project: &Project, clip: &Clip) -> bool {
    title_source(project, clip).is_some() || resource_names_title(clip)
}

/// A measured edit style. All frame counts are in the project's own frame
/// rate; seconds are derived through the exact rational rate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StyleProfile {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub duration_frames: i64,
    pub duration_seconds: f64,
    pub video_tracks: usize,
    pub audio_tracks: usize,
    /// The video track whose shot lengths were measured (most clips, ties to
    /// the first track).
    pub primary_video_track: Option<String>,
    pub clip_count: usize,
    /// Largest number of video clips overlapping at one frame.
    pub peak_video_clips: usize,
    pub shots: usize,
    /// Record frames where a new shot starts on the primary video track
    /// (excludes the first shot).
    pub cuts: Vec<i64>,
    pub cuts_per_minute: f64,
    pub shot_durations: Vec<i64>,
    pub average_shot_frames: f64,
    pub median_shot_frames: f64,
    pub min_shot_frames: i64,
    pub max_shot_frames: i64,
    /// `fast` (average shot under 1.5 s), `medium` (under 4 s) or `slow`.
    pub rhythm: String,
    pub speed_changes: usize,
    pub min_speed: f64,
    pub max_speed: f64,
    pub transitions: Vec<StyleCount>,
    pub effects: Vec<StyleCount>,
    pub graded_clips: usize,
    /// The most common lift/gamma/gain grade across graded video clips
    /// (ties keep the first one encountered in track/clip order).
    pub dominant_grade: Option<ColorGrade>,
    pub lut_clips: usize,
    /// File names of the LUTs used, in sorted order.
    pub luts: Vec<String>,
    pub motion_clips: usize,
    /// The most common zoom/position transform across moved video clips.
    pub dominant_motion: Option<Motion>,
    pub title_clips: usize,
    pub caption_clips: usize,
    pub markers: usize,
    /// Audio tracks with a non-neutral mixer entry.
    pub mixed_audio_tracks: usize,
    /// Text style: title/caption timing, dominant colour and font size and
    /// sample strings.
    #[serde(default)]
    pub text: TextAnalysis,
    /// Short human-readable style tags, e.g. `["fast-cut", "graded", "luts"]`.
    pub tags: Vec<String>,
    pub summary: String,
}

fn count_by_service<I: IntoIterator<Item = String>>(services: I) -> Vec<StyleCount> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for service in services {
        *counts.entry(service).or_insert(0) += 1;
    }
    let mut out: Vec<StyleCount> = counts
        .into_iter()
        .map(|(service, count)| StyleCount { service, count })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.service.cmp(&b.service)));
    out
}

/// True when `effect` is the base effect (`grade-lgg`, `motion-qtblend`,
/// `grade-lut`) or one of its uniquely-suffixed per-clip copies.
fn is_effect_kind(effect: &Effect, base_id: &str) -> bool {
    effect.id == base_id || effect.id.starts_with(&format!("{base_id}-"))
}

fn has_effect(effects: &[Effect], id: &str) -> bool {
    effects
        .iter()
        .any(|effect| is_effect_kind(effect, id))
}

fn lut_file_name(effect: &Effect) -> Option<String> {
    effect.params.get(LUT_FILE_PARAM).and_then(|value| match value {
        ParamValue::Text(path) if !path.trim().is_empty() => {
            let name = std::path::Path::new(path.trim())
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(path.trim());
            Some(name.to_string())
        }
        _ => None,
    })
}

fn round(value: f64, places: i32) -> f64 {
    let factor = 10f64.powi(places);
    (value * factor).round() / factor
}

/// Measure the edit style of `project`.
pub fn analyze_style(project: &Project) -> StyleProfile {
    let profile = &project.profile;
    let fps = profile.frame_rate.num as f64 / profile.frame_rate.den.max(1) as f64;

    let mut video_tracks = 0usize;
    let mut audio_tracks = 0usize;
    let mut primary: Option<(usize, usize)> = None; // (clip count, track index)
    for (index, track) in project.sequence.tracks.iter().enumerate() {
        match track.kind {
            TrackKind::Video => {
                video_tracks += 1;
                let count = track.clips.iter().filter(|clip| !is_title_clip(project, clip)).count();
                if count > 0 {
                    match primary {
                        Some((best, _)) if best >= count => {}
                        _ => primary = Some((count, index)),
                    }
                }
            }
            TrackKind::Audio => audio_tracks += 1,
        }
    }

    let mut duration_frames: i64 = 0;
    let mut clip_count = 0usize;
    let mut speed_changes = 0usize;
    let mut min_speed = f64::INFINITY;
    let mut max_speed = 0.0f64;
    let mut effect_services: Vec<String> = Vec::new();
    let mut graded_clips = 0usize;
    let mut lut_clips = 0usize;
    let mut luts: Vec<String> = Vec::new();
    let mut motion_clips = 0usize;
    let mut title_clips = 0usize;
    let mut caption_clips = 0usize;
    let mut title_intervals: Vec<(i64, i64)> = Vec::new();
    let mut caption_intervals: Vec<(i64, i64)> = Vec::new();
    let mut text_first_frame: Option<i64> = None;
    let mut text_last_frame: Option<i64> = None;
    // (start, track index, clip id, sample text, colour, font size)
    let mut text_entries: Vec<(i64, usize, String, Option<String>, Option<String>, Option<u32>)> =
        Vec::new();
    let mut grades: Vec<ColorGrade> = Vec::new();
    let mut motions: Vec<Motion> = Vec::new();

    for (track_index, track) in project.sequence.tracks.iter().enumerate() {
        for effect in &track.effects {
            effect_services.push(effect.service.clone());
        }
        for clip in &track.clips {
            duration_frames = duration_frames.max(clip.end().get());
            for effect in &clip.effects {
                effect_services.push(effect.service.clone());
            }
            if track.kind == TrackKind::Video {
                clip_count += 1;
                if has_effect(&clip.effects, COLOR_GRADE_EFFECT_ID) {
                    graded_clips += 1;
                    for effect in &clip.effects {
                        if is_effect_kind(effect, COLOR_GRADE_EFFECT_ID) {
                            if let Some(grade) = ColorGrade::from_effect(effect) {
                                if !grade.is_neutral() {
                                    grades.push(grade);
                                }
                            }
                        }
                    }
                }
                if has_effect(&clip.effects, LUT_EFFECT_ID) {
                    lut_clips += 1;
                    for effect in &clip.effects {
                        if is_effect_kind(effect, LUT_EFFECT_ID) {
                            if let Some(name) = lut_file_name(effect) {
                                if !luts.contains(&name) {
                                    luts.push(name);
                                }
                            }
                        }
                    }
                }
                if has_effect(&clip.effects, MOTION_EFFECT_ID) {
                    motion_clips += 1;
                    for effect in &clip.effects {
                        if is_effect_kind(effect, MOTION_EFFECT_ID) {
                            if let Some(motion) = Motion::from_effect(effect) {
                                if !motion.is_neutral() {
                                    motions.push(motion);
                                }
                            }
                        }
                    }
                }
                // Title sources are generators (`kdenlivetitle`) with no
                // media file; captions imported from SRT use `caption-*` ids.
                if is_title_clip(project, clip) {
                    title_clips += 1;
                    let interval = (clip.start.get(), clip.end().get().max(clip.start.get()));
                    title_intervals.push(interval);
                    text_first_frame = Some(
                        text_first_frame
                            .map(|frame| frame.min(clip.start.get()))
                            .unwrap_or(clip.start.get()),
                    );
                    text_last_frame = Some(
                        text_last_frame
                            .map(|frame| frame.max(clip.end().get()))
                            .unwrap_or(clip.end().get()),
                    );
                    let caption = clip.id.starts_with("caption")
                        || clip
                            .source_id
                            .as_deref()
                            .is_some_and(|id| id.starts_with("caption"));
                    if caption {
                        caption_clips += 1;
                        caption_intervals.push(interval);
                    }
                    let mut sample = None;
                    let mut color = None;
                    let mut font_size = None;
                    if let Some(title) = title_source(project, clip).and_then(|source| source.title.as_ref()) {
                        let text = title.text.trim();
                        if !text.is_empty() {
                            sample = Some(text.to_string());
                        }
                        let raw_color = title.color.trim();
                        if !raw_color.is_empty() {
                            color = Some(
                                widevideo_core::normalize_hex_color(raw_color)
                                    .unwrap_or_else(|| raw_color.to_string()),
                            );
                        }
                        font_size = Some(title.font_size);
                    }
                    text_entries.push((
                        clip.start.get(),
                        track_index,
                        clip.id.clone(),
                        sample,
                        color,
                        font_size,
                    ));
                }
            }
            if (clip.speed - 1.0).abs() > 1e-9 {
                speed_changes += 1;
                min_speed = min_speed.min(clip.speed);
                max_speed = max_speed.max(clip.speed);
            }
        }
    }
    if speed_changes == 0 {
        min_speed = 1.0;
        max_speed = 1.0;
    }

    // Shot lengths and cuts on the primary video track.
    let mut shot_durations: Vec<i64> = Vec::new();
    let mut cuts: Vec<i64> = Vec::new();
    let primary_track = primary.map(|(_, index)| index);
    if let Some(index) = primary_track {
        let mut clips: Vec<&Clip> = project.sequence.tracks[index].clips.iter().filter(|clip| !is_title_clip(project, clip)).collect();
        clips.sort_by_key(|clip| (clip.start.get(), clip.id.clone()));
        for (i, clip) in clips.iter().enumerate() {
            shot_durations.push(clip.duration.get().max(0));
            if i > 0 {
                cuts.push(clip.start.get());
            }
        }
    }
    let shots = shot_durations.len();
    let duration_seconds = duration_frames as f64 / fps;
    let cuts_per_minute = if duration_seconds > 0.0 {
        round(cuts.len() as f64 * 60.0 / duration_seconds, 2)
    } else {
        0.0
    };
    let (average_shot_frames, median_shot_frames, min_shot_frames, max_shot_frames) = if shots > 0 {
        let total: i64 = shot_durations.iter().sum();
        let average = total as f64 / shots as f64;
        let mut sorted = shot_durations.clone();
        sorted.sort_unstable();
        let median = if sorted.len() % 2 == 1 {
            sorted[sorted.len() / 2] as f64
        } else {
            (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) as f64 / 2.0
        };
        (
            round(average, 2),
            round(median, 2),
            sorted[0],
            *sorted.last().unwrap_or(&0),
        )
    } else {
        (0.0, 0.0, 0, 0)
    };
    let average_shot_seconds = if fps > 0.0 {
        average_shot_frames / fps
    } else {
        0.0
    };
    let rhythm = if shots == 0 {
        "empty"
    } else if average_shot_seconds < 1.5 {
        "fast"
    } else if average_shot_seconds < 4.0 {
        "medium"
    } else {
        "slow"
    };

    // Peak number of overlapping video clips (sweep over clip edges).
    let mut edges: Vec<(i64, i32)> = Vec::new();
    for track in &project.sequence.tracks {
        if track.kind != TrackKind::Video {
            continue;
        }
        for clip in &track.clips {
            if clip.duration.get() > 0 {
                edges.push((clip.start.get(), 1));
                edges.push((clip.end().get(), -1));
            }
        }
    }
    // Ends sort before starts at the same frame so touching clips do not count
    // as overlapping.
    edges.sort_by_key(|&(frame, delta)| (frame, delta));
    let mut current = 0i32;
    let mut peak_video_clips = 0usize;
    for (_, delta) in edges {
        current += delta;
        peak_video_clips = peak_video_clips.max(current.max(0) as usize);
    }

    let transitions = count_by_service(
        project
            .sequence
            .transitions
            .iter()
            .map(|transition| transition.service.clone()),
    );
    let effects = count_by_service(effect_services.into_iter());

    let mixed_audio_tracks = project
        .track_mix
        .values()
        .filter(|mix| mix.gain_db.abs() > 1e-9 || mix.pan.abs() > 1e-9)
        .count();

    luts.sort();
    text_entries.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    let mut title_colors: Vec<String> = Vec::new();
    let mut title_font_sizes: Vec<u32> = Vec::new();
    let mut text_samples: Vec<String> = Vec::new();
    for (_, _, _, sample, color, font_size) in &text_entries {
        if let Some(color) = color {
            title_colors.push(color.clone());
        }
        if let Some(size) = font_size {
            title_font_sizes.push(*size);
        }
        if let Some(sample) = sample {
            if !text_samples.iter().any(|known| known == sample)
                && text_samples.len() < MAX_TEXT_SAMPLES
            {
                text_samples.push(sample.clone());
            }
        }
    }
    let text_dominant_color = dominant(title_colors.clone());
    let text_dominant_font_size = dominant(title_font_sizes.clone());
    title_colors.sort();
    title_colors.dedup();
    title_font_sizes.sort_unstable();
    title_font_sizes.dedup();
    let title_seconds = if fps > 0.0 {
        round(union_frames(&mut title_intervals) as f64 / fps, 3)
    } else {
        0.0
    };
    let caption_seconds = if fps > 0.0 {
        round(union_frames(&mut caption_intervals) as f64 / fps, 3)
    } else {
        0.0
    };
    let text = TextAnalysis {
        title_clips,
        caption_clips,
        title_seconds,
        caption_seconds,
        first_frame: text_first_frame,
        last_frame: text_last_frame,
        dominant_color: text_dominant_color,
        colors: title_colors,
        dominant_font_size: text_dominant_font_size,
        font_sizes: title_font_sizes,
        samples: text_samples,
    };
    let mut tags: Vec<String> = Vec::new();
    if shots > 0 {
        tags.push(format!("{rhythm}-cut"));
    }
    if !transitions.is_empty() {
        tags.push("transitions".to_string());
    }
    if speed_changes > 0 {
        tags.push("speed-changes".to_string());
    }
    if graded_clips > 0 {
        tags.push("graded".to_string());
    }
    if lut_clips > 0 {
        tags.push("luts".to_string());
    }
    if motion_clips > 0 {
        tags.push("motion".to_string());
    }
    if title_clips > 0 {
        tags.push("titles".to_string());
    }
    if caption_clips > 0 {
        tags.push("captions".to_string());
    }
    if mixed_audio_tracks > 0 {
        tags.push("audio-mix".to_string());
    }

    let summary = if shots == 0 {
        format!(
            "{} - empty timeline ({:.2}s, {:.0} fps)",
            project.name, duration_seconds, fps
        )
    } else {
        format!(
            "{} - {} shot(s), {:.2}s, avg {:.2}s, {} cuts/min, {} ({} transition(s), {} effect(s), {} graded, {} LUT, {} motion, {} title(s))",
            project.name,
            shots,
            duration_seconds,
            average_shot_seconds,
            cuts_per_minute,
            rhythm,
            transitions.iter().map(|t| t.count).sum::<usize>(),
            effects.iter().map(|e| e.count).sum::<usize>(),
            graded_clips,
            lut_clips,
            motion_clips,
            title_clips
        )
    };

    StyleProfile {
        name: project.name.clone(),
        width: profile.width,
        height: profile.height,
        frame_rate: profile.frame_rate,
        duration_frames,
        duration_seconds: round(duration_seconds, 3),
        video_tracks,
        audio_tracks,
        primary_video_track: primary_track.map(|index| project.sequence.tracks[index].id.clone()),
        clip_count,
        peak_video_clips,
        shots,
        cuts,
        cuts_per_minute,
        shot_durations,
        average_shot_frames,
        median_shot_frames,
        min_shot_frames,
        max_shot_frames,
        rhythm: rhythm.to_string(),
        speed_changes,
        min_speed,
        max_speed,
        transitions,
        effects,
        graded_clips,
        dominant_grade: dominant(grades),
        lut_clips,
        luts,
        motion_clips,
        dominant_motion: dominant(motions),
        title_clips,
        caption_clips,
        markers: project.markers.len(),
        mixed_audio_tracks,
        text,
        tags,
        summary,
    }
}

/// Most frequent value among `items`; a tie keeps the first one encountered.
fn dominant<T: PartialEq>(items: Vec<T>) -> Option<T> {
    let mut seen: Vec<(T, usize)> = Vec::new();
    for item in items {
        match seen.iter_mut().find(|(value, _)| *value == item) {
            Some((_, count)) => *count += 1,
            None => seen.push((item, 1)),
        }
    }
    let mut best: Option<(T, usize)> = None;
    for (value, count) in seen {
        if best.as_ref().is_none_or(|(_, best_count)| count > *best_count) {
            best = Some((value, count));
        }
    }
    best.map(|(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::{
        lookup_motion_preset, lookup_preset, Clip, Effect, Motion, ParamValue, Sequence, Source,
        Title, Track, Transition, DEFAULT_TITLE_COLOR, DEFAULT_TITLE_FONT_SIZE,
    };
    use widevideo_core::time::Frame;
    use std::collections::BTreeMap;

    fn clip(id: &str, start: i64, duration: i64) -> Clip {
        Clip {
            id: id.into(),
            source_id: None,
            resource: Some(format!("mlt:{id}")),
            start: Frame(start),
            duration: Frame(duration),
            source_in: Frame(0),
            speed: 1.0,
            effects: Vec::new(),
            label: None,
            color: None,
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

    fn audio_track(id: &str, clips: Vec<Clip>) -> Track {
        let mut track = video_track(id, clips);
        track.kind = TrackKind::Audio;
        track
    }

    fn project(tracks: Vec<Track>) -> Project {
        let mut profile = widevideo_core::Profile::hd_1080p25();
        profile.frame_rate = widevideo_core::FrameRate::new(30, 1).unwrap();
        Project {
            id: "style-test".into(),
            name: "Style Ref".into(),
            profile,
            revision: 0,
            zone: None,
            settings: BTreeMap::new(),
            bin: Vec::new(),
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
    fn style_profile_measures_pacing_cuts_and_looks() {
        // 30 fps timeline: shots of 15 (0.5 s), 30 (1 s), 60 (2 s), 15 (0.5 s)
        // = 120 frames (4 s), 3 cuts -> 45 cuts/min, avg 1 s -> "fast".
        let mut first = clip("s1", 0, 15);
        let mut second = clip("s2", 15, 30);
        let mut third = clip("s3", 45, 60);
        let mut fourth = clip("s4", 105, 15);
        second.effects.push(Effect {
            id: COLOR_GRADE_EFFECT_ID.into(),
            service: "lift_gamma_gain".into(),
            params: lookup_preset("warm").unwrap().grade.params(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: None,
        });
        let mut lut = Effect {
            id: LUT_EFFECT_ID.into(),
            service: "avfilter.lut3d".into(),
            params: BTreeMap::new(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: None,
        };
        lut.params.insert(
            LUT_FILE_PARAM.into(),
            ParamValue::Text("D:/luts/teal-orange.cube".into()),
        );
        second.effects.push(lut);
        third.effects.push(Motion {
            ..lookup_motion_preset("punch-in").unwrap().motion
        }
        .effect());
        first.speed = 2.0;
        fourth.speed = 0.5;

        let mut caption = clip("caption-clip-1", 0, 30);
        caption.source_id = Some("caption-1".into());
        caption.resource = Some("kdenlivetitle".into());

        let title_source = Source {
            id: "caption-1".into(),
            service: widevideo_core::MLT_TITLE_SERVICE.into(),
            resource: String::new(),
            length: Some(Frame(30)),
            caption: None,
            hash: None,
            extra: BTreeMap::new(),
            title: Some(Title {
                text: "Hello".into(),
                font_size: DEFAULT_TITLE_FONT_SIZE,
                color: DEFAULT_TITLE_COLOR.into(),
            }),
        };

        let mut p = project(vec![
            video_track("v1", vec![first, second, third, fourth]),
            video_track("v2", vec![caption]),
            audio_track("a1", vec![clip("a", 0, 120)]),
        ]);
        p.bin.push(title_source);
        p.sequence.transitions.push(Transition {
            id: "t1".into(),
            service: "luma".into(),
            from_track: Some("v1".into()),
            to_track: "v2".into(),
            params: BTreeMap::new(),
            disabled: false,
        });
        p.track_mix.insert(
            "a1".into(),
            widevideo_core::TrackMix {
                gain_db: -3.0,
                pan: 0.2,
            },
        );

        let profile = analyze_style(&p);
        assert_eq!(profile.name, "Style Ref");
        assert_eq!((profile.width, profile.height), (1920, 1080));
        assert_eq!(profile.frame_rate, widevideo_core::FrameRate::new(30, 1).unwrap());
        assert_eq!(profile.duration_frames, 120);
        assert_eq!(profile.duration_seconds, 4.0);
        assert_eq!(profile.video_tracks, 2);
        assert_eq!(profile.audio_tracks, 1);
        assert_eq!(profile.primary_video_track.as_deref(), Some("v1"));
        assert_eq!(profile.clip_count, 5);
        // v1 + v2 caption overlap [0, 15) -> peak 2.
        assert_eq!(profile.peak_video_clips, 2);
        assert_eq!(profile.shots, 4);
        assert_eq!(profile.cuts, vec![15, 45, 105]);
        assert_eq!(profile.cuts_per_minute, 45.0);
        assert_eq!(profile.shot_durations, vec![15, 30, 60, 15]);
        assert_eq!(profile.average_shot_frames, 30.0);
        assert_eq!(profile.median_shot_frames, 22.5);
        assert_eq!(profile.min_shot_frames, 15);
        assert_eq!(profile.max_shot_frames, 60);
        assert_eq!(profile.rhythm, "fast");
        assert_eq!(profile.speed_changes, 2);
        assert_eq!(profile.min_speed, 0.5);
        assert_eq!(profile.max_speed, 2.0);
        assert_eq!(
            profile.transitions,
            vec![StyleCount {
                service: "luma".into(),
                count: 1
            }]
        );
        let fx = |service: &str| {
            profile
                .effects
                .iter()
                .find(|c| c.service == service)
                .map(|c| c.count)
                .unwrap_or(0)
        };
        assert_eq!(fx("lift_gamma_gain"), 1);
        assert_eq!(fx("avfilter.lut3d"), 1);
        assert_eq!(fx("qtblend"), 1);
        // Effects are sorted by count descending, then service ascending.
        let counts: Vec<usize> = profile.effects.iter().map(|c| c.count).collect();
        let mut sorted = counts.clone();
        sorted.sort_by(|a, b| b.cmp(a));
        assert_eq!(counts, sorted);
        assert_eq!(profile.graded_clips, 1);
        assert_eq!(profile.lut_clips, 1);
        assert_eq!(profile.luts, vec!["teal-orange.cube".to_string()]);
        assert_eq!(
            profile.dominant_grade,
            Some(lookup_preset("warm").unwrap().grade)
        );
        assert_eq!(profile.motion_clips, 1);
        assert_eq!(
            profile.dominant_motion,
            Some(lookup_motion_preset("punch-in").unwrap().motion)
        );
        assert_eq!(profile.title_clips, 1);
        assert_eq!(profile.caption_clips, 1);
        assert_eq!(profile.text.title_clips, 1);
        assert_eq!(profile.text.caption_clips, 1);
        assert_eq!(profile.text.title_seconds, 1.0);
        assert_eq!(profile.text.caption_seconds, 1.0);
        assert_eq!(profile.text.first_frame, Some(0));
        assert_eq!(profile.text.last_frame, Some(30));
        assert_eq!(profile.text.dominant_color.as_deref(), Some("#ffffff"));
        assert_eq!(profile.text.colors, vec!["#ffffff".to_string()]);
        assert_eq!(profile.text.dominant_font_size, Some(48));
        assert_eq!(profile.text.font_sizes, vec![48]);
        assert_eq!(profile.text.samples, vec!["Hello".to_string()]);
        assert_eq!(profile.mixed_audio_tracks, 1);
        assert_eq!(
            profile.tags,
            vec![
                "fast-cut",
                "transitions",
                "speed-changes",
                "graded",
                "luts",
                "motion",
                "titles",
                "captions",
                "audio-mix"
            ]
        );
        assert!(profile.summary.contains("4 shot(s)"));
        assert!(profile.summary.contains("fast"));
        // A neutral grade/motion effect is still counted as authored.
        assert_eq!(profile.markers, 0);
        let _ = Motion::neutral();
    }

    #[test]
    fn style_profile_measures_text_timing_colour_and_samples() {
        fn title_source(id: &str, text: Option<(&str, u32, &str)>) -> Source {
            Source {
                id: id.into(),
                service: widevideo_core::MLT_TITLE_SERVICE.into(),
                resource: String::new(),
                length: Some(Frame(60)),
                caption: None,
                hash: None,
                extra: BTreeMap::new(),
                title: text.map(|(text, font_size, color)| Title {
                    text: text.into(),
                    font_size,
                    color: color.into(),
                }),
            }
        }
        let mut p = project(vec![
            video_track(
                "v1",
                vec![clip("foot", 0, 90)],
            ),
            video_track(
                "v2",
                vec![
                    // Deliberately out of start order on the track.
                    {
                        let mut c = clip("title-b", 40, 20);
                        c.source_id = Some("t-b".into());
                        c.resource = Some("kdenlivetitle".into());
                        c
                    },
                    {
                        let mut c = clip("caption-clip-1", 0, 10);
                        c.source_id = Some("caption-1".into());
                        c.resource = Some("kdenlivetitle".into());
                        c
                    },
                    {
                        let mut c = clip("title-a", 10, 25);
                        c.source_id = Some("t-a".into());
                        c.resource = Some("kdenlivetitle".into());
                        c
                    },
                    {
                        let mut c = clip("title-b-repeat", 70, 5);
                        c.source_id = Some("t-b2".into());
                        c.resource = Some("kdenlivetitle".into());
                        c
                    },
                    {
                        let mut c = clip("title-opaque", 80, 10);
                        c.source_id = Some("t-opaque".into());
                        c.resource = Some("kdenlivetitle".into());
                        c
                    },
                ],
            ),
        ]);
        p.bin.push(title_source("caption-1", Some(("Hello world", 48, "#ffcc00"))));
        p.bin.push(title_source("t-a", Some(("Opening Night", 64, "#ffcc00"))));
        p.bin.push(title_source("t-b", Some(("Subscribe", 48, "#ff0000"))));
        // Same wording as t-b (samples must dedupe) but a third #ffcc00 and 64 px.
        p.bin.push(title_source("t-b2", Some(("Subscribe", 64, "#ffcc00"))));
        // An opaque imported title: counts as a title clip, no text metadata.
        p.bin.push(title_source("t-opaque", None));

        let profile = analyze_style(&p);
        assert_eq!(profile.shots, 1);
        assert_eq!(profile.title_clips, 5);
        assert_eq!(profile.caption_clips, 1);
        assert_eq!(profile.text.title_clips, 5);
        assert_eq!(profile.text.caption_clips, 1);
        // 70 of 90 frames carry text at 30 fps; the caption covers 10 frames.
        assert_eq!(profile.text.title_seconds, 2.333);
        assert_eq!(profile.text.caption_seconds, 0.333);
        assert_eq!(profile.text.first_frame, Some(0));
        assert_eq!(profile.text.last_frame, Some(90));
        // Three #ffcc00 titles strictly beat one #ff0000; sizes 48 x2 and
        // 64 x2 tie, so the earliest title (the caption at frame 0) wins.
        assert_eq!(profile.text.dominant_color.as_deref(), Some("#ffcc00"));
        assert_eq!(
            profile.text.colors,
            vec!["#ff0000".to_string(), "#ffcc00".to_string()]
        );
        assert_eq!(profile.text.dominant_font_size, Some(48));
        assert_eq!(profile.text.font_sizes, vec![48, 64]);
        // Samples are in timeline order, distinct and capped.
        assert_eq!(
            profile.text.samples,
            vec![
                "Hello world".to_string(),
                "Opening Night".to_string(),
                "Subscribe".to_string()
            ]
        );
        assert!(profile.tags.contains(&"titles".to_string()));
        assert!(profile.tags.contains(&"captions".to_string()));

        // No text clips: the section is empty and no title/caption tags.
        let plain = project(vec![video_track("v1", vec![clip("a", 0, 30)])]);
        let plain_profile = analyze_style(&plain);
        assert_eq!(plain_profile.text, TextAnalysis::default());
        assert_eq!(plain_profile.text.title_clips, 0);
        assert_eq!(plain_profile.text.first_frame, None);
        assert_eq!(plain_profile.text.samples, Vec::<String>::new());
        assert!(!plain_profile.tags.contains(&"titles".to_string()));
        assert!(!plain_profile.tags.contains(&"captions".to_string()));
    }

    #[test]
    fn style_profile_counts_overlapping_text_once_and_canonicalises_colour() {
        fn title_bin(id: &str, text: &str, size: u32, color: &str) -> Source {
            Source {
                id: id.into(),
                service: widevideo_core::MLT_TITLE_SERVICE.into(),
                resource: String::new(),
                length: Some(Frame(60)),
                caption: None,
                hash: None,
                extra: BTreeMap::new(),
                title: Some(Title {
                    text: text.into(),
                    font_size: size,
                    color: color.into(),
                }),
            }
        }
        let mut p = project(vec![
            video_track("v1", vec![clip("foot", 0, 60)]),
            video_track(
                "v2",
                vec![
                    {
                        let mut c = clip("title-a", 0, 30);
                        c.source_id = Some("t-a".into());
                        c
                    },
                    {
                        let mut c = clip("caption-clip-1", 10, 30);
                        c.source_id = Some("caption-1".into());
                        c
                    },
                ],
            ),
            video_track(
                "v3",
                vec![
                    {
                        let mut c = clip("title-b", 20, 30);
                        c.source_id = Some("t-b".into());
                        c
                    },
                    {
                        let mut c = clip("caption-clip-2", 30, 20);
                        c.source_id = Some("caption-2".into());
                        c
                    },
                ],
            ),
        ]);
        // Uppercase hex in a title must be reported canonically as lowercase.
        p.bin.push(title_bin("t-a", "Alpha", 48, "#AABBCC"));
        p.bin.push(title_bin("t-b", "Beta", 48, "#AABBCC"));
        p.bin.push(title_bin("caption-1", "Cap one", 40, "#FFFFFF"));
        p.bin.push(title_bin("caption-2", "Cap two", 40, "#FFFFFF"));

        let profile = analyze_style(&p);
        // Title tracks hold more clips than the footage track (1 footage clip
        // on v1, 2 text clips on each of v2/v3), yet v1 stays primary.
        assert_eq!(profile.primary_video_track.as_deref(), Some("v1"));
        assert_eq!(profile.shots, 1);
        assert!(profile.cuts.is_empty());
        assert_eq!(profile.title_clips, 4);
        assert_eq!(profile.text.title_clips, 4);
        assert_eq!(profile.text.caption_clips, 2);
        // Titles [0,30) + [20,50) -> union 50 frames (60 summed) = 1.667 s.
        // Captions [10,40) + [30,50) -> union 40 frames (50 summed) = 1.333 s.
        assert_eq!(profile.text.title_seconds, 1.667);
        assert_eq!(profile.text.caption_seconds, 1.333);
        assert_eq!(profile.text.first_frame, Some(0));
        assert_eq!(profile.text.last_frame, Some(50));
        // Colours tie 2-2; the earliest title in timeline order (t-a, frame 0)
        // wins and its uppercase hex is canonicalised.
        assert_eq!(profile.text.dominant_color.as_deref(), Some("#aabbcc"));
        assert_eq!(
            profile.text.colors,
            vec!["#aabbcc".to_string(), "#ffffff".to_string()]
        );
        // Sizes tie 2-2 as well; the earliest title (48 px) wins.
        assert_eq!(profile.text.dominant_font_size, Some(48));
        assert_eq!(profile.text.font_sizes, vec![40, 48]);
        assert_eq!(
            profile.text.samples,
            vec![
                "Alpha".to_string(),
                "Cap one".to_string(),
                "Beta".to_string(),
                "Cap two".to_string()
            ]
        );
        assert!(profile.tags.contains(&"titles".to_string()));
        assert!(profile.tags.contains(&"captions".to_string()));
    }

    #[test]
    fn style_profile_caps_text_samples_and_ignores_title_only_tracks() {
        fn title_bin(id: &str, text: &str) -> Source {
            Source {
                id: id.into(),
                service: widevideo_core::MLT_TITLE_SERVICE.into(),
                resource: String::new(),
                length: Some(Frame(10)),
                caption: None,
                hash: None,
                extra: BTreeMap::new(),
                title: Some(Title {
                    text: text.into(),
                    font_size: 48,
                    color: "#ffffff".into(),
                }),
            }
        }
        // Eleven title clips (the last one whitespace-only) on a video track
        // with no footage anywhere: no shots, no primary track, samples capped
        // at MAX_TEXT_SAMPLES distinct strings.
        let mut only_titles = project(vec![video_track("v1", vec![])]);
        only_titles.sequence.tracks[0].clips = (0..11)
            .map(|index| {
                let mut c = clip(&format!("title-{index}"), index * 10, 10);
                c.source_id = Some(format!("t-{index}"));
                c
            })
            .collect();
        for index in 0..10 {
            only_titles
                .bin
                .push(title_bin(&format!("t-{index}"), &format!("Line {index}")));
        }
        only_titles
            .bin
            .push(title_bin("t-10", "   "));

        let profile = analyze_style(&only_titles);
        assert_eq!(profile.primary_video_track, None);
        assert_eq!(profile.shots, 0);
        assert_eq!(profile.rhythm, "empty");
        assert!(profile.cuts.is_empty());
        assert_eq!(profile.duration_frames, 110);
        assert!(profile.summary.contains("empty timeline"), "{}", profile.summary);
        assert_eq!(profile.title_clips, 11);
        assert_eq!(profile.text.title_clips, 11);
        assert_eq!(profile.text.samples.len(), MAX_TEXT_SAMPLES);
        let expected: Vec<String> = (0..MAX_TEXT_SAMPLES).map(|i| format!("Line {i}")).collect();
        assert_eq!(profile.text.samples, expected);
        assert_eq!(profile.text.title_seconds, 3.667);
        assert_eq!(profile.text.first_frame, Some(0));
        assert_eq!(profile.text.last_frame, Some(110));
        assert_eq!(profile.tags, vec!["titles".to_string()]);

        // A title track listed before the footage track, with more clips than
        // it, must neither become primary nor add shots or cuts.
        let mut titles_first = project(vec![
            video_track(
                "v1",
                vec![
                    {
                        let mut c = clip("title-1", 0, 10);
                        c.source_id = Some("t-1".into());
                        c
                    },
                    {
                        let mut c = clip("title-2", 10, 10);
                        c.source_id = Some("t-2".into());
                        c
                    },
                    {
                        let mut c = clip("title-3", 20, 10);
                        c.source_id = Some("t-3".into());
                        c
                    },
                ],
            ),
            video_track("v2", vec![clip("footage-a", 0, 30), clip("footage-b", 30, 30)]),
        ]);
        titles_first.bin.push(title_bin("t-1", "One"));
        titles_first.bin.push(title_bin("t-2", "Two"));
        titles_first.bin.push(title_bin("t-3", "Three"));
        let profile = analyze_style(&titles_first);
        assert_eq!(profile.primary_video_track.as_deref(), Some("v2"));
        assert_eq!(profile.shots, 2);
        assert_eq!(profile.cuts, vec![30]);
        assert_eq!(profile.shot_durations, vec![30, 30]);
        assert_eq!(profile.title_clips, 3);
        assert_eq!(profile.text.samples, vec!["One", "Two", "Three"]);
        // 30-frame shots at 30 fps = 1 s average -> fast.
        assert_eq!(profile.tags, vec!["fast-cut".to_string(), "titles".to_string()]);

        // A bare generator clip (resource names kdenlivetitle, no bin source)
        // still counts as an opaque title: no text metadata, not a shot, and
        // it cannot make the title track the primary track.
        let mut bare = project(vec![
            video_track(
                "v1",
                vec![
                    {
                        let mut c = clip("bare-title-1", 0, 10);
                        c.resource = Some("kdenlivetitle".into());
                        c
                    },
                    {
                        let mut c = clip("bare-title-2", 10, 10);
                        c.resource = Some("kdenlivetitle".into());
                        c
                    },
                ],
            ),
            video_track("v2", vec![clip("footage", 0, 30)]),
        ]);
        bare.bin.clear();
        let profile = analyze_style(&bare);
        assert_eq!(profile.primary_video_track.as_deref(), Some("v2"));
        assert_eq!(profile.shots, 1);
        assert!(profile.cuts.is_empty());
        assert_eq!(profile.title_clips, 2);
        assert_eq!(profile.text.title_clips, 2);
        assert_eq!(profile.text.first_frame, Some(0));
        assert_eq!(profile.text.last_frame, Some(20));
        assert_eq!(profile.text.title_seconds, 0.667);
        assert!(profile.text.samples.is_empty());
        assert_eq!(profile.text.dominant_color, None);
        assert_eq!(profile.text.dominant_font_size, None);
        // One 30-frame shot at 30 fps is a 1 s average -> fast-cut, plus titles.
        assert_eq!(profile.tags, vec!["fast-cut".to_string(), "titles".to_string()]);
    }

    #[test]
    fn style_profile_colour_stats_exclude_neutral_grades_and_sort_luts() {
        fn lut_effect(file: &str) -> Effect {
            let mut effect = Effect {
                id: LUT_EFFECT_ID.into(),
                service: "avfilter.lut3d".into(),
                params: BTreeMap::new(),
                keyframe_param: None,
                keyframes: Vec::new(),
                disabled: false,
                in_range: None,
            };
            effect
                .params
                .insert(LUT_FILE_PARAM.into(), ParamValue::Text(file.into()));
            effect
        }
        // A neutral grade/motion is still authored: counted and tagged, but
        // never reported as the dominant look.
        let mut neutral = clip("neutral", 0, 30);
        neutral.effects.push(ColorGrade::default().effect());
        neutral.effects.push(Motion::neutral().effect());
        neutral.effects.push(lut_effect("D:/luts/zeta.cube"));
        // One graded clip and one LUT-only clip; the LUT file names must come
        // out sorted regardless of clip order.
        let mut warm = clip("warm", 30, 30);
        warm.effects.push(lookup_preset("warm").unwrap().grade.effect());
        let mut luts = clip("luts", 60, 30);
        luts.effects.push(lut_effect("D:/luts/alpha.cube"));

        let p = project(vec![video_track("v1", vec![neutral, luts, warm])]);
        let profile = analyze_style(&p);
        assert_eq!(profile.shots, 3);
        assert_eq!(profile.graded_clips, 2);
        assert_eq!(
            profile.dominant_grade,
            Some(lookup_preset("warm").unwrap().grade),
            "the neutral grade must not compete with the warm grade"
        );
        assert_eq!(profile.motion_clips, 1);
        assert_eq!(profile.dominant_motion, None);
        assert_eq!(profile.lut_clips, 2);
        assert_eq!(
            profile.luts,
            vec!["alpha.cube".to_string(), "zeta.cube".to_string()]
        );
        let fx = |service: &str| {
            profile
                .effects
                .iter()
                .find(|c| c.service == service)
                .map(|c| c.count)
                .unwrap_or(0)
        };
        assert_eq!(fx("lift_gamma_gain"), 2);
        assert_eq!(fx("avfilter.lut3d"), 2);
        assert_eq!(fx("qtblend"), 1);
        assert_eq!(
            profile.tags,
            vec![
                "fast-cut",
                "graded",
                "luts",
                "motion"
            ]
        );
    }

    #[test]
    fn style_profile_handles_slow_medium_and_empty_timelines() {
        // 25 fps: one 5 s shot -> slow; 2 s average -> medium.
        let mut slow = project(vec![video_track("v1", vec![clip("a", 0, 125)])]);
        slow.profile.frame_rate = widevideo_core::FrameRate::new(25, 1).unwrap();
        let profile = analyze_style(&slow);
        assert_eq!(profile.shots, 1);
        assert!(profile.cuts.is_empty());
        assert_eq!(profile.cuts_per_minute, 0.0);
        assert_eq!(profile.average_shot_frames, 125.0);
        assert_eq!(profile.median_shot_frames, 125.0);
        assert_eq!(profile.rhythm, "slow");
        assert_eq!(profile.min_speed, 1.0);
        assert_eq!(profile.max_speed, 1.0);
        assert_eq!(profile.effects, Vec::new());
        assert_eq!(profile.tags, vec!["slow-cut".to_string()]);

        let mut medium = project(vec![video_track(
            "v1",
            vec![clip("a", 0, 45), clip("b", 45, 45), clip("c", 90, 45)],
        )]);
        medium.profile.frame_rate = widevideo_core::FrameRate::new(30, 1).unwrap();
        let profile = analyze_style(&medium);
        assert_eq!(profile.shots, 3);
        assert_eq!(profile.cuts, vec![45, 90]);
        assert_eq!(profile.rhythm, "medium");
        // 135 frames at 30 fps = 4.5 s; 2 cuts -> 26.67 cuts/min.
        assert_eq!(profile.cuts_per_minute, 26.67);
        // Even count: median of [45, 45] is 45.
        assert_eq!(profile.median_shot_frames, 45.0);

        let empty = project(vec![video_track("v1", vec![])]);
        let profile = analyze_style(&empty);
        assert_eq!(profile.shots, 0);
        assert_eq!(profile.rhythm, "empty");
        assert_eq!(profile.duration_seconds, 0.0);
        assert_eq!(profile.average_shot_frames, 0.0);
        assert_eq!(profile.primary_video_track, None);
        assert_eq!(profile.dominant_grade, None);
        assert_eq!(profile.dominant_motion, None);
        assert!(profile.summary.contains("empty timeline"));
    }

}
