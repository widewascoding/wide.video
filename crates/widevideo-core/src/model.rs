//! Canonical domain model. Stable IDs survive save/load; MLT's graph is derived.

use crate::time::{Frame, FrameRate, TimeRange};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub progressive: bool,
    pub sample_aspect_num: u32,
    pub sample_aspect_den: u32,
    pub display_aspect_num: u32,
    pub display_aspect_den: u32,
    /// MLT colorspace code, e.g. 709 for Rec. 709.
    pub colorspace: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl Profile {
    pub fn hd_1080p25() -> Self {
        Self {
            width: 1920,
            height: 1080,
            frame_rate: FrameRate::new(25, 1).expect("valid constant"),
            progressive: true,
            sample_aspect_num: 1,
            sample_aspect_den: 1,
            display_aspect_num: 16,
            display_aspect_den: 9,
            colorspace: 709,
            description: Some("HD 1080p 25 fps".into()),
        }
    }
}

/// MLT service of a native title generator (Kdenlive's in-project title).
pub const MLT_TITLE_SERVICE: &str = "kdenlivetitle";

/// Editable content of a native title clip: one text item on a transparent
/// background. The bridge layer turns this into the `kdenlivetitle` producer's
/// embedded `xmldata` (see `widevideo-project::title`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Title {
    /// Plain text shown on screen. May contain line breaks and any Unicode.
    pub text: String,
    /// Font size in pixels (`font-pixel-size` in the title document).
    pub font_size: u32,
    /// Foreground colour as `#rrggbb` (lowercase hex).
    pub color: String,
}

impl Default for Title {
    fn default() -> Self {
        Self {
            text: "Title".into(),
            font_size: DEFAULT_TITLE_FONT_SIZE,
            color: DEFAULT_TITLE_COLOR.into(),
        }
    }
}

pub const DEFAULT_TITLE_FONT_SIZE: u32 = 48;
pub const DEFAULT_TITLE_COLOR: &str = "#ffffff";
pub const MIN_TITLE_FONT_SIZE: u32 = 4;
pub const MAX_TITLE_FONT_SIZE: u32 = 512;
/// Upper bound on title text length (characters), generous for a full-screen
/// caption but small enough that a stray paste cannot bloat the project file.
pub const MAX_TITLE_TEXT_CHARS: usize = 2000;

impl Title {
    /// Validate the editable fields and return a canonical copy (colour
    /// lowercased). Empty or whitespace-only text, control characters, an
    /// out-of-range font size and malformed colours are rejected.
    pub fn normalized(&self) -> Result<Title, String> {
        if self.text.trim().is_empty() {
            return Err("title text must not be empty".into());
        }
        if self.text.chars().count() > MAX_TITLE_TEXT_CHARS {
            return Err(format!(
                "title text is longer than {MAX_TITLE_TEXT_CHARS} characters"
            ));
        }
        if self
            .text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        {
            return Err("title text contains control characters".into());
        }
        if !(MIN_TITLE_FONT_SIZE..=MAX_TITLE_FONT_SIZE).contains(&self.font_size) {
            return Err(format!(
                "title font size must be between {MIN_TITLE_FONT_SIZE} and {MAX_TITLE_FONT_SIZE} pixels"
            ));
        }
        let color = normalize_hex_color(&self.color)
            .ok_or_else(|| format!("title colour '{}' must be #rrggbb", self.color))?;
        Ok(Title {
            text: self.text.clone(),
            font_size: self.font_size,
            color,
        })
    }
}

/// Canonicalise `#rrggbb` (accepts upper or lower case hex).
pub fn normalize_hex_color(color: &str) -> Option<String> {
    let raw = color.trim();
    let hex = raw.strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub service: String,
    pub resource: String,
    #[serde(default)]
    pub length: Option<Frame>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub extra: BTreeMap<String, String>,
    /// Present for native title generators (`kdenlivetitle`). Absent for media.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Title>,
}

impl Source {
    /// True for a generated title source created/edited by the title tools.
    pub fn is_title(&self) -> bool {
        self.title.is_some() && self.service == MLT_TITLE_SERVICE
    }

    /// True when `resource` may be empty: embedded titles have no file path.
    pub fn allows_empty_resource(&self) -> bool {
        self.is_title()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub kind: TrackKind,
    pub name: String,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "default_track_height")]
    pub height: u32,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub effects: Vec<Effect>,
}

fn default_track_height() -> u32 {
    67
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: String,
    #[serde(default)]
    pub source_id: Option<String>,
    /// Direct resource, used for generated clips (colour, title, etc.).
    #[serde(default)]
    pub resource: Option<String>,
    pub start: Frame,
    pub duration: Frame,
    #[serde(default)]
    pub source_in: Frame,
    #[serde(default = "default_speed")]
    pub speed: f64,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
}

fn default_speed() -> f64 {
    1.0
}

impl Clip {
    pub fn range(&self) -> TimeRange {
        TimeRange::new(self.start, self.duration)
    }

    pub fn end(&self) -> Frame {
        self.start + self.duration
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Text(String),
    Number(f64),
    Bool(bool),
}

impl ParamValue {
    pub fn as_text(&self) -> Option<&str> {
        match self {
            ParamValue::Text(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    pub frame: Frame,
    pub value: f64,
    #[serde(default)]
    pub interpolation: Interpolation,
}

/// Keyframe interpolation, matching Kdenlive's `KeyframeType` / MLT's
/// `mlt_keyframe_type`. `Linear` is the default; `Smooth` is Kdenlive's
/// "Smooth (deprecated)" curve and `SmoothNatural` its "Smooth" curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    #[default]
    Linear,
    Discrete,
    Smooth,
    SmoothLoose,
    SmoothNatural,
    SmoothTight,
    SinusoidalIn,
    SinusoidalOut,
    SinusoidalInOut,
    QuadraticIn,
    QuadraticOut,
    QuadraticInOut,
    CubicIn,
    CubicOut,
    CubicInOut,
    QuarticIn,
    QuarticOut,
    QuarticInOut,
    QuinticIn,
    QuinticOut,
    QuinticInOut,
    ExponentialIn,
    ExponentialOut,
    ExponentialInOut,
    CircularIn,
    CircularOut,
    CircularInOut,
    BackIn,
    BackOut,
    BackInOut,
    ElasticIn,
    ElasticOut,
    ElasticInOut,
    BounceIn,
    BounceOut,
    BounceInOut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: String,
    /// Asset / MLT service id (`kdenlive_id` / `mlt_service` in Kdenlive XML).
    pub service: String,
    /// Static parameters. The animated parameter named by `keyframe_param` is
    /// stored in `keyframes` instead of here.
    #[serde(default)]
    pub params: BTreeMap<String, ParamValue>,
    /// Name of the parameter animated by `keyframes` (for example `level`).
    /// A Kdenlive effect can animate several parameters; this model carries
    /// one animation and preserves any others as untouched text params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframe_param: Option<String>,
    /// Keyframes relative to the clip start for clip effects, or to the
    /// timeline start for track effects.
    #[serde(default)]
    pub keyframes: Vec<Keyframe>,
    #[serde(default)]
    pub disabled: bool,
    /// Optional active range, in the same coordinate space as `keyframes`.
    #[serde(default)]
    pub in_range: Option<TimeRange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub id: String,
    pub service: String,
    #[serde(default)]
    pub from_track: Option<String>,
    pub to_track: String,
    #[serde(default)]
    pub params: BTreeMap<String, ParamValue>,
    #[serde(default)]
    pub disabled: bool,
}

/// Default guide/marker category colours used by Kdenlive when a document has
/// no explicit category table.
pub const DEFAULT_MARKER_CATEGORY_COLORS: [&str; 9] = [
    "#9b59b6", "#3daee9", "#1abc9c", "#1cdc9a", "#c9ce3b", "#fdbc4b", "#f39c1f", "#f47750",
    "#da4453",
];

/// A marker category (Kdenlive calls these guide categories). `index` is the
/// integer stored in the marker's `type` field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerCategory {
    pub index: i64,
    pub name: String,
    pub color: String,
}

impl MarkerCategory {
    /// Kdenlive's built-in categories: "Category 1".."Category 9".
    pub fn defaults() -> Vec<MarkerCategory> {
        DEFAULT_MARKER_CATEGORY_COLORS
            .iter()
            .enumerate()
            .map(|(i, color)| MarkerCategory {
                index: i as i64,
                name: format!("Category {}", i + 1),
                color: (*color).to_string(),
            })
            .collect()
    }

    pub fn default_at(index: i64) -> Option<MarkerCategory> {
        if !(0..DEFAULT_MARKER_CATEGORY_COLORS.len() as i64).contains(&index) {
            return None;
        }
        let i = index as usize;
        Some(MarkerCategory {
            index,
            name: format!("Category {}", i + 1),
            color: DEFAULT_MARKER_CATEGORY_COLORS[i].to_string(),
        })
    }
}

fn nonempty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// Pick the category for a marker. A named category wins over a bare colour:
/// an existing name match is reused, then a built-in default name if the
/// document's table has no entry at that index, otherwise a new category is
/// appended. With no name, a matching colour (or a built-in default colour)
/// is reused, otherwise a new category is created. Returns the category the
/// marker should reference; `categories` is only extended when needed.
pub fn resolve_marker_category(
    categories: &mut Vec<MarkerCategory>,
    category: Option<&str>,
    color: Option<&str>,
) -> MarkerCategory {
    let name = nonempty_trimmed(category);
    let color = nonempty_trimmed(color);

    if let Some(name) = name {
        if let Some(found) = categories.iter().find(|c| c.name == name) {
            return found.clone();
        }
        if let Some(default) = MarkerCategory::defaults().into_iter().find(|c| c.name == name) {
            if !categories.iter().any(|c| c.index == default.index) {
                return default;
            }
        }
        let next_index = categories.iter().map(|c| c.index).max().map_or(0, |m| m + 1);
        let color = color.map(str::to_string).unwrap_or_else(|| {
            DEFAULT_MARKER_CATEGORY_COLORS
                [categories.len() % DEFAULT_MARKER_CATEGORY_COLORS.len()]
                .to_string()
        });
        let created = MarkerCategory {
            index: next_index,
            name: name.to_string(),
            color,
        };
        categories.push(created.clone());
        return created;
    }

    if let Some(color) = color {
        if let Some(found) = categories.iter().find(|c| c.color.eq_ignore_ascii_case(color)) {
            return found.clone();
        }
        if let Some(default) = MarkerCategory::defaults()
            .into_iter()
            .find(|c| c.color.eq_ignore_ascii_case(color))
        {
            if !categories.iter().any(|c| c.index == default.index) {
                return default;
            }
        }
        let next_index = categories.iter().map(|c| c.index).max().map_or(0, |m| m + 1);
        let created = MarkerCategory {
            index: next_index,
            name: format!("Category {}", next_index + 1),
            color: color.to_string(),
        };
        categories.push(created.clone());
        return created;
    }

    if let Some(first) = categories.iter().min_by_key(|c| c.index).cloned() {
        return first;
    }
    let created = MarkerCategory::default_at(0).expect("default category 0 exists");
    categories.push(created.clone());
    created
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: String,
    pub frame: Frame,
    pub text: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    /// Range markers span `duration` frames; `None` is a point marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<Frame>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub id: String,
    pub frame: Frame,
    pub text: String,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sequence {
    pub id: String,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub transitions: Vec<Transition>,
}

impl Sequence {
    pub fn track(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut(&mut self, id: &str) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    pub fn track_index(&self, id: &str) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == id)
    }
}

/// Audio mixer state for one track (Kdenlive's internal `volume` / `panner`
/// tractor filters). `gain_db` is the fader in decibels (0 dB = unity) and
/// `pan` runs from -1.0 (hard left) through 0.0 (centre) to +1.0 (hard right).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrackMix {
    #[serde(default)]
    pub gain_db: f64,
    #[serde(default)]
    pub pan: f64,
}

impl Default for TrackMix {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            pan: 0.0,
        }
    }
}

impl TrackMix {
    pub fn is_default(&self) -> bool {
        self.gain_db == 0.0 && self.pan == 0.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub profile: Profile,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub zone: Option<TimeRange>,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    #[serde(default)]
    pub bin: Vec<Source>,
    pub sequence: Sequence,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default)]
    pub marker_categories: Vec<MarkerCategory>,
    #[serde(default)]
    pub guides: Vec<Guide>,
    /// Per-track audio mixer settings keyed by track id. Only non-default
    /// entries are stored, so an untouched project stays empty.
    #[serde(default)]
    pub track_mix: BTreeMap<String, TrackMix>,
}

impl Project {
    pub fn empty(name: impl Into<String>, profile: Profile) -> Self {
        Self {
            id: "project".into(),
            name: name.into(),
            profile,
            revision: 0,
            zone: None,
            settings: BTreeMap::new(),
            bin: Vec::new(),
            sequence: Sequence {
                id: "sequence-1".into(),
                tracks: Vec::new(),
                transitions: Vec::new(),
            },
            markers: Vec::new(),
            marker_categories: Vec::new(),
            guides: Vec::new(),
            track_mix: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        if self.id.is_empty() {
            return Err(ModelError::EmptyId("project"));
        }
        validate_profile(&self.profile)?;
        for (track_id, mix) in &self.track_mix {
            if !mix.gain_db.is_finite() || !(-60.0..=24.0).contains(&mix.gain_db) {
                return Err(ModelError::InvalidMix(format!(
                    "track {track_id} gain {} dB is outside -60..=24 dB",
                    mix.gain_db
                )));
            }
            if !mix.pan.is_finite() || !(-1.0..=1.0).contains(&mix.pan) {
                return Err(ModelError::InvalidMix(format!(
                    "track {track_id} pan {} is outside -1..=1",
                    mix.pan
                )));
            }
        }

        let mut ids: HashSet<&str> = HashSet::new();
        for source in &self.bin {
            check_id(&mut ids, &source.id, "source")?;
            match &source.title {
                Some(title) => {
                    if source.service != MLT_TITLE_SERVICE {
                        return Err(ModelError::InvalidTitle(format!(
                            "source {} carries title data but uses service '{}'",
                            source.id, source.service
                        )));
                    }
                    title
                        .normalized()
                        .map_err(ModelError::InvalidTitle)?;
                }
                None => {
                    if source.service == MLT_TITLE_SERVICE && source.resource.trim().is_empty() {
                        return Err(ModelError::InvalidTitle(format!(
                            "title source {} has neither embedded title data nor a resource",
                            source.id
                        )));
                    }
                }
            }
        }
        check_id(&mut ids, &self.sequence.id, "sequence")?;

        let source_ids: HashSet<&str> = self.bin.iter().map(|s| s.id.as_str()).collect();
        for track in &self.sequence.tracks {
            check_id(&mut ids, &track.id, "track")?;
            validate_effects(&track.effects, &mut ids)?;

            let mut ranges: Vec<(TimeRange, &str)> = track
                .clips
                .iter()
                .map(|c| (c.range(), c.id.as_str()))
                .collect();
            ranges.sort_by_key(|(r, _)| r.start);

            for clip in &track.clips {
                check_id(&mut ids, &clip.id, "clip")?;
                if clip.duration <= Frame::ZERO {
                    return Err(ModelError::InvalidClip {
                        clip: clip.id.clone(),
                        reason: "duration must be at least one frame".into(),
                    });
                }
                if clip.start < Frame::ZERO || clip.source_in < Frame::ZERO {
                    return Err(ModelError::InvalidClip {
                        clip: clip.id.clone(),
                        reason: "start and source_in must be non-negative".into(),
                    });
                }
                if !clip.speed.is_finite() || !(0.01..=20.0).contains(&clip.speed) {
                    return Err(ModelError::InvalidClip {
                        clip: clip.id.clone(),
                        reason: "speed must be between 0.01 and 20".into(),
                    });
                }
                if let Some(source_id) = &clip.source_id {
                    if !source_ids.contains(source_id.as_str()) {
                        return Err(ModelError::UnknownSource(source_id.clone()));
                    }
                }
                if clip.source_id.is_none() && clip.resource.is_none() {
                    return Err(ModelError::InvalidClip {
                        clip: clip.id.clone(),
                        reason: "clip needs a source_id or resource".into(),
                    });
                }
                validate_effects(&clip.effects, &mut ids)?;
            }

            for pair in ranges.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if a.0.overlaps(b.0) {
                    return Err(ModelError::Overlap {
                        track: track.id.clone(),
                        first: a.1.to_string(),
                        second: b.1.to_string(),
                    });
                }
            }
        }

        for transition in &self.sequence.transitions {
            check_id(&mut ids, &transition.id, "transition")?;
            if transition.service.trim().is_empty() {
                return Err(ModelError::InvalidEffect(transition.id.clone()));
            }
            if self.sequence.track(&transition.to_track).is_none() {
                return Err(ModelError::UnknownTrack(transition.to_track.clone()));
            }
            if let Some(from) = &transition.from_track {
                if self.sequence.track(from).is_none() {
                    return Err(ModelError::UnknownTrack(from.clone()));
                }
            }
        }
        let mut category_indices = HashSet::new();
        for category in &self.marker_categories {
            if category.name.trim().is_empty() || category.color.trim().is_empty() {
                return Err(ModelError::InvalidMarker(format!("category {}", category.index)));
            }
            if !category_indices.insert(category.index) {
                return Err(ModelError::InvalidMarker(format!("category {}", category.index)));
            }
        }
        let mut marker_frames = HashSet::new();
        for marker in &self.markers {
            check_id(&mut ids, &marker.id, "marker")?;
            if marker.frame < Frame::ZERO || !marker_frames.insert(marker.frame) {
                // Kdenlive keys markers by position, so two markers at one
                // frame cannot both survive a save.
                return Err(ModelError::InvalidMarker(marker.id.clone()));
            }
            if marker.duration.is_some_and(|d| d <= Frame::ZERO) {
                return Err(ModelError::InvalidMarker(marker.id.clone()));
            }
        }
        for guide in &self.guides {
            check_id(&mut ids, &guide.id, "guide")?;
            if guide.frame < Frame::ZERO {
                return Err(ModelError::InvalidMarker(guide.id.clone()));
            }
        }
        if let Some(zone) = self.zone {
            if !zone.is_valid() {
                return Err(ModelError::InvalidZone);
            }
        }
        if self.settings.len() > 10_000 {
            return Err(ModelError::TooManySettings);
        }
        Ok(())
    }
}

fn validate_profile(profile: &Profile) -> Result<(), ModelError> {
    if profile.width == 0 || profile.height == 0 {
        return Err(ModelError::InvalidProfile("width and height must be non-zero".into()));
    }
    if profile.sample_aspect_num == 0 || profile.sample_aspect_den == 0 {
        return Err(ModelError::InvalidProfile("sample aspect must be non-zero".into()));
    }
    if profile.display_aspect_num == 0 || profile.display_aspect_den == 0 {
        return Err(ModelError::InvalidProfile("display aspect must be non-zero".into()));
    }
    if profile.frame_rate.num == 0 || profile.frame_rate.den == 0 {
        return Err(ModelError::InvalidProfile("frame rate must be non-zero".into()));
    }
    Ok(())
}

fn check_id<'a>(ids: &mut HashSet<&'a str>, id: &'a str, kind: &'static str) -> Result<(), ModelError> {
    if id.is_empty() {
        return Err(ModelError::EmptyId(kind));
    }
    if !ids.insert(id) {
        return Err(ModelError::DuplicateId(id.to_string()));
    }
    Ok(())
}

fn validate_effects<'a>(effects: &'a [Effect], ids: &mut HashSet<&'a str>) -> Result<(), ModelError> {
    for effect in effects {
        check_id(ids, &effect.id, "effect")?;
        if effect.service.trim().is_empty() {
            return Err(ModelError::InvalidEffect(effect.id.clone()));
        }
        if let Err(reason) = crate::keyframes::validate_effect_animation(effect) {
            return Err(ModelError::InvalidEffect(reason));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("invalid profile: {0}")]
    InvalidProfile(String),
    #[error("empty {0} id")]
    EmptyId(&'static str),
    #[error("duplicate id: {0}")]
    DuplicateId(String),
    #[error("unknown source: {0}")]
    UnknownSource(String),
    #[error("unknown track: {0}")]
    UnknownTrack(String),
    #[error("invalid clip {clip}: {reason}")]
    InvalidClip { clip: String, reason: String },
    #[error("invalid title: {0}")]
    InvalidTitle(String),
    #[error("overlap on track {track} between clips {first} and {second}")]
    Overlap {
        track: String,
        first: String,
        second: String,
    },
    #[error("invalid effect: {0}")]
    InvalidEffect(String),
    #[error("invalid marker or guide: {0}")]
    InvalidMarker(String),
    #[error("invalid track mix: {0}")]
    InvalidMix(String),
    #[error("invalid zone")]
    InvalidZone,
    #[error("project has too many settings")]
    TooManySettings,
}
