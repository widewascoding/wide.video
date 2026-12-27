//! Core-owned snap points for timeline editing.
//!
//! The GUI shell, CLI and AI control plane all ask the core for the same
//! candidate frames (clip edges, playhead, markers and zone), so snapping
//! decisions do not drift between surfaces.

use crate::model::Project;
use crate::time::Frame;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapKind {
    ZoneEnd,
    ZoneStart,
    Playhead,
    Marker,
    MarkerStart,
    MarkerEnd,
    ClipStart,
    ClipEnd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapPoint {
    pub frame: Frame,
    pub kind: SnapKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker_id: Option<String>,
}

/// Restricts and positions a snap query. `track_id` limits clip edge points to
/// one track (markers, zone and playhead stay global); `exclude_clip_id`
/// drops the edges of the clip being dragged. `near` and `tolerance` are used
/// by [`nearest_snap`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapQuery {
    #[serde(default)]
    pub playhead: Option<Frame>,
    #[serde(default)]
    pub track_id: Option<String>,
    #[serde(default)]
    pub exclude_clip_id: Option<String>,
    #[serde(default)]
    pub near: Option<Frame>,
    #[serde(default)]
    pub tolerance: Option<Frame>,
}

/// All snap points for the project, sorted by frame and then kind.
pub fn snap_points(project: &Project, query: &SnapQuery) -> Vec<SnapPoint> {
    let mut points = Vec::new();

    for track in &project.sequence.tracks {
        if query
            .track_id
            .as_deref()
            .is_some_and(|wanted| wanted != track.id)
        {
            continue;
        }
        for clip in &track.clips {
            if query
                .exclude_clip_id
                .as_deref()
                .is_some_and(|excluded| excluded == clip.id)
            {
                continue;
            }
            points.push(SnapPoint {
                frame: clip.start,
                kind: SnapKind::ClipStart,
                track_id: Some(track.id.clone()),
                clip_id: Some(clip.id.clone()),
                marker_id: None,
            });
            points.push(SnapPoint {
                frame: clip.end(),
                kind: SnapKind::ClipEnd,
                track_id: Some(track.id.clone()),
                clip_id: Some(clip.id.clone()),
                marker_id: None,
            });
        }
    }

    if let Some(playhead) = query.playhead.filter(|frame| *frame >= Frame::ZERO) {
        points.push(SnapPoint {
            frame: playhead,
            kind: SnapKind::Playhead,
            track_id: None,
            clip_id: None,
            marker_id: None,
        });
    }

    for marker in &project.markers {
        match marker.duration {
            Some(duration) => {
                points.push(SnapPoint {
                    frame: marker.frame,
                    kind: SnapKind::MarkerStart,
                    track_id: None,
                    clip_id: None,
                    marker_id: Some(marker.id.clone()),
                });
                points.push(SnapPoint {
                    frame: marker.frame + duration,
                    kind: SnapKind::MarkerEnd,
                    track_id: None,
                    clip_id: None,
                    marker_id: Some(marker.id.clone()),
                });
            }
            None => points.push(SnapPoint {
                frame: marker.frame,
                kind: SnapKind::Marker,
                track_id: None,
                clip_id: None,
                marker_id: Some(marker.id.clone()),
            }),
        }
    }

    if let Some(zone) = project.zone {
        points.push(SnapPoint {
            frame: zone.start,
            kind: SnapKind::ZoneStart,
            track_id: None,
            clip_id: None,
            marker_id: None,
        });
        points.push(SnapPoint {
            frame: zone.end(),
            kind: SnapKind::ZoneEnd,
            track_id: None,
            clip_id: None,
            marker_id: None,
        });
    }

    points.sort_by(|a, b| {
        a.frame
            .cmp(&b.frame)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.track_id.cmp(&b.track_id))
            .then_with(|| a.clip_id.cmp(&b.clip_id))
            .then_with(|| a.marker_id.cmp(&b.marker_id))
    });
    points
}

/// Closest snap point to `query.near` within `query.tolerance` frames
/// (unbounded when tolerance is omitted). Ties prefer the lower frame, then
/// kind order.
pub fn nearest_snap(project: &Project, query: &SnapQuery) -> Option<SnapPoint> {
    let near = query.near?;
    let tolerance = query
        .tolerance
        .unwrap_or(Frame(i64::MAX / 4))
        .max(Frame::ZERO);
    snap_points(project, query)
        .into_iter()
        .filter(|point| {
            (point.frame.get() - near.get())
                .checked_abs()
                .is_some_and(|distance| distance <= tolerance.get())
        })
        .min_by_key(|point| {
            (
                (point.frame.get() - near.get()).abs(),
                point.frame.get(),
                point.kind,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Marker, Profile, Project, Source, Track, TrackKind};
    use crate::time::TimeRange;
    use std::collections::BTreeMap;

    fn clip(id: &str, start: i64, duration: i64) -> crate::Clip {
        crate::Clip {
            id: id.into(),
            source_id: Some("src-1".into()),
            resource: None,
            start: Frame(start),
            duration: Frame(duration),
            source_in: Frame::ZERO,
            speed: 1.0,
            effects: Vec::new(),
            label: None,
            color: None,
        }
    }

    fn sample_project() -> Project {
        let mut project = Project::empty("Snap", Profile::hd_1080p25());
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
            clips: vec![clip("a", 10, 20), clip("b", 50, 10)],
            effects: Vec::new(),
        });
        project.sequence.tracks.push(Track {
            id: "v2".into(),
            kind: TrackKind::Video,
            name: "V2".into(),
            muted: false,
            hidden: false,
            locked: false,
            height: 67,
            clips: vec![clip("c", 100, 10)],
            effects: Vec::new(),
        });
        project.markers.push(Marker {
            id: "m1".into(),
            frame: Frame(30),
            text: "point".into(),
            color: None,
            category: None,
            duration: None,
        });
        project.markers.push(Marker {
            id: "m2".into(),
            frame: Frame(70),
            text: "range".into(),
            color: None,
            category: None,
            duration: Some(Frame(5)),
        });
        project.zone = Some(TimeRange::new(Frame(5), Frame(15)));
        project
    }

    #[test]
    fn snap_points_cover_edges_playhead_markers_and_zone() {
        let project = sample_project();
        let points = snap_points(
            &project,
            &SnapQuery {
                playhead: Some(Frame(45)),
                ..SnapQuery::default()
            },
        );
        let summary: Vec<(i64, SnapKind)> = points
            .iter()
            .map(|p| (p.frame.get(), p.kind))
            .collect();
        assert_eq!(
            summary,
            vec![
                (5, SnapKind::ZoneStart),
                (10, SnapKind::ClipStart),
                (20, SnapKind::ZoneEnd),
                (30, SnapKind::Marker),
                (30, SnapKind::ClipEnd),
                (45, SnapKind::Playhead),
                (50, SnapKind::ClipStart),
                (60, SnapKind::ClipEnd),
                (70, SnapKind::MarkerStart),
                (75, SnapKind::MarkerEnd),
                (100, SnapKind::ClipStart),
                (110, SnapKind::ClipEnd),
            ]
        );
        let clip_points: Vec<_> = points
            .iter()
            .filter(|p| p.kind == SnapKind::ClipStart || p.kind == SnapKind::ClipEnd)
            .collect();
        assert_eq!(clip_points[0].track_id.as_deref(), Some("v1"));
        assert_eq!(clip_points[0].clip_id.as_deref(), Some("a"));
    }

    #[test]
    fn track_filter_exclude_and_nearest_snap() {
        let project = sample_project();
        let query = SnapQuery {
            playhead: None,
            track_id: Some("v2".into()),
            exclude_clip_id: None,
            near: Some(Frame(96)),
            tolerance: Some(Frame(5)),
        };
        let filtered = snap_points(&project, &query);
        let clip_frames: Vec<i64> = filtered
            .iter()
            .filter(|p| p.track_id.as_deref() == Some("v2"))
            .map(|p| p.frame.get())
            .collect();
        assert_eq!(clip_frames, vec![100, 110]);
        // v1's edges are filtered out, marker/zone points stay global.
        assert!(filtered.iter().all(|p| p.track_id.as_deref() != Some("v1")));
        let nearest = nearest_snap(&project, &query).unwrap();
        assert_eq!(nearest.frame, Frame(100));
        assert_eq!(nearest.kind, SnapKind::ClipStart);

        let excluded = snap_points(
            &project,
            &SnapQuery {
                exclude_clip_id: Some("c".into()),
                ..SnapQuery::default()
            },
        );
        assert!(!excluded
            .iter()
            .any(|p| p.clip_id.as_deref() == Some("c")));
        assert!(nearest_snap(
            &project,
            &SnapQuery {
                near: Some(Frame(50)),
                tolerance: Some(Frame(1)),
                track_id: Some("v2".into()),
                ..SnapQuery::default()
            }
        )
        .is_none());
    }

    #[test]
    fn nearest_snap_breaks_ties_at_lower_frame() {
        let project = sample_project();
        let nearest = nearest_snap(
            &project,
            &SnapQuery {
                near: Some(Frame(25)),
                tolerance: Some(Frame(10)),
                ..SnapQuery::default()
            },
        )
        .unwrap();
        assert_eq!(nearest.frame, Frame(20));
        assert_eq!(nearest.kind, SnapKind::ZoneEnd);
        // The playhead is a snap target too.
        let nearest = nearest_snap(
            &project,
            &SnapQuery {
                playhead: Some(Frame(99)),
                near: Some(Frame(98)),
                tolerance: Some(Frame(1)),
                ..SnapQuery::default()
            },
        )
        .unwrap();
        assert_eq!(nearest.frame, Frame(99));
        assert_eq!(nearest.kind, SnapKind::Playhead);
    }
}
