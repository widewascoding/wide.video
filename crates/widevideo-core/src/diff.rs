//! Predicted difference between two project states, returned by
//! `edit.propose` so agents (and the shell) can see what an edit will do
//! before committing: clips added/removed/changed per track, affected frame
//! ranges and warnings.

use crate::model::{Clip, Project, Track};
use crate::time::TimeRange;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipSnapshot {
    pub start: i64,
    pub duration: i64,
    pub source_in: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    pub speed: f64,
    pub effect_count: usize,
}

impl ClipSnapshot {
    fn from_clip(clip: &Clip) -> Self {
        Self {
            start: clip.start.get(),
            duration: clip.duration.get(),
            source_in: clip.source_in.get(),
            source_id: clip.source_id.clone(),
            resource: clip.resource.clone(),
            speed: clip.speed,
            effect_count: clip.effects.len(),
        }
    }

    fn changed_fields(&self, other: &ClipSnapshot) -> Vec<String> {
        let mut fields = Vec::new();
        if self.start != other.start {
            fields.push("start".into());
        }
        if self.duration != other.duration {
            fields.push("duration".into());
        }
        if self.source_in != other.source_in {
            fields.push("source_in".into());
        }
        if self.source_id != other.source_id {
            fields.push("source_id".into());
        }
        if self.resource != other.resource {
            fields.push("resource".into());
        }
        if (self.speed - other.speed).abs() > f64::EPSILON {
            fields.push("speed".into());
        }
        if self.effect_count != other.effect_count {
            fields.push("effects".into());
        }
        fields
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipDelta {
    pub clip_id: String,
    /// Names of the clip properties that differ (start, duration, source_in,
    /// effects, ...). Equal-length duration changes with the same start are
    /// reported even when only effects or keyframes changed.
    pub changed: Vec<String>,
    pub before: ClipSnapshot,
    pub after: ClipSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackDiff {
    pub track_id: String,
    pub clips_added: Vec<String>,
    pub clips_removed: Vec<String>,
    pub clips_changed: Vec<ClipDelta>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProposalDiff {
    pub duration_before: i64,
    pub duration_after: i64,
    /// Tracks whose clips, effects or transitions differ.
    pub tracks: Vec<TrackDiff>,
    pub tracks_added: Vec<String>,
    pub tracks_removed: Vec<String>,
    pub markers_added: Vec<String>,
    pub markers_removed: Vec<String>,
    pub markers_changed: Vec<String>,
    /// Merged timeline ranges touched by the edit.
    pub affected_ranges: Vec<TimeRange>,
    pub warnings: Vec<String>,
}

pub fn diff_projects(before: &Project, after: &Project) -> ProposalDiff {
    let mut tracks = Vec::new();
    let mut tracks_added = Vec::new();
    let mut tracks_removed = Vec::new();
    let mut ranges: Vec<TimeRange> = Vec::new();

    for track in &before.sequence.tracks {
        match after.sequence.track(&track.id) {
            None => {
                tracks_removed.push(track.id.clone());
                for clip in &track.clips {
                    ranges.push(TimeRange::new(clip.start, clip.duration));
                }
            }
            Some(new_track) => {
                if let Some(diff) = diff_track(track, new_track, &mut ranges) {
                    tracks.push(diff);
                }
            }
        }
    }
    for track in &after.sequence.tracks {
        if before.sequence.track(&track.id).is_none() {
            tracks_added.push(track.id.clone());
            for clip in &track.clips {
                ranges.push(TimeRange::new(clip.start, clip.duration));
            }
        }
    }
    // Track-level property changes (mute/hide/lock, transitions) and zone
    // changes do not touch clips, but still make the project different.
    if tracks.is_empty()
        && tracks_added.is_empty()
        && tracks_removed.is_empty()
        && before.sequence != after.sequence
    {
        let mut changed_tracks = Vec::new();
        for track in &after.sequence.tracks {
            if let Some(old) = before.sequence.track(&track.id) {
                if !track_eq_without_clips(old, track) {
                    changed_tracks.push(track.id.clone());
                }
            }
        }
    } else {
        for track in &after.sequence.tracks {
            if let Some(old) = before.sequence.track(&track.id) {
                if !track_eq_without_clips(old, track) && !tracks.iter().any(|d| d.track_id == track.id) {
                    tracks.push(TrackDiff {
                        track_id: track.id.clone(),
                        clips_added: Vec::new(),
                        clips_removed: Vec::new(),
                        clips_changed: Vec::new(),
                    });
                }
            }
        }
    }

    let mut markers_added = Vec::new();
    let mut markers_removed = Vec::new();
    let mut markers_changed = Vec::new();
    for marker in &after.markers {
        match before.markers.iter().find(|m| m.id == marker.id) {
            None => markers_added.push(marker.id.clone()),
            Some(old) if old != marker => markers_changed.push(marker.id.clone()),
            Some(_) => {}
        }
    }
    for marker in &before.markers {
        if !after.markers.iter().any(|m| m.id == marker.id) {
            markers_removed.push(marker.id.clone());
        }
    }

    let mut warnings = Vec::new();
    for track in &after.sequence.tracks {
        let mut clips: Vec<&Clip> = track.clips.iter().collect();
        clips.sort_by_key(|clip| clip.start);
        for pair in clips.windows(2) {
            let end = pair[0].start + pair[0].duration;
            if pair[1].start < end {
                warnings.push(format!(
                    "clips '{}' and '{}' overlap on track '{}' (frames {}..{})",
                    pair[0].id,
                    pair[1].id,
                    track.id,
                    pair[1].start.get(),
                    end.get()
                ));
            }
        }
    }
    if after.revision < before.revision {
        warnings.push("proposed revision is lower than the current revision".into());
    }

    ProposalDiff {
        duration_before: timeline_duration(before).get(),
        duration_after: timeline_duration(after).get(),
        tracks,
        tracks_added,
        tracks_removed,
        markers_added,
        markers_removed,
        markers_changed,
        affected_ranges: merge_ranges(ranges),
        warnings,
    }
}

fn timeline_duration(project: &Project) -> crate::Frame {
    let mut end = crate::Frame::ZERO;
    for track in &project.sequence.tracks {
        for clip in &track.clips {
            let clip_end = clip.end();
            if clip_end > end {
                end = clip_end;
            }
        }
    }
    end
}

fn diff_track(before: &Track, after: &Track, ranges: &mut Vec<TimeRange>) -> Option<TrackDiff> {
    let mut clips_added = Vec::new();
    let mut clips_removed = Vec::new();
    let mut clips_changed = Vec::new();

    for clip in &after.clips {
        match before.clips.iter().find(|c| c.id == clip.id) {
            None => {
                clips_added.push(clip.id.clone());
                ranges.push(TimeRange::new(clip.start, clip.duration));
            }
            Some(old) => {
                let before_snap = ClipSnapshot::from_clip(old);
                let after_snap = ClipSnapshot::from_clip(clip);
                let mut changed = before_snap.changed_fields(&after_snap);
                if changed.is_empty() && old != clip {
                    // Effects, keyframes, labels or other properties changed.
                    changed.push("properties".into());
                }
                if !changed.is_empty() {
                    clips_changed.push(ClipDelta {
                        clip_id: clip.id.clone(),
                        changed,
                        before: before_snap,
                        after: after_snap,
                    });
                    ranges.push(TimeRange::new(old.start, old.duration));
                    ranges.push(TimeRange::new(clip.start, clip.duration));
                }
            }
        }
    }
    for clip in &before.clips {
        if !after.clips.iter().any(|c| c.id == clip.id) {
            clips_removed.push(clip.id.clone());
            ranges.push(TimeRange::new(clip.start, clip.duration));
        }
    }
    let track_props_changed = !track_eq_without_clips(before, after);
    if clips_added.is_empty() && clips_removed.is_empty() && clips_changed.is_empty() && !track_props_changed {
        return None;
    }
    Some(TrackDiff {
        track_id: after.id.clone(),
        clips_added,
        clips_removed,
        clips_changed,
    })
}

fn track_eq_without_clips(a: &Track, b: &Track) -> bool {
    let mut a2 = a.clone();
    let mut b2 = b.clone();
    a2.clips.clear();
    b2.clips.clear();
    a2 == b2
}

/// Sort and merge overlapping or adjacent ranges.
fn merge_ranges(mut ranges: Vec<TimeRange>) -> Vec<TimeRange> {
    ranges.retain(|range| range.duration > crate::Frame::ZERO);
    ranges.sort_by_key(|range| (range.start, range.duration));
    let mut merged: Vec<TimeRange> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end() => {
                let end = last.end().max(range.end());
                last.duration = end - last.start;
            }
            _ => merged.push(range),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_ranges_combines_overlapping_and_adjacent() {
        let merged = merge_ranges(vec![
            TimeRange::new(crate::Frame(10), crate::Frame(5)),
            TimeRange::new(crate::Frame(15), crate::Frame(5)),
            TimeRange::new(crate::Frame(0), crate::Frame(4)),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].start, crate::Frame(0));
        assert_eq!(merged[0].duration, crate::Frame(4));
        assert_eq!(merged[1].start, crate::Frame(10));
        assert_eq!(merged[1].duration, crate::Frame(10));
    }

    #[test]
    fn proposal_diff_reports_split_delta_and_range() {
        use crate::model::{Clip, Profile, Source, Track, TrackKind};
        use crate::{Engine, Frame, Operation, Transaction};
        use std::collections::BTreeMap;

        let mut project = Project::empty("Diff", Profile::hd_1080p25());
        project.bin.push(Source {
            id: "src-1".into(),
            service: "avformat".into(),
            resource: "clip.mp4".into(),
            length: Some(Frame(500)),
            caption: None,
            hash: None,
            extra: BTreeMap::new(),
            title: None,
        });
        project.sequence.tracks.push(Track {
            id: "v1".into(),
            kind: TrackKind::Video,
            name: "V1".into(),
            muted: false,
            hidden: false,
            locked: false,
            height: 67,
            clips: vec![Clip {
                id: "a".into(),
                source_id: Some("src-1".into()),
                resource: None,
                start: Frame(0),
                duration: Frame(100),
                source_in: Frame(0),
                speed: 1.0,
                effects: Vec::new(),
                label: None,
                color: None,
            }],
            effects: Vec::new(),
        });
        let engine = Engine::new(project).unwrap();
        let tx = Transaction::new(
            "split a",
            "tester",
            vec![Operation::SplitClip {
                track_id: "v1".into(),
                clip_id: "a".into(),
                at: Frame(40),
                new_clip_id: "right".into(),
            }],
        );
        let proposal = engine.propose(&tx);
        assert!(proposal.valid);
        let diff = proposal.diff.expect("diff on valid proposal");
        assert_eq!(diff.duration_before, 100);
        assert_eq!(diff.duration_after, 100);
        assert_eq!(diff.tracks.len(), 1);
        let track = &diff.tracks[0];
        assert_eq!(track.clips_added, vec!["right".to_string()]);
        assert_eq!(track.clips_changed.len(), 1);
        assert_eq!(track.clips_changed[0].clip_id, "a");
        assert!(track.clips_changed[0].changed.contains(&"duration".to_string()));
        assert_eq!(track.clips_changed[0].after.duration, 40);
        assert_eq!(diff.affected_ranges, vec![TimeRange::new(Frame(0), Frame(100))]);
        assert!(diff.warnings.is_empty());

        // Invalid proposals carry no diff.
        let stale = engine
            .propose(&{
                let mut tx = tx.clone();
                tx.base_revision = Some(9);
                tx
            });
        assert!(!stale.valid);
        assert!(stale.diff.is_none());
    }
}
