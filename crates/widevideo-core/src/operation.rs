//! Typed edit operations shared by the GUI, CLI, and AI control plane.

use crate::color::ColorGrade;
use crate::model::{Clip, Effect, Marker, Profile, Source, Title, Track, Transition};
use crate::motion::Motion;
use crate::time::{Frame, TimeRange};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One breakpoint of a stepped speed ramp: `at` is the fraction of the clip's
/// source content (0..1, first point at 0) where `speed` starts, and that
/// speed holds until the next point (or the end of the clip).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedRampPoint {
    pub at: f64,
    pub speed: f64,
}

/// Minimum and maximum number of points a speed ramp may carry.
pub const SPEED_RAMP_MIN_POINTS: usize = 2;
pub const SPEED_RAMP_MAX_POINTS: usize = 32;

/// Validate a stepped speed ramp's points: 2..=32 strictly increasing `at`
/// values in `[0, 1)` starting at 0, each with a finite speed in 0.01..=20.
pub fn validate_speed_ramp(points: &[SpeedRampPoint]) -> Result<(), String> {
    if points.len() < SPEED_RAMP_MIN_POINTS || points.len() > SPEED_RAMP_MAX_POINTS {
        return Err(format!(
            "a speed ramp needs between {SPEED_RAMP_MIN_POINTS} and {SPEED_RAMP_MAX_POINTS} points (got {})",
            points.len()
        ));
    }
    let mut previous_at: Option<f64> = None;
    for (index, point) in points.iter().enumerate() {
        if !point.at.is_finite() || !(0.0..1.0).contains(&point.at) {
            return Err(format!(
                "speed ramp point {index} has at {} outside 0..1",
                point.at
            ));
        }
        if let Some(previous) = previous_at {
            if point.at <= previous {
                return Err(format!(
                    "speed ramp points must have strictly increasing at values (point {index} is at {})",
                    point.at
                ));
            }
        } else if point.at.abs() > 1e-12 {
            return Err("a speed ramp must start at at 0".into());
        }
        if !point.speed.is_finite() || !(0.01..=20.0).contains(&point.speed) {
            return Err(format!(
                "speed ramp point {index} has speed {} outside 0.01..=20",
                point.speed
            ));
        }
        previous_at = Some(point.at);
    }
    Ok(())
}

/// One clip move inside a [`Operation::MoveClips`] batch: move `clip_id` from
/// `from_track` (where it currently lives) to `to_track`, starting at `start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipMove {
    pub from_track: String,
    pub clip_id: String,
    pub to_track: String,
    pub start: Frame,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    AddTrack {
        track: Track,
    },
    RemoveTrack {
        track_id: String,
    },
    /// Inverse of `RemoveTrack`; not normally sent by clients.
    RestoreTrack {
        index: usize,
        track: Track,
    },
    AddClip {
        track_id: String,
        clip: Clip,
    },
    RemoveClip {
        track_id: String,
        clip_id: String,
    },
    /// Delete a clip and leave a gap (Kdenlive "Lift"). Same result as
    /// `RemoveClip`; both names are accepted.
    LiftClip {
        track_id: String,
        clip_id: String,
    },
    /// Delete a clip and close the gap on its track (Kdenlive "Extract"):
    /// clips that start at or after the removed clip's end shift left by its
    /// duration. Other tracks are untouched.
    ExtractClip {
        track_id: String,
        clip_id: String,
    },
    /// Replaces the clip with the same ID. Used for trims and history restore.
    ReplaceClip {
        track_id: String,
        clip: Clip,
    },
    MoveClip {
        from_track: String,
        clip_id: String,
        to_track: String,
        start: Frame,
    },
    /// Atomically move a group of clips (multi-selection drag): all moved
    /// clips are lifted from their source tracks, placed at their new tracks
    /// and starts, and checked for overlap against each other and the clips
    /// that stay put. Every source track, target track and clip must exist and
    /// every track involved must be unlocked; if anything is invalid the whole
    /// batch is rejected and nothing moves. The inverse is the same batch with
    /// each clip's old track and start.
    MoveClips {
        moves: Vec<ClipMove>,
    },
    /// Sets absolute clip boundaries while keeping identity and effects.
    TrimClip {
        track_id: String,
        clip_id: String,
        start: Frame,
        duration: Frame,
        source_in: Frame,
    },
    /// Like `TrimClip`, then ripples the track: clips that start at or after
    /// the clip's old end shift by the change in the clip's end frame. A
    /// negative end delta closes the gap; a positive delta opens one.
    RippleTrimClip {
        track_id: String,
        clip_id: String,
        start: Frame,
        duration: Frame,
        source_in: Frame,
    },
    /// Insert `clip` at `clip.start` (Kdenlive "Insert"). Clips at or after
    /// that frame move right by `clip.duration`; a clip straddling the
    /// insertion point is split, with its right half receiving a generated
    /// `{old_id}-split-{frame}` id.
    InsertClip {
        track_id: String,
        clip: Clip,
    },
    /// Overwrite [clip.start, clip.start + clip.duration) on the track
    /// (Kdenlive "Overwrite"): overlapping clips are trimmed, removed when
    /// fully covered, or split around the range with a generated
    /// `{old_id}-split-{frame}` id for the right piece.
    OverwriteClip {
        track_id: String,
        clip: Clip,
    },
    /// Copy a clip and its effects under `new_clip_id`. By default the copy
    /// lands immediately after the original on the same track (or at the
    /// original start when moving to another track); `start` overrides that.
    DuplicateClip {
        track_id: String,
        clip_id: String,
        new_clip_id: String,
        #[serde(default)]
        to_track: Option<String>,
        #[serde(default)]
        start: Option<Frame>,
    },
    SplitClip {
        track_id: String,
        clip_id: String,
        at: Frame,
        new_clip_id: String,
    },
    /// Move a track to a new position in the sequence track list.
    ReorderTrack {
        track_id: String,
        to_index: usize,
    },
    /// Change a track's mute, hide or lock state. At least one flag is needed.
    SetTrackState {
        track_id: String,
        #[serde(default)]
        muted: Option<bool>,
        #[serde(default)]
        hidden: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
    },
    /// Roll an audio cut point between two adjacent clips on an audio track.
    /// Positive `frames` makes a J-cut (the audio edit point moves earlier, so
    /// the incoming clip's audio leads the picture); negative makes an L-cut
    /// (the edit point moves later, so the outgoing clip's audio trails the
    /// picture). Both clips must meet at the cut point; source handles are
    /// checked (the incoming head for J, the outgoing tail for L).
    JlCut {
        track_id: String,
        outgoing_clip_id: String,
        incoming_clip_id: String,
        frames: i64,
    },
    /// Change a clip's playback speed (0.01..=20, backed by a bin source
    /// only). Duration and source in-point are rescaled so the clip keeps the
    /// same source content; a longer clip that would overlap is rejected.
    SetClipSpeed {
        track_id: String,
        clip_id: String,
        speed: f64,
    },
    /// Replace a source-backed clip with a stepped speed ramp: one gapless
    /// constant-speed segment per point, together covering the same source
    /// content as the original clip. Each point's `at` is the fraction of the
    /// source content (0..1) where its speed starts; the first point must be
    /// at 0. The first segment keeps the clip id, later segments get
    /// `<clip>-ramp2`, `<clip>-ramp3`, ... Undo restores the single clip.
    SetClipSpeedRamp {
        track_id: String,
        clip_id: String,
        points: Vec<SpeedRampPoint>,
    },
    /// Change an audio track's mixer gain (dB, -60..=24) and/or pan (-1..=1).
    /// At least one field is needed; the value becomes the default when null.
    /// Rejected on non-audio tracks and when a value is out of range.
    SetTrackMix {
        track_id: String,
        #[serde(default)]
        gain_db: Option<f64>,
        #[serde(default)]
        pan: Option<f64>,
    },
    AddEffect {
        track_id: String,
        #[serde(default)]
        clip_id: Option<String>,
        effect: Effect,
    },
    /// Replace an existing effect's service, params, keyframes, disabled flag
    /// or range. `effect.id` identifies the effect and cannot change.
    UpdateEffect {
        track_id: String,
        #[serde(default)]
        clip_id: Option<String>,
        effect: Effect,
    },
    RemoveEffect {
        track_id: String,
        #[serde(default)]
        clip_id: Option<String>,
        effect_id: String,
    },
    /// Set a video clip's lift/gamma/gain colour grade. The grade is stored as
    /// the clip's `grade-lgg` effect (`lift_gamma_gain`); a neutral grade
    /// removes that effect.
    SetClipGrade {
        track_id: String,
        clip_id: String,
        grade: ColorGrade,
    },
    /// Set a video clip's motion (zoom and repositioning, stored as the
    /// clip's `motion-qtblend` effect). A neutral placement removes it.
    SetClipMotion {
        track_id: String,
        clip_id: String,
        motion: Motion,
    },
    /// Apply a 3D LUT file (`.cube`/`.3dl`/`.dat`/`.m3d`) to a video clip as
    /// the `grade-lut` effect (`avfilter.lut3d`). An empty path clears the LUT.
    SetClipLut {
        track_id: String,
        clip_id: String,
        path: String,
    },
    /// Add a timeline transition (Kdenlive composition) between tracks.
    AddTransition {
        transition: Transition,
    },
    /// Replace an existing transition's service, tracks, params and disabled
    /// flag. `transition.id` identifies the transition and cannot change.
    UpdateTransition {
        transition: Transition,
    },
    RemoveTransition {
        transition_id: String,
    },
    /// Inverse helper for `RemoveTransition`/`RemoveTrack`; not normally sent
    /// by clients.
    RestoreTransition {
        index: usize,
        transition: Transition,
    },
    AddMarker {
        marker: Marker,
    },
    /// Replaces the marker with the same ID; used for moves and edits.
    UpdateMarker {
        marker: Marker,
    },
    RemoveMarker {
        marker_id: String,
    },
    SetZone {
        zone: Option<TimeRange>,
    },
    /// Change the project profile (resolution, frame rate, progressive flag,
    /// aspect and colourspace). The inverse restores the previous profile.
    SetProfile {
        profile: Profile,
    },
    /// Add a media source to the project bin (Kdenlive "Add Clip").
    AddSource {
        source: Source,
    },
    /// Change the text, font size or foreground colour of a native title
    /// source. The inverse restores the previous title. Rejected when the
    /// source is not a title or any clip using it sits on a locked track.
    UpdateTitle {
        source_id: String,
        title: Title,
    },
    /// Set FCP-style Library metadata (favorite flag and keywords) on a bin
    /// source. Keywords are trimmed, de-duplicated case-insensitively and
    /// limited to 32 entries of at most 40 characters. The inverse restores
    /// the previous favorite/keywords; other `Source.extra` keys are untouched.
    SetSourceMetadata {
        source_id: String,
        favorite: bool,
        keywords: Vec<String>,
    },
    /// Remove a bin source. Rejected while any clip still references it.
    RemoveSource {
        source_id: String,
    },
    /// Inverse helper for `RemoveSource`; not normally sent by clients.
    RestoreSource {
        index: usize,
        source: Source,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transaction {
    pub label: String,
    pub actor: String,
    /// Revision the caller based this transaction on. Required for AI/external
    /// clients; the in-process GUI may omit it and is checked against current.
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub operations: Vec<Operation>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    /// Optional caller-chosen retry key. If an apply with the same key and the
    /// same payload was already committed in a session, applying again returns
    /// the recorded entry without appending to the journal. Reusing a key for
    /// a different transaction is an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl Transaction {
    pub fn new(label: impl Into<String>, actor: impl Into<String>, operations: Vec<Operation>) -> Self {
        Self {
            label: label.into(),
            actor: actor.into(),
            base_revision: None,
            operations,
            metadata: BTreeMap::new(),
            idempotency_key: None,
        }
    }

    /// Builder helper: attach a retry key.
    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub revision: u64,
    pub label: String,
    pub actor: String,
    /// Operations that were actually applied to the project.
    pub operations: Vec<Operation>,
    pub inverse_ops: Vec<Operation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub label: String,
    pub actor: String,
    pub base_revision: u64,
    pub applied_revision: u64,
    pub operations: Vec<Operation>,
    pub inverse_ops: Vec<Operation>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    /// Unix timestamp in seconds when the record was created.
    pub timestamp: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub valid: bool,
    pub label: String,
    pub actor: String,
    pub base_revision: Option<u64>,
    pub current_revision: u64,
    pub operations: Vec<Operation>,
    /// Inverse operations predicted for a commit against the current state.
    pub inverse_ops: Vec<Operation>,
    /// Predicted project difference (only for valid proposals).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<crate::diff::ProposalDiff>,
    pub error: Option<String>,
}

impl Proposal {
    pub fn would_change_project(&self) -> bool {
        self.valid && !self.operations.is_empty()
    }
}
