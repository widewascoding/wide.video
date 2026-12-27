//! wide.video core: frame-accurate model, typed operations, and undo engine.

pub mod color;
pub mod diff;
pub mod engine;
pub mod keyframes;
pub mod library;
pub mod model;
pub mod motion;
pub mod operation;
pub mod snap;
pub mod srt;
pub mod time;

pub use color::{
    lookup_preset, lut_effect, lut_path_from_effect, presets, validate_lut_path, ColorGrade,
    ColorGradePreset, COLOR_GRADE_EFFECT_ID, COLOR_GRADE_SERVICE, LUT_EFFECT_ID,
    LUT_EFFECT_SERVICE, LUT_EXTENSIONS, LUT_FILE_PARAM,
};
pub use diff::{
    diff_projects, ClipDelta, ClipSnapshot, ProposalDiff, TrackDiff,
};
pub use engine::{Engine, EngineError};
pub use keyframes::{
    evaluate_keyframes, format_keyframe_string, parse_keyframe_string, split_keyframes,
    truncate_keyframes,
};
pub use library::{
    encode_keywords, metadata_from_extra, normalize_keywords, normalize_source_extra,
    parse_keywords, set_source_metadata, source_metadata, write_metadata, SourceMetadata,
    WIDEVIDEO_ADDED_PROPERTY, WIDEVIDEO_FAVORITE_PROPERTY, WIDEVIDEO_KEYWORDS_PROPERTY, MAX_KEYWORDS,
    MAX_KEYWORD_CHARS,
};
pub use motion::{
    lookup_motion_preset, motion_presets, Motion, MotionPreset, MOTION_EFFECT_ID,
    MOTION_EFFECT_SERVICE, MOTION_RECT_PARAM,
};
pub use model::{
    normalize_hex_color, resolve_marker_category, Clip, Effect, Guide, Interpolation, Keyframe,
    Marker, MarkerCategory, ModelError, ParamValue, Profile, Project, Sequence, Source, Title,
    Track, TrackKind, TrackMix, Transition, DEFAULT_MARKER_CATEGORY_COLORS, DEFAULT_TITLE_COLOR,
    DEFAULT_TITLE_FONT_SIZE, MAX_TITLE_FONT_SIZE, MAX_TITLE_TEXT_CHARS, MIN_TITLE_FONT_SIZE,
    MLT_TITLE_SERVICE,
};
pub use operation::{
    validate_speed_ramp, Applied, ClipMove, Operation, Proposal, Record, SpeedRampPoint,
    Transaction, SPEED_RAMP_MAX_POINTS, SPEED_RAMP_MIN_POINTS,
};
pub use snap::{nearest_snap, snap_points, SnapKind, SnapPoint, SnapQuery};
pub use srt::{format_srt, parse_srt, srt_timestamp, CaptionCue, SrtError};
pub use time::{Frame, FrameRate, TimeRange};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn fixture() -> Project {
        let mut project = Project::empty("Test", Profile::hd_1080p25());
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
                id: "clip-a".into(),
                source_id: Some("src-1".into()),
                resource: None,
                start: Frame(0),
                duration: Frame(100),
                source_in: Frame(0),
                speed: 1.0,
                effects: Vec::new(),
                label: Some("A".into()),
                color: None,
            }],
            effects: Vec::new(),
        });
        project
    }

    fn clip(id: &str, start: i64, duration: i64) -> Clip {
        Clip {
            id: id.into(),
            source_id: Some("src-1".into()),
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
    fn split_move_trim_undo_redo_roundtrip() {
        let mut engine = Engine::new(fixture()).unwrap();
        let before = engine.project().clone();

        let tx = Transaction::new(
            "Cut the intro",
            "human:editor",
            vec![
                Operation::SplitClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a".into(),
                    at: Frame(40),
                    new_clip_id: "clip-a-right".into(),
                },
                Operation::MoveClip {
                    from_track: "v1".into(),
                    clip_id: "clip-a-right".into(),
                    to_track: "v1".into(),
                    start: Frame(120),
                },
                Operation::TrimClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a-right".into(),
                    start: Frame(120),
                    duration: Frame(30),
                    source_in: Frame(50),
                },
            ],
        );
        let applied = engine.apply(tx).unwrap();
        assert_eq!(applied.revision, 1);
        let clips = &engine.project().sequence.tracks[0].clips;
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].id, "clip-a");
        assert_eq!(clips[0].duration, Frame(40));
        assert_eq!(clips[1].id, "clip-a-right");
        assert_eq!(clips[1].start, Frame(120));
        assert_eq!(clips[1].duration, Frame(30));
        assert_eq!(clips[1].source_in, Frame(50));

        engine.undo("ai:freecode").unwrap();
        assert_eq!(engine.project().sequence.tracks[0].clips.len(), 1);
        assert_eq!(engine.project().sequence.tracks[0].clips[0], before.sequence.tracks[0].clips[0]);
        assert_eq!(engine.project().revision, 2);

        engine.redo("human:editor").unwrap();
        let clips = &engine.project().sequence.tracks[0].clips;
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[1].start, Frame(120));
        assert_eq!(clips[1].duration, Frame(30));
        assert_eq!(engine.project().revision, 3);
    }

    #[test]
    fn failed_batch_rolls_back_completely() {
        let mut engine = Engine::new(fixture()).unwrap();
        let before = engine.project().clone();
        let tx = Transaction::new(
            "Bad overlap batch",
            "ai:freecode",
            vec![
                Operation::AddMarker {
                    marker: Marker {
                        id: "m1".into(),
                        frame: Frame(10),
                        text: "should not survive".into(),
                        color: None,
                        category: None,
                        duration: None,
                    },
                },
                Operation::AddClip {
                    track_id: "v1".into(),
                    clip: clip("clip-b", 50, 100),
                },
            ],
        );
        let err = engine.apply(tx).unwrap_err();
        assert!(err.to_string().contains("overlap"), "{err}");
        assert_eq!(engine.project(), &before);
        assert!(engine.undo_stack().is_empty());
    }

    #[test]
    fn stale_revision_and_proposals_do_not_mutate() {
        let mut engine = Engine::new(fixture()).unwrap();
        let mut tx = Transaction::new(
            "Add clip",
            "ai:freecode",
            vec![Operation::AddClip {
                track_id: "v1".into(),
                clip: clip("clip-b", 100, 50),
            }],
        );
        tx.base_revision = Some(0);
        let proposal = engine.propose(&tx);
        assert!(proposal.valid);
        assert!(!proposal.inverse_ops.is_empty());
        assert_eq!(engine.project().revision, 0);
        assert!(engine.project().sequence.tracks[0].clips.iter().all(|c| c.id != "clip-b"));
        assert_eq!(engine.undo_stack().len(), 0);

        engine.apply(tx.clone()).unwrap();
        let stale = engine.apply(tx).unwrap_err();
        assert_eq!(stale, EngineError::RevisionConflict { expected: 0, actual: 1 });
    }

    #[test]
    fn effects_markers_and_zone_are_transactional() {
        let effect = Effect {
            id: "fx-1".into(),
            service: "brightness".into(),
            params: BTreeMap::from([("start".into(), ParamValue::Number(1.0))]),
            keyframe_param: Some("level".into()),
            keyframes: vec![Keyframe {
                frame: Frame(0),
                value: 1.0,
                interpolation: Interpolation::Linear,
            }],
            disabled: false,
            in_range: None,
        };
        let mut engine = Engine::new(fixture()).unwrap();
        let tx = Transaction::new(
            "Look + notes",
            "ai:freecode",
            vec![
                Operation::AddEffect {
                    track_id: "v1".into(),
                    clip_id: Some("clip-a".into()),
                    effect,
                },
                Operation::AddMarker {
                    marker: Marker {
                        id: "m1".into(),
                        frame: Frame(25),
                        text: "tighten here".into(),
                        color: Some("#ff0000".into()),
                        category: Some("review".into()),
                        duration: None,
                    },
                },
                Operation::SetZone {
                    zone: Some(TimeRange::new(Frame(0), Frame(25))),
                },
            ],
        );
        engine.apply(tx).unwrap();
        assert_eq!(engine.project().sequence.tracks[0].clips[0].effects.len(), 1);
        assert_eq!(engine.project().markers.len(), 1);
        assert_eq!(engine.project().zone.unwrap().duration, Frame(25));
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks[0].clips[0].effects.len(), 0);
        assert_eq!(engine.project().markers.len(), 0);
        assert!(engine.project().zone.is_none());
    }

    #[test]
    fn bin_sources_are_added_removed_and_guarded() {
        let mut engine = Engine::new(fixture()).unwrap();
        let before = engine.project().bin.len();
        let source = Source {
            id: "s-new".into(),
            service: "avformat-novalidate".into(),
            resource: "media/clip.mp4".into(),
            length: Some(Frame(250)),
            caption: Some("clip".into()),
            hash: Some("abc".into()),
            extra: BTreeMap::new(),
            title: None,
        };
        engine
            .apply(Transaction::new(
                "import media",
                "human",
                vec![Operation::AddSource {
                    source: source.clone(),
                }],
            ))
            .unwrap();
        assert_eq!(engine.project().bin.len(), before + 1);
        assert_eq!(engine.project().bin.last().unwrap(), &source);

        // Duplicate ids and empty fields are rejected.
        for bad in [
            source.clone(),
            Source {
                id: "s-blank".into(),
                resource: "  ".into(),
                ..source.clone()
            },
            Source {
                id: "s-noservice".into(),
                service: String::new(),
                ..source.clone()
            },
        ] {
            let err = engine.apply(Transaction::new(
                "bad source",
                "human",
                vec![Operation::AddSource { source: bad }],
            ));
            assert!(err.is_err());
        }

        // Undo removes it again; redo puts it back at the same position.
        engine.undo("human").unwrap();
        assert_eq!(engine.project().bin.len(), before);
        engine.redo("human").unwrap();
        assert_eq!(engine.project().bin.len(), before + 1);

        // A clip referencing the source blocks removal...
        let clip = Clip {
            id: "clip-new".into(),
            source_id: Some("s-new".into()),
            resource: None,
            start: Frame(200),
            duration: Frame(50),
            source_in: Frame(0),
            speed: 1.0,
            effects: Vec::new(),
            label: None,
            color: None,
        };
        engine
            .apply(Transaction::new(
                "place clip",
                "human",
                vec![Operation::AddClip {
                    track_id: "v1".into(),
                    clip,
                }],
            ))
            .unwrap();
        let err = engine
            .apply(Transaction::new(
                "remove used source",
                "human",
                vec![Operation::RemoveSource {
                    source_id: "s-new".into(),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("in use by clip clip-new"));
        assert_eq!(engine.project().bin.len(), before + 1);

        // ...and once the clip is gone, removal and undo work in place.
        engine.undo("human").unwrap();
        engine
            .apply(Transaction::new(
                "remove source",
                "human",
                vec![Operation::RemoveSource {
                    source_id: "s-new".into(),
                }],
            ))
            .unwrap();
        assert!(engine.project().bin.iter().all(|s| s.id != "s-new"));
        engine.undo("human").unwrap();
        assert_eq!(engine.project().bin.last().unwrap().id, "s-new");
        let err = engine
            .apply(Transaction::new(
                "missing source",
                "human",
                vec![Operation::RemoveSource {
                    source_id: "nope".into(),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("source nope not found"));
    }

    #[test]
    fn removing_a_track_can_be_undone_in_place() {
        let mut engine = Engine::new(fixture()).unwrap();
        let tx = Transaction::new(
            "Remove V1",
            "human",
            vec![Operation::RemoveTrack { track_id: "v1".into() }],
        );
        engine.apply(tx).unwrap();
        assert!(engine.project().sequence.tracks.is_empty());
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks[0].id, "v1");
        assert_eq!(engine.project().sequence.tracks[0].clips[0].id, "clip-a");
    }

    #[test]
    fn empty_transaction_is_rejected() {
        let mut engine = Engine::new(fixture()).unwrap();
        let err = engine
            .apply(Transaction::new("Nothing", "human", Vec::new()))
            .unwrap_err();
        assert_eq!(err, EngineError::EmptyTransaction);
        assert_eq!(engine.project().revision, 0);
    }

    #[test]
    fn markers_resolve_categories_and_update_transactionally() {
        let mut project = fixture();
        project.marker_categories = MarkerCategory::defaults();
        let mut engine = Engine::new(project).unwrap();

        // No category/colour -> first category; range marker keeps duration.
        engine
            .apply(Transaction::new(
                "add default marker",
                "human",
                vec![Operation::AddMarker {
                    marker: Marker {
                        id: "m0".into(),
                        frame: Frame(10),
                        text: "start".into(),
                        color: None,
                        category: None,
                        duration: Some(Frame(15)),
                    },
                }],
            ))
            .unwrap();
        let m0 = &engine.project().markers[0];
        assert_eq!(m0.category.as_deref(), Some("Category 1"));
        assert_eq!(m0.color.as_deref(), Some("#9b59b6"));
        assert_eq!(m0.duration, Some(Frame(15)));

        // Unknown named category creates a new category entry.
        engine
            .apply(Transaction::new(
                "add review marker",
                "human",
                vec![Operation::AddMarker {
                    marker: Marker {
                        id: "m1".into(),
                        frame: Frame(5),
                        text: "review".into(),
                        color: Some("#ff0000".into()),
                        category: Some("Review".into()),
                        duration: None,
                    },
                }],
            ))
            .unwrap();
        assert_eq!(engine.project().markers.len(), 2);
        // Sorted by frame.
        assert_eq!(engine.project().markers[0].id, "m1");
        let review = engine
            .project()
            .marker_categories
            .iter()
            .find(|c| c.name == "Review")
            .expect("review category created");
        assert_eq!(review.index, 9);
        assert_eq!(review.color, "#ff0000");
        assert_eq!(engine.project().markers[0].category.as_deref(), Some("Review"));

        // Two markers at one frame are rejected and rolled back.
        let before = engine.project().clone();
        let err = engine
            .apply(Transaction::new(
                "duplicate frame",
                "human",
                vec![Operation::AddMarker {
                    marker: Marker {
                        id: "m2".into(),
                        frame: Frame(5),
                        text: "clash".into(),
                        color: None,
                        category: None,
                        duration: None,
                    },
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("invalid marker"), "{err}");
        assert_eq!(engine.project(), &before);

        // Update moves the marker and keeps its identity; undo restores it.
        let mut moved = engine.project().markers[0].clone();
        moved.frame = Frame(40);
        moved.text = "moved".into();
        engine
            .apply(Transaction::new(
                "move marker",
                "human",
                vec![Operation::UpdateMarker { marker: moved }],
            ))
            .unwrap();
        assert_eq!(engine.project().markers[0].id, "m0");
        assert_eq!(engine.project().markers[1].id, "m1");
        assert_eq!(engine.project().markers[1].frame, Frame(40));
        assert_eq!(engine.project().markers[1].text, "moved");
        engine.undo("human").unwrap();
        assert_eq!(engine.project().markers[0].id, "m1");
        assert_eq!(engine.project().markers[0].frame, Frame(5));
        assert_eq!(engine.project().markers[0].text, "review");
    }

    fn sequenced_engine(tracks: Vec<Track>) -> Engine {
        let mut project = Project::empty("Seq", Profile::hd_1080p25());
        project.bin.push(Source {
            id: "src-1".into(),
            service: "avformat".into(),
            resource: "clip.mp4".into(),
            length: Some(Frame(2000)),
            caption: None,
            hash: None,
            extra: BTreeMap::new(),
            title: None,
        });
        project.sequence.tracks = tracks;
        Engine::new(project).unwrap()
    }

    fn track_with(id: &str, clips: Vec<Clip>) -> Track {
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

    fn span(engine: &Engine, track: &str) -> Vec<(String, i64, i64)> {
        engine
            .project()
            .sequence
            .track(track)
            .unwrap()
            .clips
            .iter()
            .map(|c| (c.id.clone(), c.start.get(), c.duration.get()))
            .collect()
    }

    #[test]
    fn lift_and_extract_ripple_only_the_edited_track_and_undo() {
        let mut engine = sequenced_engine(vec![
            track_with("v1", vec![clip("a", 0, 100), clip("b", 150, 100), clip("c", 300, 100)]),
            track_with("v2", vec![clip("d", 300, 50)]),
        ]);
        let original = engine.project().clone();

        engine
            .apply(Transaction::new(
                "lift b",
                "human",
                vec![Operation::LiftClip {
                    track_id: "v1".into(),
                    clip_id: "b".into(),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![("a".into(), 0, 100), ("c".into(), 300, 100)]
        );

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);

        engine
            .apply(Transaction::new(
                "extract b",
                "human",
                vec![Operation::ExtractClip {
                    track_id: "v1".into(),
                    clip_id: "b".into(),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![("a".into(), 0, 100), ("c".into(), 200, 100)]
        );
        // Other tracks are not rippled.
        assert_eq!(span(&engine, "v2"), vec![("d".into(), 300, 50)]);

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);
        assert_eq!(span(&engine, "v1")[1], ("b".into(), 150, 100));

        engine.redo("human").unwrap();
        assert_eq!(span(&engine, "v1"), vec![("a".into(), 0, 100), ("c".into(), 200, 100)]);
        engine.undo("human").unwrap();

        // Extracting several clips in one transaction is an atomic batch.
        engine
            .apply(Transaction::new(
                "extract a and b",
                "human",
                vec![
                    Operation::ExtractClip {
                        track_id: "v1".into(),
                        clip_id: "a".into(),
                    },
                    Operation::ExtractClip {
                        track_id: "v1".into(),
                        clip_id: "b".into(),
                    },
                ],
            ))
            .unwrap();
        assert_eq!(span(&engine, "v1"), vec![("c".into(), 100, 100)]);
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);
    }

    #[test]
    fn move_clips_moves_a_group_atomically_and_undoes() {
        let mut engine = sequenced_engine(vec![
            track_with("v1", vec![clip("a", 0, 100), clip("b", 100, 100), clip("c", 300, 100)]),
            track_with("v2", vec![clip("d", 0, 50)]),
        ]);
        let original = engine.project().clone();

        // Move the two adjacent clips right by 100 together: sequential
        // MoveClip operations would overlap transitively, but the batch lifts
        // every clip first. `d` also moves from v2 onto v1 in the same batch.
        engine
            .apply(Transaction::new(
                "box move",
                "human",
                vec![Operation::MoveClips {
                    moves: vec![
                        ClipMove {
                            from_track: "v1".into(),
                            clip_id: "a".into(),
                            to_track: "v1".into(),
                            start: Frame(100),
                        },
                        ClipMove {
                            from_track: "v1".into(),
                            clip_id: "b".into(),
                            to_track: "v1".into(),
                            start: Frame(200),
                        },
                        ClipMove {
                            from_track: "v2".into(),
                            clip_id: "d".into(),
                            to_track: "v1".into(),
                            start: Frame(500),
                        },
                    ],
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![
                ("a".into(), 100, 100),
                ("b".into(), 200, 100),
                ("c".into(), 300, 100),
                ("d".into(), 500, 50)
            ]
        );
        assert!(span(&engine, "v2").is_empty());

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);
        engine.redo("human").unwrap();
        assert_eq!(span(&engine, "v1")[0], ("a".into(), 100, 100));
        assert_eq!(span(&engine, "v1")[3], ("d".into(), 500, 50));
        assert!(span(&engine, "v2").is_empty());

        // Rejected batches leave both the sequence and the revision untouched.
        let before_failed = engine.project().clone();
        let err = engine
            .apply(Transaction::new(
                "overlapping group",
                "human",
                vec![Operation::MoveClips {
                    moves: vec![
                        ClipMove {
                            from_track: "v1".into(),
                            clip_id: "a".into(),
                            to_track: "v1".into(),
                            start: Frame(100),
                        },
                        ClipMove {
                            from_track: "v1".into(),
                            clip_id: "b".into(),
                            to_track: "v1".into(),
                            start: Frame(100),
                        },
                    ],
                }],
            ))
            .unwrap_err();
        assert!(matches!(err, EngineError::InvalidOperation(_)));
        assert_eq!(engine.project().sequence, before_failed.sequence);
        assert_eq!(engine.project().revision, before_failed.revision);

        // An empty batch and a clip listed twice are both invalid.
        assert!(engine
            .apply(Transaction::new(
                "empty",
                "human",
                vec![Operation::MoveClips { moves: vec![] }],
            ))
            .is_err());
        assert!(engine
            .apply(Transaction::new(
                "twice",
                "human",
                vec![Operation::MoveClips {
                    moves: vec![
                        ClipMove {
                            from_track: "v1".into(),
                            clip_id: "a".into(),
                            to_track: "v1".into(),
                            start: Frame(100),
                        },
                        ClipMove {
                            from_track: "v1".into(),
                            clip_id: "a".into(),
                            to_track: "v1".into(),
                            start: Frame(250),
                        },
                    ],
                }],
            ))
            .is_err());
        assert_eq!(engine.project().sequence, before_failed.sequence);
        assert_eq!(engine.project().revision, before_failed.revision);

        // A locked destination track rejects the batch without moving anything.
        engine
            .apply(Transaction::new(
                "lock v2",
                "human",
                vec![Operation::SetTrackState {
                    track_id: "v2".into(),
                    muted: None,
                    hidden: None,
                    locked: Some(true),
                }],
            ))
            .unwrap();
        let before_locked = engine.project().clone();
        let err = engine
            .apply(Transaction::new(
                "into locked",
                "human",
                vec![Operation::MoveClips {
                    moves: vec![ClipMove {
                        from_track: "v1".into(),
                        clip_id: "a".into(),
                        to_track: "v2".into(),
                        start: Frame(0),
                    }],
                }],
            ))
            .unwrap_err();
        assert!(matches!(err, EngineError::InvalidOperation(_)));
        assert_eq!(engine.project().sequence, before_locked.sequence);
        assert_eq!(engine.project().revision, before_locked.revision);
    }

    #[test]
    fn ripple_trim_moves_following_clips_by_the_end_delta_and_undoes() {
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![clip("a", 0, 100), clip("b", 150, 100), clip("c", 300, 50)],
        )]);
        let original = engine.project().clone();

        engine
            .apply(Transaction::new(
                "shorten a",
                "human",
                vec![Operation::RippleTrimClip {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    start: Frame(0),
                    duration: Frame(60),
                    source_in: Frame(0),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![("a".into(), 0, 60), ("b".into(), 110, 100), ("c".into(), 260, 50)]
        );
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);

        // Extending the end pushes following clips right, still gap-free.
        engine
            .apply(Transaction::new(
                "lengthen a",
                "human",
                vec![Operation::RippleTrimClip {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    start: Frame(0),
                    duration: Frame(120),
                    source_in: Frame(0),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![("a".into(), 0, 120), ("b".into(), 170, 100), ("c".into(), 320, 50)]
        );
        engine.undo("human").unwrap();

        // Extending the start into the previous clip is still rejected.
        let before = engine.project().clone();
        let err = engine
            .apply(Transaction::new(
                "overlap previous",
                "human",
                vec![Operation::RippleTrimClip {
                    track_id: "v1".into(),
                    clip_id: "b".into(),
                    start: Frame(40),
                    duration: Frame(210),
                    source_in: Frame(0),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("overlap"), "{err}");
        assert_eq!(engine.project(), &before);
    }

    #[test]
    fn insert_clip_splits_straddler_shifts_right_and_roundtrips() {
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![clip("a", 0, 100), clip("b", 100, 100)],
        )]);
        let original = engine.project().clone();

        engine
            .apply(Transaction::new(
                "insert x",
                "human",
                vec![Operation::InsertClip {
                    track_id: "v1".into(),
                    clip: clip("x", 50, 30),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![
                ("a".into(), 0, 50),
                ("x".into(), 50, 30),
                ("a-split-50".into(), 80, 50),
                ("b".into(), 130, 100),
            ]
        );
        let right = engine.project().sequence.track("v1").unwrap().clips[2].clone();
        assert_eq!(right.source_in, Frame(50));
        assert_eq!(right.effects.len(), 0);

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);

        engine.redo("human").unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![
                ("a".into(), 0, 50),
                ("x".into(), 50, 30),
                ("a-split-50".into(), 80, 50),
                ("b".into(), 130, 100),
            ]
        );
        engine.undo("human").unwrap();

        // Insert at a clip boundary needs no split: everything shifts right.
        engine
            .apply(Transaction::new(
                "insert y at start",
                "human",
                vec![Operation::InsertClip {
                    track_id: "v1".into(),
                    clip: clip("y", 0, 10),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![
                ("y".into(), 0, 10),
                ("a".into(), 10, 100),
                ("b".into(), 110, 100),
            ]
        );
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);
    }

    #[test]
    fn overwrite_trims_removes_fully_covered_and_roundtrips() {
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![
                clip("a", 0, 20),
                clip("b", 30, 30),
                clip("c", 70, 50),
                clip("d", 130, 70),
            ],
        )]);
        let original = engine.project().clone();

        engine
            .apply(Transaction::new(
                "overwrite range",
                "human",
                vec![Operation::OverwriteClip {
                    track_id: "v1".into(),
                    clip: clip("x", 10, 150),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![("a".into(), 0, 10), ("x".into(), 10, 150), ("d".into(), 160, 40)]
        );
        let d = &engine.project().sequence.track("v1").unwrap().clips[2];
        assert_eq!(d.source_in, Frame(30));

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);

        engine.redo("human").unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![("a".into(), 0, 10), ("x".into(), 10, 150), ("d".into(), 160, 40)]
        );
        engine.undo("human").unwrap();
    }

    #[test]
    fn overwrite_inside_a_single_clip_splits_it_and_undoes() {
        let mut engine = sequenced_engine(vec![track_with("v1", vec![clip("a", 0, 200)])]);
        let original = engine.project().clone();
        engine
            .apply(Transaction::new(
                "overwrite middle",
                "human",
                vec![Operation::OverwriteClip {
                    track_id: "v1".into(),
                    clip: clip("x", 50, 70),
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![
                ("a".into(), 0, 50),
                ("x".into(), 50, 70),
                ("a-split-120".into(), 120, 80),
            ]
        );
        let right = &engine.project().sequence.track("v1").unwrap().clips[2];
        assert_eq!(right.source_in, Frame(120));

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);
        engine.redo("human").unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![
                ("a".into(), 0, 50),
                ("x".into(), 50, 70),
                ("a-split-120".into(), 120, 80),
            ]
        );
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);
    }

    #[test]
    fn duplicate_clip_copies_effects_with_fresh_ids_and_undoes() {
        let mut project = fixture();
        project.sequence.tracks[0].clips[0].effects.push(Effect {
            id: "fx-1".into(),
            service: "brightness".into(),
            params: BTreeMap::new(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: None,
        });
        let mut engine = Engine::new(project).unwrap();
        let original = engine.project().clone();
        engine
            .apply(Transaction::new(
                "duplicate a",
                "human",
                vec![Operation::DuplicateClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a".into(),
                    new_clip_id: "copy".into(),
                    to_track: None,
                    start: None,
                }],
            ))
            .unwrap();
        assert_eq!(
            span(&engine, "v1"),
            vec![("clip-a".into(), 0, 100), ("copy".into(), 100, 100)]
        );
        let copy = &engine.project().sequence.track("v1").unwrap().clips[1];
        assert_eq!(copy.effects.len(), 1);
        assert_eq!(copy.effects[0].id, "copy-fx1");
        assert_eq!(copy.effects[0].service, "brightness");
        // Original effect id is untouched.
        assert_eq!(
            engine.project().sequence.track("v1").unwrap().clips[0].effects[0].id,
            "fx-1"
        );

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence, original.sequence);
        engine.redo("human").unwrap();
        let copy = &engine.project().sequence.track("v1").unwrap().clips[1];
        assert_eq!(copy.effects[0].id, "copy-fx1");
        engine.undo("human").unwrap();

        // Duplicating onto another track defaults to the original start.
        engine
            .apply(Transaction::new(
                "add v2",
                "human",
                vec![Operation::AddTrack {
                    track: track_with("v2", Vec::new()),
                }],
            ))
            .unwrap();
        engine
            .apply(Transaction::new(
                "copy to v2",
                "human",
                vec![Operation::DuplicateClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a".into(),
                    new_clip_id: "copy-v2".into(),
                    to_track: Some("v2".into()),
                    start: None,
                }],
            ))
            .unwrap();
        assert_eq!(span(&engine, "v2"), vec![("copy-v2".into(), 0, 100)]);
    }

    #[test]
    fn track_state_lock_reorder_and_transitions_are_transactional() {
        let mut engine = sequenced_engine(vec![
            track_with("v1", vec![clip("a", 0, 100)]),
            track_with("v2", Vec::new()),
        ]);
        let transition = Transition {
            id: "tr-1".into(),
            service: "luma".into(),
            from_track: Some("v1".into()),
            to_track: "v2".into(),
            params: BTreeMap::from([("kdenlive_id".into(), ParamValue::Text("dissolve".into()))]),
            disabled: false,
        };
        engine
            .apply(Transaction::new(
                "add transition",
                "human",
                vec![Operation::AddTransition {
                    transition: transition.clone(),
                }],
            ))
            .unwrap();
        assert_eq!(engine.project().sequence.transitions, vec![transition.clone()]);

        // Update a transition in place; id stays, service/tracks/params/disabled
        // change; undo restores the previous definition; bad edits are atomic.
        let updated = Transition {
            id: "tr-1".into(),
            service: "mix".into(),
            from_track: None,
            to_track: "v1".into(),
            params: BTreeMap::from([("always_active".into(), ParamValue::Number(1.0))]),
            disabled: true,
        };
        engine
            .apply(Transaction::new(
                "update transition",
                "human",
                vec![Operation::UpdateTransition {
                    transition: updated.clone(),
                }],
            ))
            .unwrap();
        assert_eq!(engine.project().sequence.transitions, vec![updated.clone()]);
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.transitions, vec![transition.clone()]);
        engine.redo("human").unwrap();
        assert_eq!(engine.project().sequence.transitions, vec![updated.clone()]);
        let before_bad = engine.project().clone();
        let mut bad = updated.clone();
        bad.to_track = "missing".into();
        let err = engine
            .apply(Transaction::new(
                "bad transition track",
                "human",
                vec![Operation::UpdateTransition { transition: bad }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("unknown track"), "{err}");
        let mut bad = updated.clone();
        bad.service = "  ".into();
        assert!(engine
            .apply(Transaction::new(
                "empty transition service",
                "human",
                vec![Operation::UpdateTransition { transition: bad }],
            ))
            .is_err());
        let missing = Transition {
            id: "tr-missing".into(),
            ..updated.clone()
        };
        assert!(engine
            .apply(Transaction::new(
                "missing transition",
                "human",
                vec![Operation::UpdateTransition { transition: missing }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before_bad);
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.transitions, vec![transition.clone()]);

        // Reorder v1 after v2 and back.
        engine
            .apply(Transaction::new(
                "reorder",
                "human",
                vec![Operation::ReorderTrack {
                    track_id: "v1".into(),
                    to_index: 1,
                }],
            ))
            .unwrap();
        let order: Vec<&str> = engine
            .project()
            .sequence
            .tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(order, vec!["v2", "v1"]);
        engine.undo("human").unwrap();
        let order: Vec<&str> = engine
            .project()
            .sequence
            .tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(order, vec!["v1", "v2"]);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "bad reorder",
                "human",
                vec![Operation::ReorderTrack {
                    track_id: "v1".into(),
                    to_index: 9,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);

        // Track flags round-trip, and a locked track rejects clip edits.
        engine
            .apply(Transaction::new(
                "state",
                "human",
                vec![Operation::SetTrackState {
                    track_id: "v1".into(),
                    muted: Some(true),
                    hidden: Some(true),
                    locked: Some(true),
                }],
            ))
            .unwrap();
        let v1 = engine.project().sequence.track("v1").unwrap();
        assert!(v1.muted && v1.hidden && v1.locked);
        let before_lock = engine.project().clone();
        let err = engine
            .apply(Transaction::new(
                "edit locked",
                "human",
                vec![Operation::RemoveClip {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("locked"), "{err}");
        let err = engine
            .apply(Transaction::new(
                "extract locked",
                "human",
                vec![Operation::ExtractClip {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("locked"), "{err}");
        assert_eq!(engine.project(), &before_lock);

        engine
            .apply(Transaction::new(
                "empty state",
                "human",
                vec![Operation::SetTrackState {
                    track_id: "v1".into(),
                    muted: None,
                    hidden: None,
                    locked: None,
                }],
            ))
            .unwrap_err();

        // Removing the track also drops its transition; undo restores both.
        engine
            .apply(Transaction::new(
                "remove v1",
                "human",
                vec![Operation::RemoveTrack { track_id: "v1".into() }],
            ))
            .unwrap();
        assert!(engine.project().sequence.transitions.is_empty());
        assert_eq!(engine.project().sequence.tracks.len(), 1);
        engine.undo("human").unwrap();
        assert_eq!(
            engine.project().sequence.tracks[0].id, "v1", 
        );
        assert_eq!(engine.project().sequence.transitions, vec![transition]);
        engine.undo("human").unwrap();
        let v1 = engine.project().sequence.track("v1").unwrap();
        assert!(!v1.muted && !v1.hidden && !v1.locked);
    }

    #[test]
    fn track_mix_updates_audio_tracks_and_undoes() {
        let mut audio = track_with("a1", vec![clip("music", 0, 100)]);
        audio.kind = TrackKind::Audio;
        let mut engine = sequenced_engine(vec![track_with("v1", vec![clip("a", 0, 100)]), audio]);
        assert!(engine.project().track_mix.is_empty());
        engine
            .apply(Transaction::new(
                "fader",
                "human",
                vec![Operation::SetTrackMix {
                    track_id: "a1".into(),
                    gain_db: Some(-6.0),
                    pan: None,
                }],
            ))
            .unwrap();
        let mix = engine.project().track_mix.get("a1").copied().unwrap();
        assert_eq!(mix.gain_db, -6.0);
        assert_eq!(mix.pan, 0.0);
        engine
            .apply(Transaction::new(
                "pan",
                "human",
                vec![Operation::SetTrackMix {
                    track_id: "a1".into(),
                    gain_db: None,
                    pan: Some(0.5),
                }],
            ))
            .unwrap();
        let mix = engine.project().track_mix.get("a1").copied().unwrap();
        assert_eq!(mix.gain_db, -6.0);
        assert_eq!(mix.pan, 0.5);
        engine.undo("human").unwrap();
        let mix = engine.project().track_mix.get("a1").copied().unwrap();
        assert_eq!(mix.gain_db, -6.0);
        assert_eq!(mix.pan, 0.0);
        engine.undo("human").unwrap();
        assert!(engine.project().track_mix.is_empty());
        engine.redo("human").unwrap();
        assert_eq!(engine.project().track_mix.get("a1").unwrap().gain_db, -6.0);

        // Setting both fields back to defaults removes the entry; undo brings
        // the previous non-default value back.
        engine
            .apply(Transaction::new(
                "reset",
                "human",
                vec![Operation::SetTrackMix {
                    track_id: "a1".into(),
                    gain_db: Some(0.0),
                    pan: Some(0.0),
                }],
            ))
            .unwrap();
        assert!(engine.project().track_mix.is_empty());
        engine.undo("human").unwrap();
        assert_eq!(engine.project().track_mix.get("a1").unwrap().gain_db, -6.0);

        let before = engine.project().clone();
        let bad_ops = vec![
            Operation::SetTrackMix {
                track_id: "v1".into(),
                gain_db: Some(-3.0),
                pan: None,
            },
            Operation::SetTrackMix {
                track_id: "a1".into(),
                gain_db: Some(30.0),
                pan: None,
            },
            Operation::SetTrackMix {
                track_id: "a1".into(),
                gain_db: None,
                pan: Some(1.5),
            },
            Operation::SetTrackMix {
                track_id: "a1".into(),
                gain_db: None,
                pan: None,
            },
            Operation::SetTrackMix {
                track_id: "missing".into(),
                gain_db: Some(-3.0),
                pan: None,
            },
        ];
        for op in bad_ops {
            assert!(engine
                .apply(Transaction::new("bad mix", "human", vec![op]))
                .is_err());
            assert_eq!(engine.project(), &before);
        }
        // Model validation rejects an out-of-range persisted mix.
        let mut invalid = engine.project().clone();
        invalid.track_mix.get_mut("a1").unwrap().pan = 2.0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn clip_speed_rescales_duration_and_source_in_and_undoes() {
        let mut first = clip("a", 0, 100);
        first.source_in = Frame(20);
        let mut generated = clip("gen", 300, 40);
        generated.source_id = None;
        generated.resource = Some("mlt:producer0".into());
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![first, clip("b", 150, 50), generated],
        )]);

        engine
            .apply(Transaction::new(
                "2x",
                "human",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    speed: 2.0,
                }],
            ))
            .unwrap();
        let a = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(a.speed, 2.0);
        assert_eq!(a.duration, Frame(50));
        assert_eq!(a.source_in, Frame(10));
        assert_eq!(a.start, Frame(0));

        // Undo restores speed, duration and source_in exactly.
        engine.undo("human").unwrap();
        let a = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(a.speed, 1.0);
        assert_eq!(a.duration, Frame(100));
        assert_eq!(a.source_in, Frame(20));
        engine.redo("human").unwrap();
        let a = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(a.duration, Frame(50));

        // Slowing from 2x to 0.5x quadruples the clip to 200 frames, which
        // would overlap clip b at 150: rejected and state left untouched.
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "slow",
                "human",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    speed: 0.5,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);

        // Move b out of the way and slow down: duration 200, source_in 40.
        engine
            .apply(Transaction::new(
                "move b",
                "human",
                vec![Operation::MoveClip {
                    from_track: "v1".into(),
                    clip_id: "b".into(),
                    to_track: "v1".into(),
                    start: Frame(400),
                }],
            ))
            .unwrap();
        engine
            .apply(Transaction::new(
                "slow",
                "human",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    speed: 0.5,
                }],
            ))
            .unwrap();
        let a = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(a.speed, 0.5);
        assert_eq!(a.duration, Frame(200));
        assert_eq!(a.source_in, Frame(40));

        // Invalid changes are rejected atomically.
        let before = engine.project().clone();
        let bad_ops = vec![
            Operation::SetClipSpeed {
                track_id: "v1".into(),
                clip_id: "a".into(),
                speed: 0.0,
            },
            Operation::SetClipSpeed {
                track_id: "v1".into(),
                clip_id: "a".into(),
                speed: 20.5,
            },
            Operation::SetClipSpeed {
                track_id: "v1".into(),
                clip_id: "a".into(),
                speed: f64::NAN,
            },
            Operation::SetClipSpeed {
                track_id: "v1".into(),
                clip_id: "a".into(),
                speed: 0.5,
            },
            Operation::SetClipSpeed {
                track_id: "v1".into(),
                clip_id: "gen".into(),
                speed: 2.0,
            },
            Operation::SetClipSpeed {
                track_id: "v1".into(),
                clip_id: "missing".into(),
                speed: 2.0,
            },
        ];
        for op in bad_ops {
            assert!(engine
                .apply(Transaction::new("bad speed", "human", vec![op]))
                .is_err());
            assert_eq!(engine.project(), &before);
        }
        // A clip whose speed would collapse below one frame is refused: 0.01x
        // on a 1-frame clip gives a tiny duration, and 20x on 1 frame rounds to 0.
        let mut tiny = clip("tiny", 0, 1);
        tiny.speed = 1.0;
        let mut engine = sequenced_engine(vec![track_with("v1", vec![tiny])]);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "too fast",
                "human",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: "tiny".into(),
                    speed: 20.0,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);
        // Model validation rejects out-of-range persisted speeds.
        let mut invalid = engine.project().clone();
        invalid.sequence.tracks[0].clips[0].speed = 25.0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn clip_speed_ramp_splits_into_gapless_segments_and_undoes() {
        let mut first = clip("a", 0, 100);
        first.source_in = Frame(20);
        // An effect limited to the clip's first 40 output frames (40 source
        // frames) must stay on the first ramp segment, stretched to the 80
        // output frames that half takes at 0.5x, and be dropped from the
        // second (which starts past its source range).
        first.effects.push(Effect {
            id: "fx-range".into(),
            service: "brightness".into(),
            params: BTreeMap::new(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: Some(TimeRange::new(Frame(0), Frame(40))),
        });
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![first, clip("b", 300, 50)],
        )]);
        let ramp = vec![
            SpeedRampPoint {
                at: 0.0,
                speed: 0.5,
            },
            SpeedRampPoint {
                at: 0.5,
                speed: 2.0,
            },
        ];
        engine
            .apply(Transaction::new(
                "ramp",
                "human",
                vec![Operation::SetClipSpeedRamp {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    points: ramp.clone(),
                }],
            ))
            .unwrap();
        let clips = &engine.project().sequence.track("v1").unwrap().clips;
        assert_eq!(clips.len(), 3);
        // First half of the 100 source frames at 0.5x: 100 output frames,
        // source_in = 20 / 0.5 = 40, keeping the clip id.
        assert_eq!(clips[0].id, "a");
        assert_eq!(clips[0].speed, 0.5);
        assert_eq!(clips[0].duration, Frame(100));
        assert_eq!(clips[0].source_in, Frame(40));
        assert_eq!(clips[0].start, Frame(0));
        // Second half at 2x: 25 output frames, source_in = (20 + 50) / 2 = 35.
        assert_eq!(clips[1].id, "a-ramp2");
        assert_eq!(clips[1].speed, 2.0);
        assert_eq!(clips[1].duration, Frame(25));
        assert_eq!(clips[1].source_in, Frame(35));
        assert_eq!(clips[1].start, Frame(100));
        assert_eq!(clips[1].end(), Frame(125));
        // The range-limited effect stays on segment 1 only (segment 2 starts
        // at output frame 100, beyond the effect's source range).
        assert_eq!(clips[0].effects.len(), 1);
        assert_eq!(clips[0].effects[0].id, "fx-range");
        assert_eq!(
            clips[0].effects[0].in_range,
            Some(TimeRange::new(Frame(0), Frame(80)))
        );
        assert!(clips[1].effects.is_empty(), "{:?}", clips[1].effects);

        // Undo restores the single clip exactly; redo recreates the ramp.
        engine.undo("human").unwrap();
        let clips = &engine.project().sequence.track("v1").unwrap().clips;
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].id, "a");
        assert_eq!(clips[0].speed, 1.0);
        assert_eq!(clips[0].duration, Frame(100));
        assert_eq!(clips[0].source_in, Frame(20));
        engine.redo("human").unwrap();
        let clips = &engine.project().sequence.track("v1").unwrap().clips;
        assert_eq!(clips.len(), 3);
        assert_eq!(clips[1].id, "a-ramp2");

        // A three-step ramp on a fresh clip yields three segments with
        // strictly increasing ids and gapless starts.
        let mut three = clip("a", 0, 100);
        three.source_in = Frame(20);
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![three, clip("b", 300, 50)],
        )]);
        engine
            .apply(Transaction::new(
                "ramp 3",
                "human",
                vec![Operation::SetClipSpeedRamp {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    points: vec![
                        SpeedRampPoint {
                            at: 0.0,
                            speed: 0.5,
                        },
                        SpeedRampPoint {
                            at: 0.25,
                            speed: 1.0,
                        },
                        SpeedRampPoint {
                            at: 0.5,
                            speed: 2.0,
                        },
                    ],
                }],
            ))
            .unwrap();
        let clips = &engine.project().sequence.track("v1").unwrap().clips;
        assert_eq!(clips.len(), 4);
        assert_eq!(clips[0].id, "a");
        assert_eq!(clips[0].duration, Frame(50));
        assert_eq!(clips[1].id, "a-ramp2");
        assert_eq!(clips[1].duration, Frame(25));
        assert_eq!(clips[1].start, Frame(50));
        assert_eq!(clips[2].id, "a-ramp3");
        assert_eq!(clips[2].duration, Frame(25));
        assert_eq!(clips[2].start, Frame(75));
        assert_eq!(clips[2].end(), Frame(100));

        // Invalid ramps are rejected atomically.
        let before = engine.project().clone();
        let bad_ramps = vec![
            vec![SpeedRampPoint {
                at: 0.0,
                speed: 1.0,
            }],
            vec![
                SpeedRampPoint {
                    at: 0.25,
                    speed: 1.0,
                },
                SpeedRampPoint {
                    at: 0.5,
                    speed: 2.0,
                },
            ],
            vec![
                SpeedRampPoint {
                    at: 0.0,
                    speed: 1.0,
                },
                SpeedRampPoint {
                    at: 0.0,
                    speed: 2.0,
                },
            ],
            vec![
                SpeedRampPoint {
                    at: 0.0,
                    speed: 0.0,
                },
                SpeedRampPoint {
                    at: 0.5,
                    speed: 2.0,
                },
            ],
            vec![
                SpeedRampPoint {
                    at: 0.0,
                    speed: 1.0,
                },
                SpeedRampPoint {
                    at: 1.0,
                    speed: 2.0,
                },
            ],
        ];
        for points in bad_ramps {
            assert!(engine
                .apply(Transaction::new(
                    "bad ramp",
                    "human",
                    vec![Operation::SetClipSpeedRamp {
                        track_id: "v1".into(),
                        clip_id: "a".into(),
                        points,
                    }],
                ))
                .is_err());
            assert_eq!(engine.project(), &before);
        }

        // A ramp that would lengthen into the next clip is rejected.
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![clip("a", 0, 100), clip("c", 120, 20)],
        )]);
        let before = engine.project().clone();
        let err = engine
            .apply(Transaction::new(
                "overlap",
                "human",
                vec![Operation::SetClipSpeedRamp {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    points: ramp.clone(),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("would overlap"), "{err}");
        assert_eq!(engine.project(), &before);

        // Generated clips cannot be speed-ramped.
        let mut generated = clip("gen", 0, 40);
        generated.source_id = None;
        generated.resource = Some("mlt:producer0".into());
        let mut engine = sequenced_engine(vec![track_with("v1", vec![generated])]);
        let err = engine
            .apply(Transaction::new(
                "generated",
                "human",
                vec![Operation::SetClipSpeedRamp {
                    track_id: "v1".into(),
                    clip_id: "gen".into(),
                    points: ramp,
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not backed by a bin source"), "{err}");
    }

    #[test]
    fn graded_motion_and_lut_effects_get_unique_ids_across_clips() {
        use crate::color::{ColorGrade, COLOR_GRADE_SERVICE};
        use crate::motion::Motion;
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![clip("a", 0, 50), clip("b", 50, 50), clip("c", 100, 50)],
        )]);
        let grade = ColorGrade {
            lift: [0.02, 0.0, 0.0],
            gamma: [1.02, 1.0, 1.0],
            gain: [1.08, 1.0, 1.0],
        };
        let motion = Motion {
            zoom: 1.25,
            center_x: 0.5,
            center_y: 0.5,
        };
        let mut ops = Vec::new();
        for (index, clip_id) in ["a", "b", "c"].iter().enumerate() {
            ops.push(Operation::SetClipGrade {
                track_id: "v1".into(),
                clip_id: (*clip_id).into(),
                grade,
            });
            ops.push(Operation::SetClipMotion {
                track_id: "v1".into(),
                clip_id: (*clip_id).into(),
                motion,
            });
            ops.push(Operation::SetClipLut {
                track_id: "v1".into(),
                clip_id: (*clip_id).into(),
                path: format!("C:/luts/shot{index}.cube"),
            });
        }
        engine
            .apply(Transaction::new("grade all", "human", ops))
            .unwrap();
        let project = engine.project();
        project.validate().unwrap();
        let mut ids: Vec<String> = project.sequence.tracks[0]
            .clips
            .iter()
            .flat_map(|clip| clip.effects.iter().map(|fx| fx.id.clone()))
            .collect();
        let total = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(total, 9);
        assert_eq!(ids.len(), 9, "effect ids must be unique: {ids:?}");
        let clips = &project.sequence.tracks[0].clips;
        assert_eq!(clips[0].effects[0].id, "grade-lgg");
        assert_eq!(clips[0].effects[1].id, "motion-qtblend");
        assert_eq!(clips[0].effects[2].id, "grade-lut");
        assert_ne!(clips[1].effects[0].id, clips[0].effects[0].id);
        assert!(clips[1].effects[0].id.starts_with("grade-lgg-"));
        // Updating the second clip's grade keeps its own effect id and swaps
        // only the parameters; neutral clears it.
        let cooler = ColorGrade {
            lift: [0.0, 0.0, 0.0],
            gamma: [1.0, 1.0, 1.0],
            gain: [1.0, 1.0, 1.1],
        };
        let previous_id = clips[1].effects[0].id.clone();
        engine
            .apply(Transaction::new(
                "update b",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "v1".into(),
                    clip_id: "b".into(),
                    grade: cooler,
                }],
            ))
            .unwrap();
        let project = engine.project();
        project.validate().unwrap();
        let b = &project.sequence.tracks[0].clips[1];
        assert_eq!(b.effects[0].id, previous_id);
        assert_eq!(b.effects[0].service, COLOR_GRADE_SERVICE);
        assert_eq!(ColorGrade::from_effect(&b.effects[0]), Some(cooler));
        engine
            .apply(Transaction::new(
                "clear a",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    grade: ColorGrade::neutral(),
                }],
            ))
            .unwrap();
        assert!(engine.project().sequence.tracks[0].clips[0]
            .effects
            .iter()
            .all(|fx| fx.service != COLOR_GRADE_SERVICE));
        engine.project().validate().unwrap();
    }

    #[test]
    fn color_grade_sets_updates_resets_and_undoes() {
        use crate::color::{lookup_preset, presets, COLOR_GRADE_EFFECT_ID, COLOR_GRADE_SERVICE};
        let mut audio = track_with("a1", vec![clip("a", 0, 100)]);
        audio.kind = TrackKind::Audio;
        let mut engine = sequenced_engine(vec![
            track_with("v1", vec![clip("v", 0, 100)]),
            track_with("v2", vec![clip("plain", 0, 100)]),
            audio,
        ]);
        let warm = ColorGrade {
            lift: [0.02, 0.01, 0.0],
            gamma: [1.02, 1.0, 0.97],
            gain: [1.08, 1.03, 0.94],
        };
        let cool = ColorGrade {
            lift: [-0.01, 0.0, 0.02],
            gamma: [0.97, 1.0, 1.03],
            gain: [0.94, 1.02, 1.1],
        };
        assert_eq!(lookup_preset(" Warm ").unwrap().grade, warm);
        assert_eq!(lookup_preset("teal_orange").unwrap().name, "teal-orange");
        assert!(lookup_preset("nope").is_none());
        assert_eq!(presets().len(), 6);
        assert!(ColorGrade::neutral().is_neutral());
        for preset in presets() {
            assert!(preset.grade.validate().is_ok(), "preset {}", preset.name);
        }
        assert!(ColorGrade {
            lift: [1.5, 0.0, 0.0],
            ..ColorGrade::neutral()
        }
        .validate()
        .unwrap_err()
        .contains("lift"));
        assert!(ColorGrade {
            gamma: [1.0, 0.0, 1.0],
            ..ColorGrade::neutral()
        }
        .validate()
        .unwrap_err()
        .contains("gamma"));
        assert!(ColorGrade {
            gain: [1.0, f64::NAN, 1.0],
            ..ColorGrade::neutral()
        }
        .validate()
        .unwrap_err()
        .contains("gain"));

        let effects = |engine: &Engine, track: &str, clip_id: &str| {
            engine
                .project()
                .sequence
                .track(track)
                .unwrap()
                .clips
                .iter()
                .find(|c| c.id == clip_id)
                .unwrap()
                .effects
                .clone()
        };

        // Apply warm: one grade-lgg effect backed by lift_gamma_gain params.
        engine
            .apply(Transaction::new(
                "warm grade",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    grade: warm,
                }],
            ))
            .unwrap();
        let fx = effects(&engine, "v1", "v");
        assert_eq!(fx.len(), 1);
        assert_eq!(fx[0].id, COLOR_GRADE_EFFECT_ID);
        assert_eq!(fx[0].service, COLOR_GRADE_SERVICE);
        assert_eq!(fx[0].params.get("lift_r"), Some(&ParamValue::Number(0.02)));
        assert_eq!(fx[0].params.get("lift_g"), Some(&ParamValue::Number(0.01)));
        assert_eq!(fx[0].params.get("gamma_r"), Some(&ParamValue::Number(1.02)));
        assert_eq!(fx[0].params.get("gamma_g"), Some(&ParamValue::Number(1.0)));
        assert_eq!(fx[0].params.get("gain_b"), Some(&ParamValue::Number(0.94)));
        assert_eq!(ColorGrade::from_effect(&fx[0]), Some(warm));
        assert!(!fx[0].disabled && fx[0].keyframes.is_empty());

        // Update to cool in place (same effect id), undo and redo.
        engine
            .apply(Transaction::new(
                "cool grade",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    grade: cool,
                }],
            ))
            .unwrap();
        let fx = effects(&engine, "v1", "v");
        assert_eq!(fx.len(), 1);
        assert_eq!(ColorGrade::from_effect(&fx[0]), Some(cool));
        engine.undo("human").unwrap();
        assert_eq!(ColorGrade::from_effect(&effects(&engine, "v1", "v")[0]), Some(warm));
        engine.redo("human").unwrap();
        assert_eq!(ColorGrade::from_effect(&effects(&engine, "v1", "v")[0]), Some(cool));
        engine.undo("human").unwrap();

        // Neutral resets by removing the effect; undo restores the grade.
        engine
            .apply(Transaction::new(
                "reset grade",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    grade: ColorGrade::neutral(),
                }],
            ))
            .unwrap();
        assert!(effects(&engine, "v1", "v").is_empty());
        engine.undo("human").unwrap();
        assert_eq!(ColorGrade::from_effect(&effects(&engine, "v1", "v")[0]), Some(warm));

        // Rejections leave the project untouched.
        let before = engine.project().clone();
        let bad_ops = vec![
            Operation::SetClipGrade {
                track_id: "a1".into(),
                clip_id: "a".into(),
                grade: warm,
            },
            Operation::SetClipGrade {
                track_id: "v1".into(),
                clip_id: "missing".into(),
                grade: warm,
            },
            Operation::SetClipGrade {
                track_id: "v1".into(),
                clip_id: "v".into(),
                grade: warm,
            },
            Operation::SetClipGrade {
                track_id: "v2".into(),
                clip_id: "plain".into(),
                grade: ColorGrade::neutral(),
            },
            Operation::SetClipGrade {
                track_id: "v1".into(),
                clip_id: "v".into(),
                grade: ColorGrade {
                    gain: [6.0, 1.0, 1.0],
                    ..ColorGrade::neutral()
                },
            },
        ];
        for op in bad_ops {
            assert!(
                engine
                    .apply(Transaction::new("bad grade", "human", vec![op]))
                    .is_err()
            );
            assert_eq!(engine.project(), &before);
        }
        let err = engine
            .apply(Transaction::new(
                "audio grade",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "a1".into(),
                    clip_id: "a".into(),
                    grade: warm,
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not a video track"), "{err}");
    }

    #[test]
    fn lut_sets_updates_clears_and_undoes() {
        use crate::color::{
            lut_effect, lut_path_from_effect, validate_lut_path, LUT_EFFECT_ID,
            LUT_EFFECT_SERVICE, LUT_EXTENSIONS, LUT_FILE_PARAM,
        };
        assert_eq!(LUT_EXTENSIONS, &["cube", "3dl", "dat", "m3d"]);
        assert_eq!(
            validate_lut_path("  /tmp/looks/TEAL.CUBE ").unwrap(),
            "/tmp/looks/TEAL.CUBE"
        );
        assert!(validate_lut_path("look.3dl").is_ok());
        assert!(validate_lut_path("").unwrap_err().contains("must not be empty"));
        assert!(validate_lut_path("look.png").unwrap_err().contains(".cube"));
        let fx = lut_effect("D:/luts/warm.cube");
        assert_eq!(fx.id, LUT_EFFECT_ID);
        assert_eq!(fx.service, LUT_EFFECT_SERVICE);
        assert_eq!(
            fx.params.get(LUT_FILE_PARAM),
            Some(&ParamValue::Text("D:/luts/warm.cube".into()))
        );
        assert_eq!(
            lut_path_from_effect(&fx),
            Some("D:/luts/warm.cube".to_string())
        );
        assert_eq!(lut_path_from_effect(&Effect {
            params: Default::default(),
            ..fx.clone()
        }), None);

        let mut audio = track_with("a1", vec![clip("a", 0, 100)]);
        audio.kind = TrackKind::Audio;
        let mut engine = sequenced_engine(vec![
            track_with("v1", vec![clip("v", 0, 100)]),
            track_with("v2", vec![clip("plain", 0, 100)]),
            audio,
        ]);
        let lut_fx = |engine: &Engine, track: &str, clip_id: &str| -> Vec<Effect> {
            engine
                .project()
                .sequence
                .track(track)
                .unwrap()
                .clips
                .iter()
                .find(|c| c.id == clip_id)
                .unwrap()
                .effects
                .iter()
                .filter(|e| e.id == LUT_EFFECT_ID)
                .cloned()
                .collect()
        };

        // Apply a LUT: grade-lut with av.file.
        engine
            .apply(Transaction::new(
                "teal lut",
                "human",
                vec![Operation::SetClipLut {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    path: " D:/luts/teal.cube ".into(),
                }],
            ))
            .unwrap();
        let fx = lut_fx(&engine, "v1", "v");
        assert_eq!(fx.len(), 1);
        assert_eq!(fx[0].service, LUT_EFFECT_SERVICE);
        assert_eq!(
            lut_path_from_effect(&fx[0]),
            Some("D:/luts/teal.cube".to_string())
        );
        // Coexists with a colour grade and motion.
        engine
            .apply(Transaction::new(
                "grade",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    grade: ColorGrade {
                        gain: [1.05, 1.0, 1.0],
                        ..ColorGrade::neutral()
                    },
                }],
            ))
            .unwrap();
        assert_eq!(lut_fx(&engine, "v1", "v").len(), 1);

        // Switch LUT in place, undo, redo, undo.
        engine
            .apply(Transaction::new(
                "warm lut",
                "human",
                vec![Operation::SetClipLut {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    path: "D:/luts/warm.cube".into(),
                }],
            ))
            .unwrap();
        let fx = lut_fx(&engine, "v1", "v");
        assert_eq!(
            lut_path_from_effect(&fx[0]),
            Some("D:/luts/warm.cube".to_string())
        );
        engine.undo("human").unwrap();
        assert_eq!(
            lut_path_from_effect(&lut_fx(&engine, "v1", "v")[0]),
            Some("D:/luts/teal.cube".to_string())
        );
        engine.redo("human").unwrap();
        assert_eq!(
            lut_path_from_effect(&lut_fx(&engine, "v1", "v")[0]),
            Some("D:/luts/warm.cube".to_string())
        );
        engine.undo("human").unwrap();

        // Empty path clears the LUT; undo restores it.
        engine
            .apply(Transaction::new(
                "clear lut",
                "human",
                vec![Operation::SetClipLut {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    path: "  ".into(),
                }],
            ))
            .unwrap();
        assert!(lut_fx(&engine, "v1", "v").is_empty());
        assert_eq!(
            engine.project().sequence.track("v1").unwrap().clips[0]
                .effects
                .iter()
                .filter(|e| e.id == "grade-lgg")
                .count(),
            1
        );
        engine.undo("human").unwrap();
        assert_eq!(
            lut_path_from_effect(&lut_fx(&engine, "v1", "v")[0]),
            Some("D:/luts/teal.cube".to_string())
        );

        // Rejections leave the project untouched.
        let before = engine.project().clone();
        let bad_ops = vec![
            Operation::SetClipLut {
                track_id: "a1".into(),
                clip_id: "a".into(),
                path: "D:/luts/warm.cube".into(),
            },
            Operation::SetClipLut {
                track_id: "v1".into(),
                clip_id: "missing".into(),
                path: "D:/luts/warm.cube".into(),
            },
            Operation::SetClipLut {
                track_id: "v1".into(),
                clip_id: "v".into(),
                path: "D:/luts/teal.cube".into(),
            },
            Operation::SetClipLut {
                track_id: "v1".into(),
                clip_id: "v".into(),
                path: "D:/luts/teal.png".into(),
            },
            Operation::SetClipLut {
                track_id: "v2".into(),
                clip_id: "plain".into(),
                path: "  ".into(),
            },
        ];
        for op in bad_ops {
            assert!(
                engine
                    .apply(Transaction::new("bad lut", "human", vec![op]))
                    .is_err()
            );
            assert_eq!(engine.project(), &before);
        }
        let mut locked = engine.project().clone();
        locked.sequence.tracks[0].locked = true;
        let mut engine = Engine::new(locked).unwrap();
        assert!(engine
            .apply(Transaction::new(
                "locked",
                "human",
                vec![Operation::SetClipLut {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    path: "D:/luts/warm.cube".into(),
                }],
            ))
            .unwrap_err()
            .to_string()
            .contains("locked"));
    }

    #[test]
    fn motion_sets_updates_resets_and_undoes() {
        use crate::motion::{
            lookup_motion_preset, motion_presets, MOTION_EFFECT_ID, MOTION_EFFECT_SERVICE,
            MOTION_RECT_PARAM,
        };
        let mut audio = track_with("a1", vec![clip("a", 0, 100)]);
        audio.kind = TrackKind::Audio;
        let mut engine = sequenced_engine(vec![
            track_with("v1", vec![clip("v", 0, 100)]),
            track_with("v2", vec![clip("plain", 0, 100)]),
            audio,
        ]);
        let punch = Motion {
            zoom: 1.6,
            center_x: 0.5,
            center_y: 0.5,
        };
        let right = Motion {
            zoom: 1.4,
            center_x: 0.58,
            center_y: 0.5,
        };
        assert_eq!(lookup_motion_preset(" Right ").unwrap().motion, right);
        assert_eq!(lookup_motion_preset("zoom_in").unwrap().name, "zoom-in");
        assert!(lookup_motion_preset("nope").is_none());
        assert_eq!(motion_presets().len(), 8);
        assert!(Motion::neutral().is_neutral());
        assert!(!punch.is_neutral());
        for preset in motion_presets() {
            assert!(preset.motion.validate().is_ok(), "preset {}", preset.name);
        }
        assert_eq!(
            punch.rect_string(),
            "18.750%/18.750%:62.500%x62.500%:100"
        );
        assert_eq!(
            Motion::from_rect(&punch.rect_string()).map(|m| (m.zoom, m.center_x, m.center_y)),
            Some((1.6, 0.5, 0.5))
        );
        assert!(Motion::from_rect("160/90:320x180:100").is_none());
        assert!(Motion::from_rect("garbage").is_none());
        assert!(Motion {
            zoom: 0.0,
            ..Motion::neutral()
        }
        .validate()
        .unwrap_err()
        .contains("zoom"));
        assert!(Motion {
            center_x: 1.5,
            ..Motion::neutral()
        }
        .validate()
        .unwrap_err()
        .contains("center_x"));
        assert!(Motion {
            center_y: f64::NAN,
            ..Motion::neutral()
        }
        .validate()
        .unwrap_err()
        .contains("center_y"));

        let motion_fx = |engine: &Engine, track: &str, clip_id: &str| -> Vec<Effect> {
            engine
                .project()
                .sequence
                .track(track)
                .unwrap()
                .clips
                .iter()
                .find(|c| c.id == clip_id)
                .unwrap()
                .effects
                .iter()
                .filter(|e| e.id == MOTION_EFFECT_ID)
                .cloned()
                .collect()
        };

        // Apply punch-in: one motion-qtblend effect carrying the rect param.
        engine
            .apply(Transaction::new(
                "punch in",
                "human",
                vec![Operation::SetClipMotion {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    motion: punch,
                }],
            ))
            .unwrap();
        let fx = motion_fx(&engine, "v1", "v");
        assert_eq!(fx.len(), 1);
        assert_eq!(fx[0].service, MOTION_EFFECT_SERVICE);
        assert_eq!(
            fx[0].params.get(MOTION_RECT_PARAM),
            Some(&ParamValue::Text(
                "18.750%/18.750%:62.500%x62.500%:100".into()
            ))
        );
        let approx = |a: Option<Motion>, b: Motion| {
            let a = a.unwrap();
            (a.zoom - b.zoom).abs() < 1e-3
                && (a.center_x - b.center_x).abs() < 1e-3
                && (a.center_y - b.center_y).abs() < 1e-3
        };
        assert!(approx(Motion::from_effect(&fx[0]), punch));
        // A colour grade coexists with motion.
        engine
            .apply(Transaction::new(
                "grade too",
                "human",
                vec![Operation::SetClipGrade {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    grade: ColorGrade {
                        gain: [1.1, 1.0, 1.0],
                        ..ColorGrade::neutral()
                    },
                }],
            ))
            .unwrap();
        assert_eq!(motion_fx(&engine, "v1", "v").len(), 1);

        // Update to right, undo, redo, undo.
        engine
            .apply(Transaction::new(
                "look right",
                "human",
                vec![Operation::SetClipMotion {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    motion: right,
                }],
            ))
            .unwrap();
        let fx = motion_fx(&engine, "v1", "v");
        assert!(approx(Motion::from_effect(&fx[0]), right));
        engine.undo("human").unwrap();
        assert!(approx(
            Motion::from_effect(&motion_fx(&engine, "v1", "v")[0]),
            punch
        ));
        engine.redo("human").unwrap();
        assert!(approx(
            Motion::from_effect(&motion_fx(&engine, "v1", "v")[0]),
            right
        ));
        engine.undo("human").unwrap();

        // Neutral removes only the motion effect; the grade stays.
        engine
            .apply(Transaction::new(
                "reset motion",
                "human",
                vec![Operation::SetClipMotion {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    motion: Motion::neutral(),
                }],
            ))
            .unwrap();
        assert!(motion_fx(&engine, "v1", "v").is_empty());
        assert_eq!(
            engine.project().sequence.track("v1").unwrap().clips[0]
                .effects
                .iter()
                .filter(|e| e.id == "grade-lgg")
                .count(),
            1
        );
        engine.undo("human").unwrap();
        assert!(approx(
            Motion::from_effect(&motion_fx(&engine, "v1", "v")[0]),
            punch
        ));

        // Rejections leave the project untouched.
        let before = engine.project().clone();
        let bad_ops = vec![
            Operation::SetClipMotion {
                track_id: "a1".into(),
                clip_id: "a".into(),
                motion: punch,
            },
            Operation::SetClipMotion {
                track_id: "v1".into(),
                clip_id: "missing".into(),
                motion: punch,
            },
            Operation::SetClipMotion {
                track_id: "v1".into(),
                clip_id: "v".into(),
                motion: punch,
            },
            Operation::SetClipMotion {
                track_id: "v2".into(),
                clip_id: "plain".into(),
                motion: Motion::neutral(),
            },
            Operation::SetClipMotion {
                track_id: "v1".into(),
                clip_id: "v".into(),
                motion: Motion {
                    zoom: 20.0,
                    ..Motion::neutral()
                },
            },
        ];
        for op in bad_ops {
            assert!(
                engine
                    .apply(Transaction::new("bad motion", "human", vec![op]))
                    .is_err()
            );
            assert_eq!(engine.project(), &before);
        }
        let mut locked = engine.project().clone();
        locked.sequence.tracks[0].locked = true;
        let mut engine = Engine::new(locked).unwrap();
        let err = engine
            .apply(Transaction::new(
                "locked",
                "human",
                vec![Operation::SetClipMotion {
                    track_id: "v1".into(),
                    clip_id: "v".into(),
                    motion: punch,
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("locked"), "{err}");
    }

    #[test]
    fn jl_cut_rolls_an_audio_cut_point_and_undoes() {
        let mut out_clip = clip("out", 0, 100);
        out_clip.source_in = Frame(20);
        let mut in_clip = clip("in", 100, 80);
        in_clip.source_in = Frame(30);
        in_clip
            .effects
            .push(brightness("fx-in", vec![keyframe(0, 0.0), keyframe(40, 1.0)], None));
        let mut audio = track_with("a1", vec![out_clip, in_clip]);
        audio.kind = TrackKind::Audio;
        let video = track_with("v1", vec![clip("pic-a", 0, 100), clip("pic-b", 100, 80)]);
        let mut engine = sequenced_engine(vec![video, audio]);
        let original = engine.project().clone();
        let original_tracks = original.sequence.tracks.clone();
        let bounds = |engine: &Engine, id: &str| {
            let track = engine.project().sequence.track("a1").unwrap();
            let c = track.clips.iter().find(|c| c.id == id).unwrap();
            (c.start.get(), c.duration.get(), c.source_in.get())
        };

        // J-cut: the audio edit point moves 10 frames earlier. The incoming
        // clip starts before its cut, gains source head and its keyframes
        // shift with the new head; the outgoing clip loses 10 frames of tail.
        engine
            .apply(Transaction::new(
                "j-cut",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: 10,
                }],
            ))
            .unwrap();
        assert_eq!(bounds(&engine, "out"), (0, 90, 20));
        assert_eq!(bounds(&engine, "in"), (90, 90, 20));
        let kf: Vec<i64> = engine
            .project()
            .sequence
            .track("a1")
            .unwrap()
            .clips
            .iter()
            .find(|c| c.id == "in")
            .unwrap()
            .effects[0]
            .keyframes
            .iter()
            .map(|k| k.frame.get())
            .collect();
        assert_eq!(kf, vec![10, 50]);
        assert_eq!(
            engine.project().sequence.track("v1").unwrap().clips,
            original.sequence.track("v1").unwrap().clips,
            "video picture is untouched by an audio J/L cut"
        );
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks, original_tracks);
        engine.redo("human").unwrap();
        assert_eq!(bounds(&engine, "out"), (0, 90, 20));
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks, original_tracks);

        // L-cut: the audio edit point moves 15 frames later. The outgoing clip
        // runs longer into its source tail and the incoming clip starts later
        // with 15 more source frames consumed.
        engine
            .apply(Transaction::new(
                "l-cut",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: -15,
                }],
            ))
            .unwrap();
        assert_eq!(bounds(&engine, "out"), (0, 115, 20));
        assert_eq!(bounds(&engine, "in"), (115, 65, 45));
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks, original_tracks);
        engine.redo("human").unwrap();
        assert_eq!(bounds(&engine, "out"), (0, 115, 20));
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks, original_tracks);

        // A video track is refused.
        let before_video = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "video jl",
                "human",
                vec![Operation::JlCut {
                    track_id: "v1".into(),
                    outgoing_clip_id: "pic-a".into(),
                    incoming_clip_id: "pic-b".into(),
                    frames: 10,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before_video);
        // Zero offset, same clip and unknown clips are refused atomically.
        for op in [
            Operation::JlCut {
                track_id: "a1".into(),
                outgoing_clip_id: "out".into(),
                incoming_clip_id: "in".into(),
                frames: 0,
            },
            Operation::JlCut {
                track_id: "a1".into(),
                outgoing_clip_id: "out".into(),
                incoming_clip_id: "out".into(),
                frames: 5,
            },
            Operation::JlCut {
                track_id: "a1".into(),
                outgoing_clip_id: "out".into(),
                incoming_clip_id: "missing".into(),
                frames: 5,
            },
        ] {
            assert!(engine
                .apply(Transaction::new("bad jl", "human", vec![op]))
                .is_err());
            assert_eq!(engine.project(), &before_video);
        }

        let audio_engine = |out_clip: Clip, in_clip: Clip, locked: bool| {
            let mut track = track_with("a1", vec![out_clip, in_clip]);
            track.kind = TrackKind::Audio;
            track.locked = locked;
            sequenced_engine(vec![track])
        };
        // Clips with a gap between them are not at a cut point.
        let mut engine = audio_engine(clip("out", 0, 100), clip("in", 120, 80), false);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "gap",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: 10,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);
        // Locked audio track is refused.
        let mut engine = audio_engine(clip("out", 0, 100), clip("in", 100, 80), true);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "locked",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: 10,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);
        // J-cut needs source head on the incoming clip: source_in 5 < 10.
        let mut early = clip("in", 100, 80);
        early.source_in = Frame(5);
        let mut engine = audio_engine(clip("out", 0, 100), early, false);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "no head",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: 10,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);
        // L-cut needs source tail past the outgoing clip: source is 2000
        // frames long, so 1950 + 60 + 20 runs past its end.
        let mut late = clip("out", 0, 60);
        late.source_in = Frame(1950);
        let mut engine = audio_engine(late, clip("in", 60, 80), false);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "no tail",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: -20,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);
        // L-cut cannot extend a generated clip without source media.
        let mut generated = clip("out", 0, 100);
        generated.source_id = None;
        generated.resource = Some("mlt:producer0".into());
        let mut engine = audio_engine(generated, clip("in", 100, 80), false);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "no source",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: -5,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);
        // L-cut cannot collapse the incoming clip below one frame.
        let mut engine = audio_engine(clip("out", 0, 100), clip("in", 100, 10), false);
        let before = engine.project().clone();
        assert!(engine
            .apply(Transaction::new(
                "collapse",
                "human",
                vec![Operation::JlCut {
                    track_id: "a1".into(),
                    outgoing_clip_id: "out".into(),
                    incoming_clip_id: "in".into(),
                    frames: -10,
                }],
            ))
            .is_err());
        assert_eq!(engine.project(), &before);
    }

    fn keyframe(frame: i64, value: f64) -> Keyframe {
        Keyframe {
            frame: Frame(frame),
            value,
            interpolation: Interpolation::Linear,
        }
    }

    fn brightness(id: &str, spline: Vec<Keyframe>, range: Option<TimeRange>) -> Effect {
        Effect {
            id: id.into(),
            service: "brightness".into(),
            params: BTreeMap::from([("start".into(), ParamValue::Number(1.0))]),
            keyframe_param: (!spline.is_empty()).then(|| "level".to_string()),
            keyframes: spline,
            disabled: false,
            in_range: range,
        }
    }

    fn add_effect_op(track: &str, clip: Option<&str>, effect: Effect) -> Operation {
        Operation::AddEffect {
            track_id: track.into(),
            clip_id: clip.map(str::to_string),
            effect,
        }
    }

    #[test]
    fn update_effect_edits_params_keyframes_and_disabled_transactionally() {
        let mut engine = Engine::new(fixture()).unwrap();
        let initial = brightness("fx-1", vec![keyframe(0, 0.0), keyframe(10, 1.0)], None);
        engine
            .apply(Transaction::new(
                "add brightness",
                "human",
                vec![add_effect_op("v1", Some("clip-a"), initial.clone())],
            ))
            .unwrap();
        let mut updated = initial.clone();
        updated.keyframes = vec![keyframe(0, 1.0), keyframe(20, 2.0)];
        updated.disabled = true;
        updated.in_range = Some(TimeRange::new(Frame(2), Frame(10)));
        updated
            .params
            .insert("brightness".into(), ParamValue::Number(0.5));
        let tx = Transaction::new(
            "shape bright",
            "ai:freecode",
            vec![
                Operation::UpdateEffect {
                    track_id: "v1".into(),
                    clip_id: Some("clip-a".into()),
                    effect: updated.clone(),
                },
                Operation::AddMarker {
                    marker: Marker {
                        id: "m1".into(),
                        frame: Frame(5),
                        text: "note".into(),
                        color: None,
                        category: None,
                        duration: None,
                    },
                },
            ],
        );
        let applied = engine.apply(tx).unwrap();
        assert_eq!(applied.inverse_ops.len(), 2);
        let clip = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(clip.effects, vec![updated.clone()]);

        engine.undo("human").unwrap();
        let clip = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(clip.effects, vec![initial.clone()]);
        assert!(engine.project().markers.is_empty());

        engine.redo("human").unwrap();
        let clip = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(clip.effects, vec![updated]);

        // Unknown effect id and invalid animation are rejected without change.
        let before = engine.project().clone();
        let err = engine
            .apply(Transaction::new(
                "missing",
                "human",
                vec![Operation::UpdateEffect {
                    track_id: "v1".into(),
                    clip_id: Some("clip-a".into()),
                    effect: brightness("nope", Vec::new(), None),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
        let mut unsorted = brightness("fx-1", vec![keyframe(5, 1.0), keyframe(2, 2.0)], None);
        unsorted.disabled = true;
        let err = engine
            .apply(Transaction::new(
                "bad keyframes",
                "human",
                vec![Operation::UpdateEffect {
                    track_id: "v1".into(),
                    clip_id: Some("clip-a".into()),
                    effect: unsorted,
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("strictly increasing"), "{err}");
        assert_eq!(engine.project(), &before);
    }

    #[test]
    fn invalid_effect_animation_is_rejected() {
        let mut engine = Engine::new(fixture()).unwrap();
        let mut no_param = brightness("fx-a", vec![keyframe(0, 1.0)], None);
        no_param.keyframe_param = None;
        let err = engine
            .apply(Transaction::new(
                "no param",
                "human",
                vec![add_effect_op("v1", Some("clip-a"), no_param)],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("no keyframe_param"), "{err}");

        let mut no_frames = brightness("fx-b", Vec::new(), None);
        no_frames.keyframe_param = Some("level".into());
        let err = engine
            .apply(Transaction::new(
                "no frames",
                "human",
                vec![add_effect_op("v1", Some("clip-a"), no_frames)],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("no keyframes"), "{err}");

        let mut conflict = brightness("fx-c", vec![keyframe(0, 1.0)], None);
        conflict
            .params
            .insert("level".into(), ParamValue::Number(1.0));
        let err = engine
            .apply(Transaction::new(
                "conflict",
                "human",
                vec![add_effect_op("v1", Some("clip-a"), conflict)],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("both as a param"), "{err}");
        assert!(engine.project().sequence.tracks[0].clips[0].effects.is_empty());
    }

    #[test]
    fn split_slices_clip_effects_and_gives_the_right_half_fresh_ids() {
        let mut project = fixture();
        let keyed = brightness(
            "fx-1",
            vec![keyframe(0, 0.0), keyframe(10, 10.0), keyframe(20, 20.0)],
            Some(TimeRange::new(Frame(0), Frame(15))),
        );
        let ranged = brightness("fx-2", Vec::new(), Some(TimeRange::new(Frame(5), Frame(20))));
        project.sequence.tracks[0].clips[0].effects = vec![keyed.clone(), ranged.clone()];
        let original = project.sequence.tracks[0].clips[0].clone();
        let mut engine = Engine::new(project).unwrap();
        engine
            .apply(Transaction::new(
                "split with effects",
                "human",
                vec![Operation::SplitClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a".into(),
                    at: Frame(10),
                    new_clip_id: "right".into(),
                }],
            ))
            .unwrap();
        let clips = &engine.project().sequence.tracks[0].clips;
        assert_eq!(clips.len(), 2);
        let left = &clips[0].effects;
        assert_eq!(left[0].id, "fx-1");
        assert_eq!(left[0].keyframe_param.as_deref(), Some("level"));
        // Left keeps keys before the cut and pins the value at its last frame.
        assert_eq!(left[0].keyframes, vec![keyframe(0, 0.0), keyframe(9, 9.0)]);
        assert_eq!(left[0].in_range, Some(TimeRange::new(Frame(0), Frame(10))));
        assert_eq!(left[1].id, "fx-2");
        assert_eq!(left[1].in_range, Some(TimeRange::new(Frame(5), Frame(5))));

        let right = &clips[1].effects;
        assert_eq!(right[0].id, "right-fx1");
        assert_eq!(
            right[0].keyframes,
            vec![keyframe(0, 10.0), keyframe(10, 20.0)]
        );
        assert_eq!(right[0].in_range, Some(TimeRange::new(Frame(0), Frame(5))));
        assert_eq!(right[1].id, "right-fx2");
        assert_eq!(right[1].in_range, Some(TimeRange::new(Frame(0), Frame(15))));

        engine.undo("human").unwrap();
        let clips = &engine.project().sequence.tracks[0].clips;
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0], original);
        engine.redo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks[0].clips.len(), 2);
    }

    #[test]
    fn trimming_slices_and_rebases_clip_effects() {
        let mut project = fixture();
        project.sequence.tracks[0].clips[0].effects = vec![
            brightness(
                "fx-1",
                vec![keyframe(0, 0.0), keyframe(10, 10.0), keyframe(20, 20.0)],
                Some(TimeRange::new(Frame(2), Frame(15))),
            ),
            brightness("fx-2", Vec::new(), Some(TimeRange::new(Frame(0), Frame(8)))),
        ];
        let original = project.sequence.tracks[0].clips[0].clone();
        let mut engine = Engine::new(project).unwrap();
        // Head trim by 5 frames and shorten to 10 frames.
        engine
            .apply(Transaction::new(
                "head trim",
                "human",
                vec![Operation::TrimClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a".into(),
                    start: Frame(0),
                    duration: Frame(10),
                    source_in: Frame(5),
                }],
            ))
            .unwrap();
        let clip = &engine.project().sequence.tracks[0].clips[0];
        let fx1 = &clip.effects[0];
        assert_eq!(
            fx1.keyframes,
            vec![keyframe(0, 5.0), keyframe(5, 10.0), keyframe(9, 14.0)]
        );
        assert_eq!(fx1.in_range, Some(TimeRange::new(Frame(0), Frame(10))));
        // fx-2's range [0, 8) only overlaps the kept content from frame 5 on,
        // so it is rebased to [0, 3).
        assert_eq!(clip.effects[1].id, "fx-2");
        assert_eq!(clip.effects[1].in_range, Some(TimeRange::new(Frame(0), Frame(3))));

        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks[0].clips[0], original);

        // Tail trim to 5 frames: keys after the end are dropped and the last
        // value pinned at the final frame; a range beyond the end is clipped.
        engine
            .apply(Transaction::new(
                "tail trim",
                "human",
                vec![Operation::TrimClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a".into(),
                    start: Frame(0),
                    duration: Frame(5),
                    source_in: Frame(0),
                }],
            ))
            .unwrap();
        let clip = &engine.project().sequence.tracks[0].clips[0];
        assert_eq!(clip.effects.len(), 2);
        assert_eq!(
            clip.effects[0].keyframes,
            vec![keyframe(0, 0.0), keyframe(4, 4.0)]
        );
        assert_eq!(
            clip.effects[0].in_range,
            Some(TimeRange::new(Frame(2), Frame(3)))
        );
        assert_eq!(
            clip.effects[1].in_range,
            Some(TimeRange::new(Frame(0), Frame(5)))
        );
    }

    #[test]
    fn split_and_trim_keep_verbatim_animation_aligned_with_typed_keyframes() {
        let mut project = fixture();
        let mut animated = brightness(
            "fx-anim",
            vec![keyframe(0, 0.0), keyframe(10, 10.0), keyframe(20, 20.0)],
            None,
        );
        // Extra animated parameter kept verbatim in producer time. The clip's
        // source_in is 20, so absolute times 20/30/40 line up with the typed
        // clip-relative keys at 0/10/20.
        animated
            .params
            .insert("rect".into(), ParamValue::Text("20=0;30=10;40=20".into()));
        let verbatim = animated.params["rect"].clone();
        project.sequence.tracks[0].clips[0].source_in = Frame(20);
        project.sequence.tracks[0].clips[0].effects = vec![animated];
        let original = project.sequence.tracks[0].clips[0].clone();
        let mut engine = Engine::new(project).unwrap();
        engine
            .apply(Transaction::new(
                "split animated",
                "human",
                vec![Operation::SplitClip {
                    track_id: "v1".into(),
                    clip_id: "clip-a".into(),
                    at: Frame(10),
                    new_clip_id: "right".into(),
                }],
            ))
            .unwrap();
        let clips = &engine.project().sequence.tracks[0].clips;
        assert_eq!(clips.len(), 2);
        // Left half: base 20 + keys 0/9 = absolute 20/29, matching the
        // verbatim curve (0 at 20, 9 at 29).
        assert_eq!(clips[0].source_in, Frame(20));
        assert_eq!(
            clips[0].effects[0].keyframes,
            vec![keyframe(0, 0.0), keyframe(9, 9.0)]
        );
        assert_eq!(clips[0].effects[0].params["rect"], verbatim);
        // Right half: base 30 + keys 0/10 = absolute 30/40, still matching.
        assert_eq!(clips[1].source_in, Frame(30));
        assert_eq!(
            clips[1].effects[0].keyframes,
            vec![keyframe(0, 10.0), keyframe(10, 20.0)]
        );
        assert_eq!(clips[1].effects[0].params["rect"], verbatim);

        // Head-trim the right half by 5 frames: its base becomes 35 and the
        // typed keys slice to 0/5 (absolute 35/40) while the verbatim text
        // stays at the same producer times.
        engine
            .apply(Transaction::new(
                "trim right head",
                "human",
                vec![Operation::TrimClip {
                    track_id: "v1".into(),
                    clip_id: "right".into(),
                    start: Frame(10),
                    duration: Frame(85),
                    source_in: Frame(35),
                }],
            ))
            .unwrap();
        let right = &engine.project().sequence.tracks[0].clips[1];
        assert_eq!(right.source_in, Frame(35));
        assert_eq!(
            right.effects[0].keyframes,
            vec![keyframe(0, 15.0), keyframe(5, 20.0)]
        );
        assert_eq!(right.effects[0].params["rect"], verbatim);

        // Undo restores both operations exactly.
        engine.undo("human").unwrap();
        assert_eq!(
            engine.project().sequence.tracks[0].clips[1].effects[0].keyframes,
            vec![keyframe(0, 10.0), keyframe(10, 20.0)]
        );
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.tracks[0].clips, vec![original]);
    }

    #[test]
    fn speed_change_retimes_clip_animation_and_undoes() {
        let mut first = clip("a", 0, 100);
        first.source_in = Frame(20);
        let mut animated = brightness(
            "fx-anim",
            vec![
                keyframe(0, 0.0),
                keyframe(20, 20.0),
                keyframe(40, 40.0),
                keyframe(98, 98.0),
                keyframe(99, 99.0),
            ],
            Some(TimeRange::new(Frame(0), Frame(100))),
        );
        // Absolute producer times 20/40/60/118/119 line up with the typed
        // clip-relative keys 0/20/40/98/99 (base 20).
        animated.params.insert(
            "rect".into(),
            ParamValue::Text("20=0;40=20;60=40;118=98;119=99".into()),
        );
        animated
            .params
            .insert("note".into(), ParamValue::Text("D:/luts/warm.cube".into()));
        // A range on the very last old frame has no frames left at 2x and is
        // dropped.
        let ending = brightness("fx-end", Vec::new(), Some(TimeRange::new(Frame(99), Frame(1))));
        first.effects = vec![animated, ending];
        let original = first.clone();
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![first, clip("b", 300, 50)],
        )]);
        engine
            .apply(Transaction::new(
                "2x",
                "human",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    speed: 2.0,
                }],
            ))
            .unwrap();
        let a = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(a.speed, 2.0);
        assert_eq!(a.duration, Frame(50));
        assert_eq!(a.source_in, Frame(10));
        assert_eq!(a.effects.len(), 1);
        let fx = &a.effects[0];
        assert_eq!(fx.id, "fx-anim");
        // Keys at 20/40/98 scale to 10/20/49; 99 rounds to 50, past the new
        // 50-frame duration, and is dropped (98 already pins the last frame).
        assert_eq!(
            fx.keyframes,
            vec![
                keyframe(0, 0.0),
                keyframe(10, 20.0),
                keyframe(20, 40.0),
                keyframe(49, 98.0),
            ]
        );
        assert_eq!(fx.in_range, Some(TimeRange::new(Frame(0), Frame(50))));
        // Verbatim animation times scale with the same wider rounding base:
        // absolute 10 + (old absolute - 20) / 2.
        assert_eq!(
            fx.params.get("rect"),
            Some(&ParamValue::Text("10=0;20=20;30=40;59=98;60=99".into()))
        );
        // Non-animation text params are untouched.
        assert_eq!(
            fx.params.get("note"),
            Some(&ParamValue::Text("D:/luts/warm.cube".into()))
        );

        // Undo and redo restore the exactly original and retimed state.
        engine.undo("human").unwrap();
        let a = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(a, &original);
        engine.redo("human").unwrap();
        let a = &engine.project().sequence.track("v1").unwrap().clips[0];
        assert_eq!(a.duration, Frame(50));
        assert_eq!(a.effects.len(), 1);
    }

    #[test]
    fn speed_ramp_retimes_clip_animation_per_segment() {
        let mut first = clip("a", 0, 100);
        first.source_in = Frame(20);
        let mut animated = brightness(
            "fx-anim",
            vec![
                keyframe(0, 0.0),
                keyframe(30, 30.0),
                keyframe(70, 70.0),
                keyframe(90, 90.0),
            ],
            None,
        );
        // Absolute times 20/50/90/110 line up with clip-relative 0/30/70/90.
        animated
            .params
            .insert("rect".into(), ParamValue::Text("20=0;50=30;90=70;110=90".into()));
        let mid = brightness("fx-mid", Vec::new(), Some(TimeRange::new(Frame(60), Frame(30))));
        first.effects = vec![animated, mid];
        let original = first.clone();
        let mut engine = sequenced_engine(vec![track_with(
            "v1",
            vec![first, clip("b", 300, 50)],
        )]);
        engine
            .apply(Transaction::new(
                "ramp",
                "human",
                vec![Operation::SetClipSpeedRamp {
                    track_id: "v1".into(),
                    clip_id: "a".into(),
                    points: vec![
                        SpeedRampPoint {
                            at: 0.0,
                            speed: 0.5,
                        },
                        SpeedRampPoint {
                            at: 0.5,
                            speed: 2.0,
                        },
                    ],
                }],
            ))
            .unwrap();
        let clips = &engine.project().sequence.track("v1").unwrap().clips;
        assert_eq!(clips.len(), 3);
        // Segment 1: 0.5x, source frames 0..50 over 100 output frames.
        let seg0 = &clips[0];
        assert_eq!(seg0.id, "a");
        assert_eq!(seg0.source_in, Frame(40));
        assert_eq!(seg0.effects.len(), 1);
        let fx0 = &seg0.effects[0];
        assert_eq!(fx0.id, "fx-anim");
        // Keys 0/30 stay, at 0/60; keys 70/90 are past this segment and the
        // curve is pinned at frame 99 to the old value at source frame 49.5.
        assert_eq!(
            fx0.keyframes,
            vec![keyframe(0, 0.0), keyframe(60, 30.0), keyframe(99, 49.5)]
        );
        // Verbatim times map to new producer time 40 + (old - 20) * 2.
        assert_eq!(
            fx0.params.get("rect"),
            Some(&ParamValue::Text("40=0;100=30;180=70;220=90".into()))
        );
        // fx-mid (old output range 60..90 = source 60..90) is entirely in the
        // second half and is dropped from segment 1.
        assert!(seg0.effects.iter().all(|e| e.id != "fx-mid"));

        // Segment 2: 2x, source frames 50..100 over 25 output frames.
        let seg1 = &clips[1];
        assert_eq!(seg1.id, "a-ramp2");
        assert_eq!(seg1.source_in, Frame(35));
        assert_eq!(seg1.effects.len(), 2);
        let fx1 = &seg1.effects[0];
        assert_eq!(fx1.id, "a-ramp2-fx1");
        // Keys 0/30 are before this segment; frame 0 is pinned to the old
        // value at source frame 50 (50), then 70/90 at local 10/20.
        assert_eq!(
            fx1.keyframes,
            vec![keyframe(0, 50.0), keyframe(10, 70.0), keyframe(20, 90.0)]
        );
        // Verbatim times map to new producer time 35 + (old - 70) / 2.
        assert_eq!(
            fx1.params.get("rect"),
            Some(&ParamValue::Text("10=0;25=30;45=70;55=90".into()))
        );
        // fx-mid's source range 60..90 maps to local 5..20 on this segment.
        let mid1 = &seg1.effects[1];
        assert_eq!(mid1.id, "a-ramp2-fx2");
        assert_eq!(mid1.in_range, Some(TimeRange::new(Frame(5), Frame(15))));

        // Undo restores the single clip with its original animation, redo
        // recreates the retimed segments.
        engine.undo("human").unwrap();
        assert_eq!(engine.project().sequence.track("v1").unwrap().clips[0], original);
        engine.redo("human").unwrap();
        let clips = &engine.project().sequence.track("v1").unwrap().clips;
        assert_eq!(clips.len(), 3);
        assert_eq!(clips[1].effects[0].id, "a-ramp2-fx1");
    }

    fn title_source(id: &str, title: Title, length: i64) -> Source {
        Source {
            id: id.into(),
            service: "kdenlivetitle".into(),
            resource: String::new(),
            length: Some(Frame(length)),
            caption: Some("Title".into()),
            hash: None,
            extra: BTreeMap::new(),
            title: Some(title),
        }
    }

    fn title_clip(id: &str, source_id: &str, start: i64, duration: i64) -> Clip {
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
    fn title_source_and_clip_round_trip_through_undo_redo() {
        let mut engine = Engine::new(fixture()).unwrap();
        let title = Title {
            text: "Héllo Ω — 世界".into(),
            font_size: 56,
            color: "#FFCC00".into(),
        };
        engine
            .apply(Transaction::new(
                "add title",
                "human",
                vec![
                    Operation::AddSource {
                        source: title_source("title-1", title.clone(), 50),
                    },
                    Operation::AddClip {
                        track_id: "v1".into(),
                        clip: title_clip("title-clip-1", "title-1", 150, 50),
                    },
                ],
            ))
            .unwrap();
        let stored = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .unwrap();
        assert!(stored.is_title());
        // Colour is canonicalised to lowercase, Unicode text is untouched.
        assert_eq!(
            stored.title.as_ref().unwrap(),
            &Title {
                text: "Héllo Ω — 世界".into(),
                font_size: 56,
                color: "#ffcc00".into(),
            }
        );
        assert!(engine
            .project()
            .sequence
            .track("v1")
            .unwrap()
            .clips
            .iter()
            .any(|c| c.id == "title-clip-1" && c.source_id.as_deref() == Some("title-1")));

        let updated = Title {
            text: "Título 2 — ñ".into(),
            font_size: 72,
            color: "#00FF88".into(),
        };
        engine
            .apply(Transaction::new(
                "edit title",
                "human",
                vec![Operation::UpdateTitle {
                    source_id: "title-1".into(),
                    title: updated.clone(),
                }],
            ))
            .unwrap();
        let stored = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .unwrap();
        assert_eq!(
            stored.title.as_ref().unwrap(),
            &Title {
                text: "Título 2 — ñ".into(),
                font_size: 72,
                color: "#00ff88".into(),
            }
        );

        engine.undo("human").unwrap();
        let stored = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .unwrap();
        assert_eq!(
            stored.title.as_ref().unwrap(),
            &Title {
                text: "Héllo Ω — 世界".into(),
                font_size: 56,
                color: "#ffcc00".into(),
            }
        );
        engine.redo("human").unwrap();
        let stored = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .unwrap();
        assert_eq!(stored.title.as_ref().unwrap().text, "Título 2 — ñ");

        // Undo the add: both the clip and the bin source go away together.
        engine.undo("human").unwrap();
        engine.undo("human").unwrap();
        assert!(engine.project().bin.iter().all(|s| s.id != "title-1"));
        assert!(engine
            .project()
            .sequence
            .track("v1")
            .unwrap()
            .clips
            .iter()
            .all(|c| c.id != "title-clip-1"));
        engine.redo("human").unwrap();
        engine.redo("human").unwrap();
        assert!(engine.project().bin.iter().any(|s| s.id == "title-1"));
    }

    #[test]
    fn title_validation_and_locked_tracks_are_enforced() {
        let mut engine = Engine::new(fixture()).unwrap();
        let good = Title {
            text: "Title".into(),
            font_size: 48,
            color: "#ffffff".into(),
        };

        // Empty resource is only allowed for kdenlivetitle sources with title data.
        let plain = Source {
            id: "s-blank".into(),
            service: "avformat".into(),
            resource: String::new(),
            length: None,
            caption: None,
            hash: None,
            extra: BTreeMap::new(),
            title: None,
        };
        assert!(engine
            .apply(Transaction::new(
                "bad source",
                "human",
                vec![Operation::AddSource { source: plain }],
            ))
            .is_err());
        let mut mismatched = title_source("s-mismatch", good.clone(), 50);
        mismatched.service = "avformat".into();
        assert!(engine
            .apply(Transaction::new(
                "bad service",
                "human",
                vec![Operation::AddSource { source: mismatched }],
            ))
            .is_err());
        let mut no_data = title_source("s-nodata", good.clone(), 50);
        no_data.title = None;
        assert!(engine
            .apply(Transaction::new(
                "no title data",
                "human",
                vec![Operation::AddSource { source: no_data }],
            ))
            .is_err());

        // Invalid title fields are rejected on add and on update.
        let bad_titles = [
            Title { text: String::new(), ..good.clone() },
            Title { text: "   ".into(), ..good.clone() },
            Title { text: "a\u{0007}b".into(), ..good.clone() },
            Title { text: "x".repeat(MAX_TITLE_TEXT_CHARS + 1), ..good.clone() },
            Title { font_size: 0, ..good.clone() },
            Title { font_size: MAX_TITLE_FONT_SIZE + 1, ..good.clone() },
            Title { color: "red".into(), ..good.clone() },
            Title { color: "#fff".into(), ..good.clone() },
            Title { color: "#gggggg".into(), ..good.clone() },
        ];
        for bad in bad_titles {
            assert!(engine
                .apply(Transaction::new(
                    "bad title",
                    "human",
                    vec![Operation::AddSource {
                        source: title_source("title-bad", bad, 50),
                    }],
                ))
                .is_err());
        }

        engine
            .apply(Transaction::new(
                "add title",
                "human",
                vec![
                    Operation::AddSource {
                        source: title_source("title-1", good.clone(), 50),
                    },
                    Operation::AddClip {
                        track_id: "v1".into(),
                        clip: title_clip("title-clip-1", "title-1", 150, 50),
                    },
                ],
            ))
            .unwrap();

        // Updating a non-title source is refused.
        let err = engine
            .apply(Transaction::new(
                "update media as title",
                "human",
                vec![Operation::UpdateTitle {
                    source_id: "src-1".into(),
                    title: good.clone(),
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not a title"));

        // Lock the track: adding and editing titles on it are refused.
        engine
            .apply(Transaction::new(
                "lock v1",
                "human",
                vec![Operation::SetTrackState {
                    track_id: "v1".into(),
                    muted: None,
                    hidden: None,
                    locked: Some(true),
                }],
            ))
            .unwrap();
        let err = engine
            .apply(Transaction::new(
                "add title on locked",
                "human",
                vec![
                    Operation::AddSource {
                        source: title_source("title-2", good.clone(), 50),
                    },
                    Operation::AddClip {
                        track_id: "v1".into(),
                        clip: title_clip("title-clip-2", "title-2", 200, 50),
                    },
                ],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("locked"));
        assert!(engine.project().bin.iter().all(|s| s.id != "title-2"));

        let err = engine
            .apply(Transaction::new(
                "edit title on locked",
                "human",
                vec![Operation::UpdateTitle {
                    source_id: "title-1".into(),
                    title: Title {
                        text: "Changed".into(),
                        ..good.clone()
                    },
                }],
            ))
            .unwrap_err();
        assert!(err.to_string().contains("locked"));
        let stored = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .unwrap();
        assert_eq!(stored.title.as_ref().unwrap().text, "Title");

        // Unlock and edit succeeds; undo restores the previous title.
        engine
            .apply(Transaction::new(
                "unlock v1",
                "human",
                vec![Operation::SetTrackState {
                    track_id: "v1".into(),
                    muted: None,
                    hidden: None,
                    locked: Some(false),
                }],
            ))
            .unwrap();
        engine
            .apply(Transaction::new(
                "edit title",
                "human",
                vec![Operation::UpdateTitle {
                    source_id: "title-1".into(),
                    title: Title {
                        text: "Unlocked".into(),
                        ..good.clone()
                    },
                }],
            ))
            .unwrap();
        let stored = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .unwrap();
        assert_eq!(stored.title.as_ref().unwrap().text, "Unlocked");
        engine.undo("human").unwrap();
        let stored = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .unwrap();
        assert_eq!(stored.title.as_ref().unwrap().text, "Title");
    }
}
