//! Transactional dispatcher: validate, apply atomically, record inverses, undo.

use crate::keyframes::{
    evaluate_keyframes, retime_animation_string, retime_keyframes, split_keyframes,
    truncate_keyframes,
};
use crate::model::{
    resolve_marker_category, Clip, Effect, Interpolation, Keyframe, Marker, ModelError, ParamValue,
    Project, Track, Transition, MLT_TITLE_SERVICE,
};
use crate::operation::{Applied, ClipMove, Operation, Proposal, Record, Transaction};
use crate::time::{Frame, FrameRate, TimeRange};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error("invalid operation: {0}")]
    InvalidOperation(String),
    #[error("transaction is empty")]
    EmptyTransaction,
    #[error("revision conflict: caller expected {expected}, project is at {actual}")]
    RevisionConflict { expected: u64, actual: u64 },
    #[error("nothing to {action}")]
    NothingToDo { action: &'static str },
}

#[derive(Debug, Clone)]
pub struct Engine {
    project: Project,
    undo_stack: Vec<Record>,
    redo_stack: Vec<Record>,
}

impl Engine {
    pub fn new(project: Project) -> Result<Self, EngineError> {
        project.validate()?;
        Ok(Self {
            project,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        })
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn revision(&self) -> u64 {
        self.project.revision
    }

    pub fn undo_stack(&self) -> &[Record] {
        &self.undo_stack
    }

    pub fn redo_stack(&self) -> &[Record] {
        &self.redo_stack
    }

    /// Dry run. Never mutates the project or history.
    pub fn propose(&self, tx: &Transaction) -> Proposal {
        let mut preview = self.project.clone();
        let mut error = None;
        let mut inverse_ops = Vec::new();

        if tx.operations.is_empty() {
            error = Some(EngineError::EmptyTransaction.to_string());
        } else if let Some(expected) = tx.base_revision {
            if expected != self.project.revision {
                error = Some(
                    EngineError::RevisionConflict {
                        expected,
                        actual: self.project.revision,
                    }
                    .to_string(),
                );
            }
        }
        if error.is_none() {
            match apply_ops(&mut preview, &tx.operations) {
                Ok(inv) => inverse_ops = inv,
                Err(err) => error = Some(err.to_string()),
            }
        }

        let diff = if error.is_none() {
            Some(crate::diff::diff_projects(&self.project, &preview))
        } else {
            None
        };
        Proposal {
            valid: error.is_none(),
            label: tx.label.clone(),
            actor: tx.actor.clone(),
            base_revision: tx.base_revision,
            current_revision: self.project.revision,
            operations: tx.operations.clone(),
            inverse_ops: if error.is_none() { inverse_ops } else { Vec::new() },
            diff,
            error,
        }
    }

    /// Apply all operations or none. The project revision increases once per
    /// committed transaction, regardless of how many operations it contains.
    pub fn apply(&mut self, tx: Transaction) -> Result<Applied, EngineError> {
        if tx.operations.is_empty() {
            return Err(EngineError::EmptyTransaction);
        }
        if let Some(expected) = tx.base_revision {
            if expected != self.project.revision {
                return Err(EngineError::RevisionConflict {
                    expected,
                    actual: self.project.revision,
                });
            }
        }
        if tx.actor.trim().is_empty() {
            return Err(EngineError::InvalidOperation("actor must not be empty".into()));
        }
        if tx.label.trim().is_empty() {
            return Err(EngineError::InvalidOperation("label must not be empty".into()));
        }

        let base_revision = self.project.revision;
        let inverse_ops = apply_ops(&mut self.project, &tx.operations)?;
        let applied_revision = self.project.revision;
        self.undo_stack.push(Record {
            label: tx.label.clone(),
            actor: tx.actor.clone(),
            base_revision,
            applied_revision,
            operations: tx.operations.clone(),
            inverse_ops: inverse_ops.clone(),
            metadata: tx.metadata,
            timestamp: now_unix(),
        });
        self.redo_stack.clear();
        Ok(Applied {
            revision: applied_revision,
            label: tx.label,
            actor: tx.actor,
            operations: tx.operations,
            inverse_ops,
        })
    }

    pub fn undo(&mut self, actor: impl Into<String>) -> Result<Applied, EngineError> {
        let record = self
            .undo_stack
            .pop()
            .ok_or(EngineError::NothingToDo { action: "undo" })?;
        let actor = actor.into();
        let base_revision = self.project.revision;
        let applied_ops = record.inverse_ops.clone();
        let redo_ops = match apply_ops(&mut self.project, &record.inverse_ops) {
            Ok(ops) => ops,
            Err(err) => {
                self.undo_stack.push(record);
                return Err(err);
            }
        };
        let applied_revision = self.project.revision;
        let label = format!("Undo: {}", record.label);
        self.redo_stack.push(Record {
            label: label.clone(),
            actor: actor.clone(),
            base_revision,
            applied_revision,
            // Re-applying the undo yields the original forward state. The
            // inverse of those operations is the undo batch itself.
            operations: redo_ops.clone(),
            inverse_ops: record.inverse_ops.clone(),
            metadata: record.metadata.clone(),
            timestamp: now_unix(),
        });
        Ok(Applied {
            revision: applied_revision,
            label,
            actor,
            operations: applied_ops,
            inverse_ops: redo_ops,
        })
    }

    pub fn redo(&mut self, actor: impl Into<String>) -> Result<Applied, EngineError> {
        let record = self
            .redo_stack
            .pop()
            .ok_or(EngineError::NothingToDo { action: "redo" })?;
        let actor = actor.into();
        let base_revision = self.project.revision;
        let applied_ops = record.operations.clone();
        let undo_ops = match apply_ops(&mut self.project, &record.operations) {
            Ok(ops) => ops,
            Err(err) => {
                self.redo_stack.push(record);
                return Err(err);
            }
        };
        let applied_revision = self.project.revision;
        let label = format!("Redo: {}", record.label);
        self.undo_stack.push(Record {
            label: label.clone(),
            actor: actor.clone(),
            base_revision,
            applied_revision,
            operations: record.operations.clone(),
            inverse_ops: undo_ops.clone(),
            metadata: record.metadata.clone(),
            timestamp: now_unix(),
        });
        Ok(Applied {
            revision: applied_revision,
            label,
            actor,
            operations: applied_ops,
            inverse_ops: undo_ops,
        })
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Applies operations atomically against `project`, returning the inverse
/// operations in the order they must be applied to undo the whole batch.
fn apply_ops(project: &mut Project, ops: &[Operation]) -> Result<Vec<Operation>, EngineError> {
    let snapshot = project.clone();
    let mut inverses: Vec<Operation> = Vec::new();
    for op in ops {
        match apply_one(project, op) {
            Ok(mut inv_for_op) => {
                inv_for_op.append(&mut inverses);
                inverses = inv_for_op;
            }
            Err(err) => {
                *project = snapshot;
                return Err(err);
            }
        }
    }
    if let Err(err) = project.validate() {
        *project = snapshot;
        return Err(err.into());
    }
    project.revision = project.revision.saturating_add(1);
    Ok(inverses)
}

fn apply_one(project: &mut Project, op: &Operation) -> Result<Vec<Operation>, EngineError> {
    match op {
        Operation::AddTrack { track } => {
            if project.sequence.track(&track.id).is_some() {
                return Err(EngineError::InvalidOperation(format!(
                    "track {} already exists",
                    track.id
                )));
            }
            project.sequence.tracks.push(track.clone());
            Ok(vec![Operation::RemoveTrack {
                track_id: track.id.clone(),
            }])
        }
        Operation::RemoveTrack { track_id } => {
            let index = track_index(project, track_id)?;
            let track = project.sequence.tracks.remove(index);
            // External transitions that touch the removed track go with it,
            // and are restored in place when the removal is undone.
            let mut removed_transitions: Vec<(usize, Transition)> = Vec::new();
            let mut i = 0;
            while i < project.sequence.transitions.len() {
                let transition = &project.sequence.transitions[i];
                if transition.to_track == track_id.as_str()
                    || transition.from_track.as_deref() == Some(track_id.as_str())
                {
                    removed_transitions.push((i, project.sequence.transitions.remove(i)));
                } else {
                    i += 1;
                }
            }
            let mut inverse = vec![Operation::RestoreTrack { index, track }];
            for (index, transition) in removed_transitions {
                inverse.push(Operation::RestoreTransition { index, transition });
            }
            Ok(inverse)
        }
        Operation::RestoreTrack { index, track } => {
            if project.sequence.track(&track.id).is_some() {
                return Err(EngineError::InvalidOperation(format!(
                    "track {} already exists",
                    track.id
                )));
            }
            let at = (*index).min(project.sequence.tracks.len());
            project.sequence.tracks.insert(at, track.clone());
            Ok(vec![Operation::RemoveTrack {
                track_id: track.id.clone(),
            }])
        }
        Operation::AddClip { track_id, clip } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            {
                let track = &project.sequence.tracks[ti];
                if track.clips.iter().any(|c| c.id == clip.id) {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {} already exists on track {}",
                        clip.id, track_id
                    )));
                }
                ensure_no_overlap(track, clip, None)?;
            }
            let track = &mut project.sequence.tracks[ti];
            track.clips.push(clip.clone());
            sort_clips(track);
            Ok(vec![Operation::RemoveClip {
                track_id: track_id.clone(),
                clip_id: clip.id.clone(),
            }])
        }
        Operation::RemoveClip { track_id, clip_id } | Operation::LiftClip { track_id, clip_id } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let clip = project.sequence.tracks[ti].clips.remove(ci);
            Ok(vec![Operation::AddClip {
                track_id: track_id.clone(),
                clip,
            }])
        }
        Operation::ExtractClip { track_id, clip_id } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let removed = project.sequence.tracks[ti].clips.remove(ci);
            let removed_end = removed.end();
            let delta = removed.duration;
            let mut moved: Vec<(String, Frame)> = Vec::new();
            {
                let track = &mut project.sequence.tracks[ti];
                for clip in &mut track.clips {
                    if clip.start >= removed_end {
                        let old_start = clip.start;
                        clip.start = clip.start - delta;
                        moved.push((clip.id.clone(), old_start));
                    }
                }
                sort_clips(track);
            }
            // Move the shifted clips back right-to-left so intermediate states
            // never overlap, then put the removed clip back in its gap.
            moved.sort_by(|a, b| b.1.cmp(&a.1));
            let mut inverse = Vec::with_capacity(moved.len() + 1);
            for (moved_id, old_start) in moved {
                inverse.push(Operation::MoveClip {
                    from_track: track_id.clone(),
                    clip_id: moved_id,
                    to_track: track_id.clone(),
                    start: old_start,
                });
            }
            inverse.push(Operation::AddClip {
                track_id: track_id.clone(),
                clip: removed,
            });
            Ok(inverse)
        }
        Operation::ReplaceClip { track_id, clip } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], &clip.id)?;
            ensure_no_overlap(&project.sequence.tracks[ti], clip, Some(&clip.id))?;
            let old = std::mem::replace(&mut project.sequence.tracks[ti].clips[ci], clip.clone());
            sort_clips(&mut project.sequence.tracks[ti]);
            Ok(vec![Operation::ReplaceClip {
                track_id: track_id.clone(),
                clip: old,
            }])
        }
        Operation::MoveClip {
            from_track,
            clip_id,
            to_track,
            start,
        } => {
            let from_i = track_index(project, from_track)?;
            let to_i = track_index(project, to_track)?;
            ensure_unlocked(&project.sequence.tracks[from_i])?;
            ensure_unlocked(&project.sequence.tracks[to_i])?;
            let ci = clip_index(&project.sequence.tracks[from_i], clip_id)?;
            let old_start = project.sequence.tracks[from_i].clips[ci].start;
            let mut clip = project.sequence.tracks[from_i].clips.remove(ci);
            clip.start = *start;
            if let Err(err) = ensure_no_overlap(&project.sequence.tracks[to_i], &clip, Some(clip_id)) {
                project.sequence.tracks[from_i].clips.insert(ci, clip);
                return Err(err);
            }
            project.sequence.tracks[to_i].clips.push(clip);
            sort_clips(&mut project.sequence.tracks[to_i]);
            Ok(vec![Operation::MoveClip {
                from_track: to_track.clone(),
                clip_id: clip_id.clone(),
                to_track: from_track.clone(),
                start: old_start,
            }])
        }
        Operation::MoveClips { moves } => {
            if moves.is_empty() {
                return Err(EngineError::InvalidOperation(
                    "move_clips requires at least one move".into(),
                ));
            }
            // Reject the same source clip appearing twice before touching
            // anything, then resolve every track and clip in the batch.
            for (i, mv) in moves.iter().enumerate() {
                if moves[..i]
                    .iter()
                    .any(|other| other.from_track == mv.from_track && other.clip_id == mv.clip_id)
                {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {} appears more than once in move_clips",
                        mv.clip_id
                    )));
                }
            }
            let mut resolved: Vec<(usize, usize, String, Frame)> = Vec::with_capacity(moves.len());
            for mv in moves {
                let from_i = track_index(project, &mv.from_track)?;
                let to_i = track_index(project, &mv.to_track)?;
                ensure_unlocked(&project.sequence.tracks[from_i])?;
                ensure_unlocked(&project.sequence.tracks[to_i])?;
                let ci = clip_index(&project.sequence.tracks[from_i], &mv.clip_id)?;
                let old_start = project.sequence.tracks[from_i].clips[ci].start;
                resolved.push((from_i, to_i, mv.clip_id.clone(), old_start));
            }
            // Lift every moved clip first so adjacent clips can travel together
            // without a transient overlap, then place them at their targets.
            let mut lifted: Vec<Clip> = Vec::with_capacity(resolved.len());
            for (from_i, _, clip_id, _) in &resolved {
                let ci = clip_index(&project.sequence.tracks[*from_i], clip_id)?;
                lifted.push(project.sequence.tracks[*from_i].clips.remove(ci));
            }
            let mut touched: Vec<usize> = Vec::with_capacity(resolved.len());
            for (i, (mv, mut clip)) in moves.iter().zip(lifted.into_iter()).enumerate() {
                let to_i = resolved[i].1;
                clip.start = mv.start;
                project.sequence.tracks[to_i].clips.push(clip);
                touched.push(to_i);
            }
            touched.sort_unstable();
            touched.dedup();
            for &ti in &touched {
                sort_clips(&mut project.sequence.tracks[ti]);
            }
            // Validate overlaps once every clip is in place so moved clips
            // cannot collide with each other or with clips that stayed put.
            for (_, to_i, clip_id, _) in &resolved {
                let track = &project.sequence.tracks[*to_i];
                let ci = clip_index(track, clip_id)?;
                ensure_no_overlap(track, &track.clips[ci], Some(clip_id))?;
            }
            let inverse = moves
                .iter()
                .zip(resolved.iter())
                .map(|(mv, (_, _, clip_id, old_start))| ClipMove {
                    from_track: mv.to_track.clone(),
                    clip_id: clip_id.clone(),
                    to_track: mv.from_track.clone(),
                    start: *old_start,
                })
                .collect();
            Ok(vec![Operation::MoveClips { moves: inverse }])
        }
        Operation::TrimClip {
            track_id,
            clip_id,
            start,
            duration,
            source_in,
        } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let old = project.sequence.tracks[ti].clips[ci].clone();
            let mut updated = old.clone();
            updated.start = *start;
            updated.duration = *duration;
            updated.source_in = *source_in;
            validate_trim(&updated)?;
            updated.effects = retime_effects_for_trim(&old, &updated);
            ensure_no_overlap(&project.sequence.tracks[ti], &updated, Some(clip_id))?;
            project.sequence.tracks[ti].clips[ci] = updated;
            sort_clips(&mut project.sequence.tracks[ti]);
            Ok(vec![Operation::ReplaceClip {
                track_id: track_id.clone(),
                clip: old,
            }])
        }
        Operation::RippleTrimClip {
            track_id,
            clip_id,
            start,
            duration,
            source_in,
        } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let old = project.sequence.tracks[ti].clips[ci].clone();
            let mut updated = old.clone();
            updated.start = *start;
            updated.duration = *duration;
            updated.source_in = *source_in;
            validate_trim(&updated)?;
            updated.effects = retime_effects_for_trim(&old, &updated);
            let old_end = old.end();
            let delta = updated.end() - old_end;
            let track = &mut project.sequence.tracks[ti];
            for (i, clip) in track.clips.iter_mut().enumerate() {
                if i != ci && clip.start >= old_end {
                    clip.start = clip.start + delta;
                }
            }
            ensure_no_overlap(track, &updated, Some(clip_id))?;
            track.clips[ci] = updated;
            sort_clips(track);
            // The inverse is the same operation with the old boundaries: the
            // shifted clips start at or after the clip's new end, so they are
            // exactly the clips the inverse ripple moves back.
            Ok(vec![Operation::RippleTrimClip {
                track_id: track_id.clone(),
                clip_id: clip_id.clone(),
                start: old.start,
                duration: old.duration,
                source_in: old.source_in,
            }])
        }
        Operation::InsertClip { track_id, clip } => {
            if clip.duration <= Frame::ZERO {
                return Err(EngineError::InvalidOperation(
                    "insert duration must be at least one frame".into(),
                ));
            }
            if clip.start < Frame::ZERO {
                return Err(EngineError::InvalidOperation(
                    "insert start must be non-negative".into(),
                ));
            }
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            if id_exists(project, &clip.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "id {} already exists",
                    clip.id
                )));
            }
            let at = clip.start;
            let duration = clip.duration;
            let straddler = project.sequence.tracks[ti]
                .clips
                .iter()
                .find(|c| c.start < at && c.end() > at)
                .cloned();
            let mut split_old: Option<Clip> = None;
            let mut split_right_id: Option<String> = None;
            if let Some(old) = straddler {
                let base = format!("{}-split-{}", old.id, at);
                let right_id = unique_generated_id(project, &base, &[clip.id.as_str()]);
                let left_duration = at - old.start;
                let mut left = old.clone();
                left.duration = left_duration;
                left.effects = slice_effects(&old.effects, Frame::ZERO, left_duration);
                let mut right_effects = slice_effects(&old.effects, left_duration, old.duration);
                let mut reserved: Vec<String> =
                    clip.effects.iter().map(|e| e.id.clone()).collect();
                reserved.extend(old.effects.iter().map(|e| e.id.clone()));
                reserved.extend(left.effects.iter().map(|e| e.id.clone()));
                rename_effects_with_fresh_ids(&mut right_effects, &right_id, project, &reserved);
                let right = Clip {
                    id: right_id.clone(),
                    source_id: old.source_id.clone(),
                    resource: old.resource.clone(),
                    start: at,
                    duration: old.end() - at,
                    source_in: old.source_in + left_duration,
                    speed: old.speed,
                    effects: right_effects,
                    label: old.label.clone(),
                    color: old.color.clone(),
                };
                let track = &mut project.sequence.tracks[ti];
                let ci = clip_index(track, &old.id)?;
                track.clips[ci] = left;
                track.clips.push(right);
                split_old = Some(old);
                split_right_id = Some(right_id);
            }
            let mut shifted: Vec<(String, Frame)> = Vec::new();
            {
                let track = &mut project.sequence.tracks[ti];
                for existing in &mut track.clips {
                    // The split right half is removed by the inverse before
                    // the shifted clips move back, so it needs no move-back.
                    if existing.start >= at {
                        let old_start = existing.start;
                        existing.start = existing.start + duration;
                        if split_right_id.as_deref() != Some(existing.id.as_str()) {
                            shifted.push((existing.id.clone(), old_start));
                        }
                    }
                }
                track.clips.push(clip.clone());
                sort_clips(track);
            }
            let mut inverse = vec![Operation::RemoveClip {
                track_id: track_id.clone(),
                clip_id: clip.id.clone(),
            }];
            if let Some(right_id) = &split_right_id {
                inverse.push(Operation::RemoveClip {
                    track_id: track_id.clone(),
                    clip_id: right_id.clone(),
                });
            }
            // Shifted clips move back left; leftmost first so each move lands
            // in the space the previous move vacated.
            shifted.sort_by(|a, b| a.1.cmp(&b.1));
            for (shifted_id, old_start) in shifted {
                inverse.push(Operation::MoveClip {
                    from_track: track_id.clone(),
                    clip_id: shifted_id,
                    to_track: track_id.clone(),
                    start: old_start,
                });
            }
            if let Some(old) = split_old {
                inverse.push(Operation::ReplaceClip {
                    track_id: track_id.clone(),
                    clip: old,
                });
            }
            Ok(inverse)
        }
        Operation::OverwriteClip { track_id, clip } => {
            if clip.duration <= Frame::ZERO {
                return Err(EngineError::InvalidOperation(
                    "overwrite duration must be at least one frame".into(),
                ));
            }
            if clip.start < Frame::ZERO {
                return Err(EngineError::InvalidOperation(
                    "overwrite start must be non-negative".into(),
                ));
            }
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            if id_exists(project, &clip.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "id {} already exists",
                    clip.id
                )));
            }
            let at = clip.start;
            let end = clip.end();
            let range = TimeRange::new(at, clip.duration);
            let covering = project.sequence.tracks[ti]
                .clips
                .iter()
                .find(|c| c.start < at && c.end() > end)
                .cloned();
            let mut split_id = covering.as_ref().map(|old| {
                unique_generated_id(
                    project,
                    &format!("{}-split-{}", old.id, end),
                    &[clip.id.as_str()],
                )
            });
            let mut new_clips: Vec<Clip> = Vec::new();
            let mut split_rights: Vec<String> = Vec::new();
            let mut trimmed_restores: Vec<Clip> = Vec::new();
            let mut fully_removed: Vec<Clip> = Vec::new();
            {
                let old_clips = std::mem::take(&mut project.sequence.tracks[ti].clips);
                let mut reserved: Vec<String> =
                    clip.effects.iter().map(|e| e.id.clone()).collect();
                for old in &old_clips {
                    reserved.extend(old.effects.iter().map(|e| e.id.clone()));
                }
                for old in old_clips {
                    if !old.range().overlaps(range) {
                        new_clips.push(old);
                        continue;
                    }
                    if old.start >= at && old.end() <= end {
                        fully_removed.push(old);
                    } else if old.start < at && old.end() > end {
                        let right_id = split_id.take().ok_or_else(|| {
                            EngineError::InvalidOperation(
                                "internal error: missing overwrite split id".into(),
                            )
                        })?;
                        let left_kept = at - old.start;
                        let right_skip = end - old.start;
                        let mut left = old.clone();
                        left.duration = left_kept;
                        left.effects = slice_effects(&old.effects, Frame::ZERO, left_kept);
                        let mut right = old.clone();
                        right.id = right_id.clone();
                        right.start = end;
                        right.duration = old.end() - end;
                        right.source_in = old.source_in + right_skip;
                        right.effects = slice_effects(&old.effects, right_skip, old.duration);
                        rename_effects_with_fresh_ids(&mut right.effects, &right_id, project, &reserved);
                        split_rights.push(right_id);
                        trimmed_restores.push(old);
                        new_clips.push(left);
                        new_clips.push(right);
                    } else if old.start < at {
                        let kept = at - old.start;
                        let mut left = old.clone();
                        left.duration = kept;
                        left.effects = slice_effects(&old.effects, Frame::ZERO, kept);
                        trimmed_restores.push(old);
                        new_clips.push(left);
                    } else {
                        let skip = end - old.start;
                        let mut right = old.clone();
                        right.start = end;
                        right.duration = old.end() - end;
                        right.source_in = old.source_in + skip;
                        right.effects = slice_effects(&old.effects, skip, old.duration);
                        trimmed_restores.push(old);
                        new_clips.push(right);
                    }
                }
                new_clips.push(clip.clone());
                let track = &mut project.sequence.tracks[ti];
                track.clips = new_clips;
                sort_clips(track);
            }
            let mut inverse = vec![Operation::RemoveClip {
                track_id: track_id.clone(),
                clip_id: clip.id.clone(),
            }];
            for right_id in split_rights {
                inverse.push(Operation::RemoveClip {
                    track_id: track_id.clone(),
                    clip_id: right_id,
                });
            }
            trimmed_restores.sort_by_key(|clip| clip.start);
            for old in trimmed_restores {
                inverse.push(Operation::ReplaceClip {
                    track_id: track_id.clone(),
                    clip: old,
                });
            }
            fully_removed.sort_by_key(|clip| clip.start);
            for old in fully_removed {
                inverse.push(Operation::AddClip {
                    track_id: track_id.clone(),
                    clip: old,
                });
            }
            Ok(inverse)
        }
        Operation::DuplicateClip {
            track_id,
            clip_id,
            new_clip_id,
            to_track,
            start,
        } => {
            let ti = track_index(project, track_id)?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let source = project.sequence.tracks[ti].clips[ci].clone();
            let target_track = to_track.clone().unwrap_or_else(|| track_id.clone());
            let tj = track_index(project, &target_track)?;
            ensure_unlocked(&project.sequence.tracks[tj])?;
            if new_clip_id == clip_id || id_exists(project, new_clip_id) {
                return Err(EngineError::InvalidOperation(format!(
                    "id {new_clip_id} already exists"
                )));
            }
            let default_start = if target_track == *track_id {
                source.end()
            } else {
                source.start
            };
            let mut copy = source;
            copy.id = new_clip_id.clone();
            copy.start = start.unwrap_or(default_start);
            let mut used_effect_ids: Vec<String> = Vec::new();
            for (index, effect) in copy.effects.iter_mut().enumerate() {
                let base = format!("{}-fx{}", new_clip_id, index + 1);
                let mut candidate = base.clone();
                let mut suffix = 2u32;
                while candidate == *new_clip_id
                    || used_effect_ids.iter().any(|used| used == &candidate)
                    || id_exists(project, &candidate)
                {
                    candidate = format!("{base}-{suffix}");
                    suffix += 1;
                }
                used_effect_ids.push(candidate.clone());
                effect.id = candidate;
            }
            ensure_no_overlap(&project.sequence.tracks[tj], &copy, None)?;
            let track = &mut project.sequence.tracks[tj];
            track.clips.push(copy);
            sort_clips(track);
            Ok(vec![Operation::RemoveClip {
                track_id: target_track,
                clip_id: new_clip_id.clone(),
            }])
        }
        Operation::ReorderTrack { track_id, to_index } => {
            let from_index = track_index(project, track_id)?;
            let len = project.sequence.tracks.len();
            if *to_index >= len {
                return Err(EngineError::InvalidOperation(format!(
                    "track index {to_index} is out of range (0..{len})"
                )));
            }
            let track = project.sequence.tracks.remove(from_index);
            project.sequence.tracks.insert(*to_index, track);
            Ok(vec![Operation::ReorderTrack {
                track_id: track_id.clone(),
                to_index: from_index,
            }])
        }
        Operation::SetTrackState {
            track_id,
            muted,
            hidden,
            locked,
        } => {
            if muted.is_none() && hidden.is_none() && locked.is_none() {
                return Err(EngineError::InvalidOperation(
                    "set-track-state needs at least one of muted, hidden, locked".into(),
                ));
            }
            let ti = track_index(project, track_id)?;
            let track = &mut project.sequence.tracks[ti];
            let old = (track.muted, track.hidden, track.locked);
            if let Some(value) = muted {
                track.muted = *value;
            }
            if let Some(value) = hidden {
                track.hidden = *value;
            }
            if let Some(value) = locked {
                track.locked = *value;
            }
            Ok(vec![Operation::SetTrackState {
                track_id: track_id.clone(),
                muted: Some(old.0),
                hidden: Some(old.1),
                locked: Some(old.2),
            }])
        }
        Operation::JlCut {
            track_id,
            outgoing_clip_id,
            incoming_clip_id,
            frames,
        } => {
            let ti = track_index(project, track_id)?;
            let track = &project.sequence.tracks[ti];
            ensure_unlocked(track)?;
            if track.kind != crate::model::TrackKind::Audio {
                return Err(EngineError::InvalidOperation(format!(
                    "J/L cut applies to an audio track; {track_id} is not audio"
                )));
            }
            if *frames == 0 {
                return Err(EngineError::InvalidOperation(
                    "J/L cut needs a non-zero frame offset".into(),
                ));
            }
            let Some(offset) = frames.checked_abs() else {
                return Err(EngineError::InvalidOperation(format!(
                    "J/L cut offset {frames} is out of range"
                )));
            };
            if outgoing_clip_id == incoming_clip_id {
                return Err(EngineError::InvalidOperation(
                    "J/L cut needs two different clips".into(),
                ));
            }
            let oi = clip_index(track, outgoing_clip_id)?;
            let ii = clip_index(track, incoming_clip_id)?;
            let old_out = track.clips[oi].clone();
            let old_in = track.clips[ii].clone();
            if old_out.end() != old_in.start {
                return Err(EngineError::InvalidOperation(format!(
                    "clips {outgoing_clip_id} (ends at {}) and {incoming_clip_id} (starts at {}) do not meet at a cut point",
                    old_out.end().get(),
                    old_in.start.get()
                )));
            }
            let n = Frame(offset);
            let mut new_out = old_out.clone();
            let mut new_in = old_in.clone();
            if *frames > 0 {
                // J-cut: incoming audio starts earlier, outgoing audio ends earlier.
                new_out.duration = old_out.duration - n;
                new_in.start = old_in.start - n;
                new_in.duration = old_in.duration + n;
                new_in.source_in = old_in.source_in - n;
            } else {
                // L-cut: outgoing audio runs later, incoming audio starts later.
                new_out.duration = old_out.duration + n;
                new_in.start = old_in.start + n;
                new_in.duration = old_in.duration - n;
                new_in.source_in = old_in.source_in + n;
            }
            validate_trim(&new_out)?;
            validate_trim(&new_in)?;
            if *frames < 0 {
                let Some(source_id) = &old_out.source_id else {
                    return Err(EngineError::InvalidOperation(format!(
                        "L-cut needs source media past the end of clip {outgoing_clip_id}"
                    )));
                };
                let source = project.bin.iter().find(|s| &s.id == source_id);
                match source {
                    Some(source) => {
                        if let Some(length) = source.length {
                            if new_out.source_in + new_out.duration > length {
                                return Err(EngineError::InvalidOperation(format!(
                                    "L-cut by {offset} frames runs past the end of clip {outgoing_clip_id}'s source ({} frames)",
                                    length.get()
                                )));
                            }
                        }
                    }
                    None => {
                        return Err(EngineError::InvalidOperation(format!(
                            "clip {outgoing_clip_id} references unknown source {source_id}"
                        )));
                    }
                }
            }
            new_out.effects = retime_effects_for_trim(&old_out, &new_out);
            new_in.effects = retime_effects_for_trim(&old_in, &new_in);
            project.sequence.tracks[ti].clips[oi] = new_out;
            project.sequence.tracks[ti].clips[ii] = new_in;
            sort_clips(&mut project.sequence.tracks[ti]);
            let inverse_out = Operation::ReplaceClip {
                track_id: track_id.clone(),
                clip: old_out,
            };
            let inverse_in = Operation::ReplaceClip {
                track_id: track_id.clone(),
                clip: old_in,
            };
            // Undo order matters: the clip that moved into the other's old
            // range must move back first so each ReplaceClip sees no overlap.
            if *frames > 0 {
                Ok(vec![inverse_in, inverse_out])
            } else {
                Ok(vec![inverse_out, inverse_in])
            }
        }
        Operation::SetClipSpeed {
            track_id,
            clip_id,
            speed,
        } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let old = project.sequence.tracks[ti].clips[ci].clone();
            if old.source_id.is_none() {
                return Err(EngineError::InvalidOperation(format!(
                    "clip {clip_id} is not backed by a bin source and cannot change speed"
                )));
            }
            if !speed.is_finite() || !(0.01..=20.0).contains(speed) {
                return Err(EngineError::InvalidOperation(format!(
                    "speed {speed} is outside 0.01..=20"
                )));
            }
            if (speed - old.speed).abs() < 1e-9 {
                return Err(EngineError::InvalidOperation(format!(
                    "clip {clip_id} already runs at speed {}",
                    old.speed
                )));
            }
            let ratio = old.speed / speed;
            let duration = Frame(((old.duration.get() as f64) * ratio).round() as i64);
            if duration < Frame(1) {
                return Err(EngineError::InvalidOperation(format!(
                    "speed {speed} would shorten clip {clip_id} below one frame"
                )));
            }
            let source_in = Frame(((old.source_in.get() as f64) * ratio).round() as i64);
            let frame_rate = project.profile.frame_rate;
            let mut updated = old.clone();
            updated.speed = *speed;
            updated.duration = duration;
            updated.source_in = source_in;
            // Keep the animation anchored to the same source frames: a clip
            // running faster has fewer output frames, so clip-relative effect
            // times scale by the same ratio as duration and source_in.
            updated.effects = retime_effects(
                &old.effects,
                frame_rate,
                old.source_in,
                source_in,
                duration,
                |frame| frame * ratio,
                |frame| frame / ratio,
            );
            ensure_no_overlap(&project.sequence.tracks[ti], &updated, Some(clip_id))?;
            project.sequence.tracks[ti].clips[ci] = updated;
            Ok(vec![Operation::ReplaceClip {
                track_id: track_id.clone(),
                clip: old,
            }])
        }
        Operation::SetClipSpeedRamp {
            track_id,
            clip_id,
            points,
        } => {
            crate::operation::validate_speed_ramp(points)
                .map_err(EngineError::InvalidOperation)?;
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let old = project.sequence.tracks[ti].clips[ci].clone();
            if old.source_id.is_none() {
                return Err(EngineError::InvalidOperation(format!(
                    "clip {clip_id} is not backed by a bin source and cannot ramp speed"
                )));
            }
            // Total source content in source frames; the segments together
            // cover exactly the same source range as the original clip.
            let total_source = ((old.duration.get() as f64) * old.speed).round() as i64;
            if total_source < points.len() as i64 {
                return Err(EngineError::InvalidOperation(format!(
                    "clip {clip_id} has {total_source} source frame(s), too few for {} ramp segment(s)",
                    points.len()
                )));
            }
            let mut bounds: Vec<i64> = points
                .iter()
                .map(|p| ((p.at * total_source as f64).round() as i64).clamp(0, total_source))
                .collect();
            bounds.push(total_source);
            for (index, window) in bounds.windows(2).enumerate() {
                if window[1] <= window[0] {
                    return Err(EngineError::InvalidOperation(format!(
                        "speed ramp point {index} leaves no source frames for segment {} of clip {clip_id}",
                        index + 1
                    )));
                }
            }
            let source_start = old.source_in.get() as f64 * old.speed;
            let mut reserved: Vec<String> = old.effects.iter().map(|e| e.id.clone()).collect();
            let mut segments: Vec<Clip> = Vec::with_capacity(points.len());
            let mut timeline_offset = 0i64;
            for (index, point) in points.iter().enumerate() {
                let span = bounds[index + 1] - bounds[index];
                let duration = ((span as f64) / point.speed).round().max(1.0) as i64;
                let source_pos = source_start + bounds[index] as f64;
                let source_in = (source_pos / point.speed).round().max(0.0) as i64;
                let segment_id = if index == 0 {
                    old.id.clone()
                } else {
                    let refs: Vec<&str> = reserved.iter().map(String::as_str).collect();
                    unique_generated_id(
                        project,
                        &format!("{}-ramp{}", old.id, index + 1),
                        &refs,
                    )
                };
                reserved.push(segment_id.clone());
                // Re-time effects into this segment's output time: clip frames
                // are anchored to source frames, so the segment only keeps the
                // part of the animation that falls inside its source window.
                let frame_rate = project.profile.frame_rate;
                let segment_speed = point.speed;
                let old_speed = old.speed;
                let lower = bounds[index] as f64;
                let mut effects = retime_effects(
                    &old.effects,
                    frame_rate,
                    old.source_in,
                    Frame(source_in),
                    Frame(duration),
                    |frame| (frame * old_speed - lower) / segment_speed,
                    |frame| (lower + frame * segment_speed) / old_speed,
                );
                if index > 0 && !effects.is_empty() {
                    rename_effects_with_fresh_ids(&mut effects, &segment_id, project, &reserved);
                    reserved.extend(effects.iter().map(|e| e.id.clone()));
                }
                segments.push(Clip {
                    id: segment_id,
                    source_id: old.source_id.clone(),
                    resource: old.resource.clone(),
                    start: Frame(old.start.get() + timeline_offset),
                    duration: Frame(duration),
                    source_in: Frame(source_in),
                    speed: point.speed,
                    effects,
                    label: old.label.clone(),
                    color: old.color.clone(),
                });
                timeline_offset += duration;
            }
            // The ramp may lengthen (or shorten) the clip; make sure the new
            // total range does not collide with a neighbour.
            if let Some(last) = segments.last() {
                ensure_no_overlap(&project.sequence.tracks[ti], last, Some(clip_id))?;
            }
            let mut inverse = Vec::with_capacity(segments.len());
            for segment in segments.iter().skip(1) {
                inverse.push(Operation::RemoveClip {
                    track_id: track_id.clone(),
                    clip_id: segment.id.clone(),
                });
            }
            inverse.push(Operation::ReplaceClip {
                track_id: track_id.clone(),
                clip: old,
            });
            let track = &mut project.sequence.tracks[ti];
            track.clips[ci] = segments.remove(0);
            track.clips.extend(segments);
            sort_clips(track);
            Ok(inverse)
        }
        Operation::SetClipGrade {
            track_id,
            clip_id,
            grade,
        } => {
            use crate::color::{COLOR_GRADE_EFFECT_ID, COLOR_GRADE_SERVICE};
            grade.validate().map_err(EngineError::InvalidOperation)?;
            let ti = track_index(project, track_id)?;
            if project.sequence.tracks[ti].kind != crate::model::TrackKind::Video {
                return Err(EngineError::InvalidOperation(format!(
                    "colour grade applies to a video track; {track_id} is not a video track"
                )));
            }
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let existing = find_effect_slot(
                &project.sequence.tracks[ti].clips[ci].effects,
                COLOR_GRADE_EFFECT_ID,
            );
            if grade.is_neutral() {
                let Some(index) = existing else {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {clip_id} already has a neutral colour grade"
                    )));
                };
                if project.sequence.tracks[ti].clips[ci].effects[index].service
                    != COLOR_GRADE_SERVICE
                {
                    return Err(EngineError::InvalidOperation(format!(
                        "effect {COLOR_GRADE_EFFECT_ID} on {clip_id} is not a colour grade"
                    )));
                }
                let removed = project.sequence.tracks[ti].clips[ci]
                    .effects
                    .remove(index);
                return Ok(vec![Operation::AddEffect {
                    track_id: track_id.clone(),
                    clip_id: Some(clip_id.clone()),
                    effect: removed,
                }]);
            }
            let mut next = grade.effect();
            if let Some(index) = existing {
                let effects = &mut project.sequence.tracks[ti].clips[ci].effects;
                if effects[index].service != COLOR_GRADE_SERVICE {
                    return Err(EngineError::InvalidOperation(format!(
                        "effect {COLOR_GRADE_EFFECT_ID} on {clip_id} is not a colour grade"
                    )));
                }
                if effect_same_config(&effects[index], &next) {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {clip_id} already has that colour grade"
                    )));
                }
                next.id = effects[index].id.clone();
                let old = std::mem::replace(&mut effects[index], next);
                return Ok(vec![Operation::UpdateEffect {
                    track_id: track_id.clone(),
                    clip_id: Some(clip_id.clone()),
                    effect: old,
                }]);
            }
            next.id = unique_effect_id(project, COLOR_GRADE_EFFECT_ID);
            let effect_id = next.id.clone();
            project.sequence.tracks[ti].clips[ci].effects.push(next);
            Ok(vec![Operation::RemoveEffect {
                track_id: track_id.clone(),
                clip_id: Some(clip_id.clone()),
                effect_id,
            }])
        }
        Operation::SetClipMotion {
            track_id,
            clip_id,
            motion,
        } => {
            use crate::motion::{MOTION_EFFECT_ID, MOTION_EFFECT_SERVICE};
            motion.validate().map_err(EngineError::InvalidOperation)?;
            let ti = track_index(project, track_id)?;
            if project.sequence.tracks[ti].kind != crate::model::TrackKind::Video {
                return Err(EngineError::InvalidOperation(format!(
                    "motion applies to a video track; {track_id} is not a video track"
                )));
            }
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let existing = find_effect_slot(
                &project.sequence.tracks[ti].clips[ci].effects,
                MOTION_EFFECT_ID,
            );
            if motion.is_neutral() {
                let Some(index) = existing else {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {clip_id} already has neutral motion"
                    )));
                };
                if project.sequence.tracks[ti].clips[ci].effects[index].service
                    != MOTION_EFFECT_SERVICE
                {
                    return Err(EngineError::InvalidOperation(format!(
                        "effect {MOTION_EFFECT_ID} on {clip_id} is not a motion effect"
                    )));
                }
                let removed = project.sequence.tracks[ti].clips[ci]
                    .effects
                    .remove(index);
                return Ok(vec![Operation::AddEffect {
                    track_id: track_id.clone(),
                    clip_id: Some(clip_id.clone()),
                    effect: removed,
                }]);
            }
            let mut next = motion.effect();
            if let Some(index) = existing {
                let effects = &mut project.sequence.tracks[ti].clips[ci].effects;
                if effects[index].service != MOTION_EFFECT_SERVICE {
                    return Err(EngineError::InvalidOperation(format!(
                        "effect {MOTION_EFFECT_ID} on {clip_id} is not a motion effect"
                    )));
                }
                if effect_same_config(&effects[index], &next) {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {clip_id} already has that motion"
                    )));
                }
                next.id = effects[index].id.clone();
                let old = std::mem::replace(&mut effects[index], next);
                return Ok(vec![Operation::UpdateEffect {
                    track_id: track_id.clone(),
                    clip_id: Some(clip_id.clone()),
                    effect: old,
                }]);
            }
            next.id = unique_effect_id(project, MOTION_EFFECT_ID);
            let effect_id = next.id.clone();
            project.sequence.tracks[ti].clips[ci].effects.push(next);
            Ok(vec![Operation::RemoveEffect {
                track_id: track_id.clone(),
                clip_id: Some(clip_id.clone()),
                effect_id,
            }])
        }
        Operation::SetClipLut {
            track_id,
            clip_id,
            path,
        } => {
            use crate::color::{lut_effect, validate_lut_path, LUT_EFFECT_ID, LUT_EFFECT_SERVICE};
            let ti = track_index(project, track_id)?;
            if project.sequence.tracks[ti].kind != crate::model::TrackKind::Video {
                return Err(EngineError::InvalidOperation(format!(
                    "LUT applies to a video track; {track_id} is not a video track"
                )));
            }
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let existing = find_effect_slot(
                &project.sequence.tracks[ti].clips[ci].effects,
                LUT_EFFECT_ID,
            );
            if path.trim().is_empty() {
                let Some(index) = existing else {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {clip_id} has no LUT to clear"
                    )));
                };
                if project.sequence.tracks[ti].clips[ci].effects[index].service
                    != LUT_EFFECT_SERVICE
                {
                    return Err(EngineError::InvalidOperation(format!(
                        "effect {LUT_EFFECT_ID} on {clip_id} is not a LUT"
                    )));
                }
                let removed = project.sequence.tracks[ti].clips[ci]
                    .effects
                    .remove(index);
                return Ok(vec![Operation::AddEffect {
                    track_id: track_id.clone(),
                    clip_id: Some(clip_id.clone()),
                    effect: removed,
                }]);
            }
            let path = validate_lut_path(path).map_err(EngineError::InvalidOperation)?;
            let mut next = lut_effect(&path);
            if let Some(index) = existing {
                let effects = &mut project.sequence.tracks[ti].clips[ci].effects;
                if effects[index].service != LUT_EFFECT_SERVICE {
                    return Err(EngineError::InvalidOperation(format!(
                        "effect {LUT_EFFECT_ID} on {clip_id} is not a LUT"
                    )));
                }
                if effect_same_config(&effects[index], &next) {
                    return Err(EngineError::InvalidOperation(format!(
                        "clip {clip_id} already uses that LUT"
                    )));
                }
                next.id = effects[index].id.clone();
                let old = std::mem::replace(&mut effects[index], next);
                return Ok(vec![Operation::UpdateEffect {
                    track_id: track_id.clone(),
                    clip_id: Some(clip_id.clone()),
                    effect: old,
                }]);
            }
            next.id = unique_effect_id(project, LUT_EFFECT_ID);
            let effect_id = next.id.clone();
            project.sequence.tracks[ti].clips[ci].effects.push(next);
            Ok(vec![Operation::RemoveEffect {
                track_id: track_id.clone(),
                clip_id: Some(clip_id.clone()),
                effect_id,
            }])
        }
        Operation::SetTrackMix {
            track_id,
            gain_db,
            pan,
        } => {
            use crate::model::TrackKind;
            if gain_db.is_none() && pan.is_none() {
                return Err(EngineError::InvalidOperation(
                    "set-track-mix needs gain_db, pan, or both".into(),
                ));
            }
            let ti = track_index(project, track_id)?;
            if project.sequence.tracks[ti].kind != TrackKind::Audio {
                return Err(EngineError::InvalidOperation(format!(
                    "track {track_id} is not an audio track"
                )));
            }
            let old = project
                .track_mix
                .get(track_id)
                .copied()
                .unwrap_or_default();
            let mut next = old;
            if let Some(value) = gain_db {
                if !value.is_finite() || !(-60.0..=24.0).contains(value) {
                    return Err(EngineError::InvalidOperation(format!(
                        "gain_db {value} is outside -60..=24"
                    )));
                }
                next.gain_db = *value;
            }
            if let Some(value) = pan {
                if !value.is_finite() || !(-1.0..=1.0).contains(value) {
                    return Err(EngineError::InvalidOperation(format!(
                        "pan {value} is outside -1..=1"
                    )));
                }
                next.pan = *value;
            }
            if next.is_default() {
                project.track_mix.remove(track_id);
            } else {
                project.track_mix.insert(track_id.clone(), next);
            }
            // Inverse restores the previous value (or removes the entry when
            // the track had no non-default mixer state).
            Ok(vec![if old.is_default() {
                Operation::SetTrackMix {
                    track_id: track_id.clone(),
                    gain_db: Some(0.0),
                    pan: Some(0.0),
                }
            } else {
                Operation::SetTrackMix {
                    track_id: track_id.clone(),
                    gain_db: Some(old.gain_db),
                    pan: Some(old.pan),
                }
            }])
        }
        Operation::SplitClip {
            track_id,
            clip_id,
            at,
            new_clip_id,
        } => {
            if new_clip_id == clip_id {
                return Err(EngineError::InvalidOperation(
                    "split requires a new unique clip id".into(),
                ));
            }
            if id_exists(project, new_clip_id) {
                return Err(EngineError::InvalidOperation(format!(
                    "id {new_clip_id} already exists"
                )));
            }
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let ci = clip_index(&project.sequence.tracks[ti], clip_id)?;
            let old = project.sequence.tracks[ti].clips[ci].clone();
            if *at <= old.start || *at >= old.end() {
                return Err(EngineError::InvalidOperation(format!(
                    "split frame {at} must be strictly inside clip [{} , {})",
                    old.start,
                    old.end()
                )));
            }
            let left_duration = *at - old.start;
            let mut left = old.clone();
            left.duration = left_duration;
            left.effects = slice_effects(&old.effects, Frame::ZERO, left_duration);
            let mut right_effects = slice_effects(&old.effects, left_duration, old.duration);
            let reserved: Vec<String> = old.effects.iter().map(|e| e.id.clone()).collect();
            rename_effects_with_fresh_ids(&mut right_effects, new_clip_id, project, &reserved);
            let right = Clip {
                id: new_clip_id.clone(),
                source_id: old.source_id.clone(),
                resource: old.resource.clone(),
                start: *at,
                duration: old.end() - *at,
                source_in: old.source_in + left_duration,
                speed: old.speed,
                effects: right_effects,
                label: old.label.clone(),
                color: old.color.clone(),
            };
            project.sequence.tracks[ti].clips[ci] = left;
            project.sequence.tracks[ti].clips.push(right);
            sort_clips(&mut project.sequence.tracks[ti]);
            Ok(vec![
                Operation::RemoveClip {
                    track_id: track_id.clone(),
                    clip_id: new_clip_id.clone(),
                },
                Operation::ReplaceClip {
                    track_id: track_id.clone(),
                    clip: old,
                },
            ])
        }
        Operation::AddEffect {
            track_id,
            clip_id,
            effect,
        } => {
            if id_exists(project, &effect.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "effect id {} already exists",
                    effect.id
                )));
            }
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let track = &mut project.sequence.tracks[ti];
            if let Some(cid) = clip_id {
                let ci = clip_index(track, cid)?;
                track.clips[ci].effects.push(effect.clone());
            } else {
                track.effects.push(effect.clone());
            }
            Ok(vec![Operation::RemoveEffect {
                track_id: track_id.clone(),
                clip_id: clip_id.clone(),
                effect_id: effect.id.clone(),
            }])
        }
        Operation::UpdateEffect {
            track_id,
            clip_id,
            effect,
        } => {
            crate::keyframes::validate_effect_animation(effect)
                .map_err(EngineError::InvalidOperation)?;
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let track = &mut project.sequence.tracks[ti];
            let effects = match clip_id {
                Some(cid) => {
                    let ci = clip_index(track, cid)?;
                    &mut track.clips[ci].effects
                }
                None => &mut track.effects,
            };
            let ei = effects
                .iter()
                .position(|e| e.id == effect.id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!(
                        "effect {} not found on {track_id}",
                        effect.id
                    ))
                })?;
            let old = std::mem::replace(&mut effects[ei], effect.clone());
            Ok(vec![Operation::UpdateEffect {
                track_id: track_id.clone(),
                clip_id: clip_id.clone(),
                effect: old,
            }])
        }
        Operation::RemoveEffect {
            track_id,
            clip_id,
            effect_id,
        } => {
            let ti = track_index(project, track_id)?;
            ensure_unlocked(&project.sequence.tracks[ti])?;
            let track = &mut project.sequence.tracks[ti];
            let effects = match clip_id {
                Some(cid) => {
                    let ci = clip_index(track, cid)?;
                    &mut track.clips[ci].effects
                }
                None => &mut track.effects,
            };
            let ei = effects
                .iter()
                .position(|e| e.id == *effect_id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!("effect {effect_id} not found on {track_id}"))
                })?;
            let effect: Effect = effects.remove(ei);
            Ok(vec![Operation::AddEffect {
                track_id: track_id.clone(),
                clip_id: clip_id.clone(),
                effect,
            }])
        }
        Operation::AddTransition { transition } => {
            if transition.service.trim().is_empty() {
                return Err(EngineError::InvalidOperation(format!(
                    "transition {} needs a service",
                    transition.id
                )));
            }
            if id_exists(project, &transition.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "id {} already exists",
                    transition.id
                )));
            }
            validate_transition_tracks(project, transition)?;
            project.sequence.transitions.push(transition.clone());
            Ok(vec![Operation::RemoveTransition {
                transition_id: transition.id.clone(),
            }])
        }
        Operation::UpdateTransition { transition } => {
            if transition.service.trim().is_empty() {
                return Err(EngineError::InvalidOperation(format!(
                    "transition {} needs a service",
                    transition.id
                )));
            }
            validate_transition_tracks(project, transition)?;
            let existing = project
                .sequence
                .transitions
                .iter_mut()
                .find(|t| t.id == transition.id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!(
                        "transition {} not found",
                        transition.id
                    ))
                })?;
            let previous = std::mem::replace(existing, transition.clone());
            Ok(vec![Operation::UpdateTransition {
                transition: previous,
            }])
        }
        Operation::RemoveTransition { transition_id } => {
            let index = project
                .sequence
                .transitions
                .iter()
                .position(|t| t.id == *transition_id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!(
                        "transition {transition_id} not found"
                    ))
                })?;
            let transition = project.sequence.transitions.remove(index);
            Ok(vec![Operation::RestoreTransition { index, transition }])
        }
        Operation::RestoreTransition { index, transition } => {
            if id_exists(project, &transition.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "id {} already exists",
                    transition.id
                )));
            }
            validate_transition_tracks(project, transition)?;
            let at = (*index).min(project.sequence.transitions.len());
            project.sequence.transitions.insert(at, transition.clone());
            Ok(vec![Operation::RemoveTransition {
                transition_id: transition.id.clone(),
            }])
        }
        Operation::AddMarker { marker } => {
            let mut marker = marker.clone();
            normalize_marker(project, &mut marker)?;
            if project.markers.iter().any(|m| m.id == marker.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "marker {} already exists",
                    marker.id
                )));
            }
            project.markers.push(marker.clone());
            project.markers.sort_by_key(|m| m.frame);
            Ok(vec![Operation::RemoveMarker {
                marker_id: marker.id.clone(),
            }])
        }
        Operation::UpdateMarker { marker } => {
            let mut marker = marker.clone();
            let mi = project
                .markers
                .iter()
                .position(|m| m.id == marker.id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!("marker {} not found", marker.id))
                })?;
            normalize_marker(project, &mut marker)?;
            let old = std::mem::replace(&mut project.markers[mi], marker);
            project.markers.sort_by_key(|m| m.frame);
            Ok(vec![Operation::UpdateMarker { marker: old }])
        }
        Operation::RemoveMarker { marker_id } => {
            let mi = project
                .markers
                .iter()
                .position(|m| m.id == *marker_id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!("marker {marker_id} not found"))
                })?;
            let marker = project.markers.remove(mi);
            Ok(vec![Operation::AddMarker { marker }])
        }
        Operation::SetZone { zone } => {
            let old = project.zone;
            project.zone = *zone;
            Ok(vec![Operation::SetZone { zone: old }])
        }
        Operation::SetProfile { profile } => {
            let old = project.profile.clone();
            project.profile = profile.clone();
            Ok(vec![Operation::SetProfile { profile: old }])
        }
        Operation::AddSource { source } => {
            if project.bin.iter().any(|s| s.id == source.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "source {} already exists",
                    source.id
                )));
            }
            if source.service.trim().is_empty() {
                return Err(EngineError::InvalidOperation(format!(
                    "source {} needs a non-empty service",
                    source.id
                )));
            }
            let mut source = source.clone();
            if source.title.is_some() {
                if source.service != MLT_TITLE_SERVICE {
                    return Err(EngineError::InvalidOperation(format!(
                        "source {} carries title data but uses service '{}'",
                        source.id, source.service
                    )));
                }
                let title = source.title.as_ref().expect("checked above");
                let normalized = title
                    .normalized()
                    .map_err(|reason| EngineError::InvalidOperation(format!("invalid title: {reason}")))?;
                source.title = Some(normalized);
            } else if source.service == MLT_TITLE_SERVICE && source.resource.trim().is_empty() {
                return Err(EngineError::InvalidOperation(format!(
                    "title source {} needs title data (text, size and colour)",
                    source.id
                )));
            }
            if !source.allows_empty_resource() && source.resource.trim().is_empty() {
                return Err(EngineError::InvalidOperation(format!(
                    "source {} needs a non-empty resource",
                    source.id
                )));
            }
            crate::library::normalize_source_extra(&mut source.extra).map_err(|reason| {
                EngineError::InvalidOperation(format!("invalid source metadata: {reason}"))
            })?;
            project.bin.push(source.clone());
            Ok(vec![Operation::RemoveSource {
                source_id: source.id.clone(),
            }])
        }
        Operation::UpdateTitle { source_id, title } => {
            let source = project
                .bin
                .iter_mut()
                .find(|s| s.id == *source_id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!("source {source_id} not found"))
                })?;
            let Some(previous) = source.title.clone() else {
                return Err(EngineError::InvalidOperation(format!(
                    "source {source_id} is not a title"
                )));
            };
            if source.service != MLT_TITLE_SERVICE {
                return Err(EngineError::InvalidOperation(format!(
                    "source {source_id} is not a title"
                )));
            }
            let normalized = title
                .normalized()
                .map_err(|reason| EngineError::InvalidOperation(format!("invalid title: {reason}")))?;
            // A locked track pins its clips: refuse title edits while any clip
            // using the title sits on one (a shared title affects every clip).
            for track in &project.sequence.tracks {
                if track.locked
                    && track
                        .clips
                        .iter()
                        .any(|clip| clip.source_id.as_deref() == Some(source_id.as_str()))
                {
                    return Err(EngineError::InvalidOperation(format!(
                        "track {} is locked",
                        track.id
                    )));
                }
            }
            source.title = Some(normalized);
            Ok(vec![Operation::UpdateTitle {
                source_id: source_id.clone(),
                title: previous,
            }])
        }
        Operation::SetSourceMetadata {
            source_id,
            favorite,
            keywords,
        } => {
            let index = project
                .bin
                .iter()
                .position(|s| s.id == *source_id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!("source {source_id} not found"))
                })?;
            let previous = crate::library::source_metadata(&project.bin[index]);
            let normalized = crate::library::normalize_keywords(keywords)
                .map_err(|reason| EngineError::InvalidOperation(format!("invalid keywords: {reason}")))?;
            let keywords_unchanged = previous.keywords.len() == normalized.len()
                && previous
                    .keywords
                    .iter()
                    .zip(&normalized)
                    .all(|(old, new)| old.eq_ignore_ascii_case(new));
            if previous.favorite == *favorite && keywords_unchanged {
                return Err(EngineError::InvalidOperation(format!(
                    "source {source_id} metadata is unchanged"
                )));
            }
            let next = crate::library::SourceMetadata {
                favorite: *favorite,
                keywords: normalized,
            };
            crate::library::set_source_metadata(&mut project.bin[index], &next);
            Ok(vec![Operation::SetSourceMetadata {
                source_id: source_id.clone(),
                favorite: previous.favorite,
                keywords: previous.keywords,
            }])
        }
        Operation::RemoveSource { source_id } => {
            let index = project
                .bin
                .iter()
                .position(|s| s.id == *source_id)
                .ok_or_else(|| {
                    EngineError::InvalidOperation(format!("source {source_id} not found"))
                })?;
            for track in &project.sequence.tracks {
                for clip in &track.clips {
                    if clip.source_id.as_deref() == Some(source_id.as_str()) {
                        return Err(EngineError::InvalidOperation(format!(
                            "source {source_id} is in use by clip {} on track {}",
                            clip.id, track.id
                        )));
                    }
                }
            }
            let source = project.bin.remove(index);
            Ok(vec![Operation::RestoreSource { index, source }])
        }
        Operation::RestoreSource { index, source } => {
            if project.bin.iter().any(|s| s.id == source.id) {
                return Err(EngineError::InvalidOperation(format!(
                    "source {} already exists",
                    source.id
                )));
            }
            let at = (*index).min(project.bin.len());
            project.bin.insert(at, source.clone());
            Ok(vec![Operation::RemoveSource {
                source_id: source.id.clone(),
            }])
        }
    }
}

/// Canonicalise a marker before it enters the model: it always references a
/// concrete category (creating one when needed) and a positive frame/duration.
fn normalize_marker(project: &mut Project, marker: &mut Marker) -> Result<(), EngineError> {
    if marker.frame < Frame::ZERO {
        return Err(EngineError::InvalidOperation(format!(
            "marker {} has a negative frame",
            marker.id
        )));
    }
    if marker.duration.is_some_and(|d| d <= Frame::ZERO) {
        return Err(EngineError::InvalidOperation(format!(
            "marker {} duration must be at least one frame",
            marker.id
        )));
    }
    let category = resolve_marker_category(
        &mut project.marker_categories,
        marker.category.as_deref(),
        marker.color.as_deref(),
    );
    marker.category = Some(category.name);
    marker.color = Some(category.color);
    Ok(())
}

fn track_index(project: &Project, track_id: &str) -> Result<usize, EngineError> {
    project
        .sequence
        .track_index(track_id)
        .ok_or_else(|| EngineError::InvalidOperation(format!("track {track_id} not found")))
}

fn clip_index(track: &Track, clip_id: &str) -> Result<usize, EngineError> {
    track
        .clips
        .iter()
        .position(|c| c.id == clip_id)
        .ok_or_else(|| {
            EngineError::InvalidOperation(format!(
                "clip {clip_id} not found on track {}",
                track.id
            ))
        })
}

fn ensure_unlocked(track: &Track) -> Result<(), EngineError> {
    if track.locked {
        return Err(EngineError::InvalidOperation(format!(
            "track {} is locked",
            track.id
        )));
    }
    Ok(())
}

/// Re-time a clip's effects from one clip time base to another.
///
/// `old_base` and `new_base` are the clip's `source_in` values (the offsets
/// added to clip-relative effect times when written to producer time).
/// `map_frame` converts an old clip-relative frame to a new clip-relative
/// frame and `unmap_frame` is its inverse, used to sample boundary values.
/// Typed keyframes and `in_range` are mapped in clip-relative frames; verbatim
/// animation strings in `params` (extra animated parameters kept as text) are
/// mapped in producer-absolute frames so they stay aligned with the picture.
/// Effects whose range maps outside `[0, new_duration)` are dropped.
fn retime_effects<M, U>(
    effects: &[Effect],
    rate: FrameRate,
    old_base: Frame,
    new_base: Frame,
    new_duration: Frame,
    map_frame: M,
    unmap_frame: U,
) -> Vec<Effect>
where
    M: Fn(f64) -> f64 + Copy,
    U: Fn(f64) -> f64 + Copy,
{
    let old_base_f = old_base.get() as f64;
    let new_base_f = new_base.get() as f64;
    effects
        .iter()
        .filter_map(|effect| {
            let in_range = match effect.in_range {
                Some(range) => {
                    let start = Frame(map_frame(range.start.get() as f64).round() as i64)
                        .clamp(Frame::ZERO, new_duration);
                    let end = Frame(map_frame(range.end().get() as f64).round() as i64)
                        .clamp(Frame::ZERO, new_duration);
                    if end <= start {
                        return None;
                    }
                    Some(TimeRange::new(start, end - start))
                }
                None => None,
            };
            let keyframes =
                retime_keyframes(&effect.keyframes, map_frame, unmap_frame, new_duration);
            let keyframe_param = if keyframes.is_empty() {
                None
            } else {
                effect.keyframe_param.clone()
            };
            let params = effect
                .params
                .iter()
                .map(|(name, value)| {
                    let value = match value {
                        ParamValue::Text(text) if text.contains('=') => {
                            let mapped = retime_animation_string(text, rate, |time| {
                                new_base_f + map_frame(time - old_base_f)
                            });
                            if mapped == *text {
                                ParamValue::Text(text.clone())
                            } else {
                                ParamValue::Text(mapped)
                            }
                        }
                        other => other.clone(),
                    };
                    (name.clone(), value)
                })
                .collect();
            Some(Effect {
                id: effect.id.clone(),
                service: effect.service.clone(),
                params,
                keyframe_param,
                keyframes,
                disabled: effect.disabled,
                in_range,
            })
        })
        .collect()
}

/// Restrict each effect of a clip to the clip-relative range `[from, to)` and
/// rebase it to start at 0. Effects whose active range does not intersect the
/// slice are dropped. Keyframes are sliced with the documented linear
/// approximation and boundary keys are pinned at the slice edges.
fn slice_effects(effects: &[Effect], from: Frame, to: Frame) -> Vec<Effect> {
    if to <= from {
        return Vec::new();
    }
    effects
        .iter()
        .filter_map(|effect| {
            let in_range = match effect.in_range {
                Some(range) => {
                    let start = range.start.max(from);
                    let end = range.end().min(to);
                    if end <= start {
                        return None;
                    }
                    Some(TimeRange::new(start - from, end - start))
                }
                None => None,
            };
            let keyframes = slice_keyframes(&effect.keyframes, from, to);
            let keyframe_param = if keyframes.is_empty() {
                None
            } else {
                effect.keyframe_param.clone()
            };
            Some(Effect {
                id: effect.id.clone(),
                service: effect.service.clone(),
                params: effect.params.clone(),
                keyframe_param,
                keyframes,
                disabled: effect.disabled,
                in_range,
            })
        })
        .collect()
}

fn slice_keyframes(keyframes: &[Keyframe], from: Frame, to: Frame) -> Vec<Keyframe> {
    if keyframes.is_empty() || to <= from {
        return Vec::new();
    }
    let span = to - from;
    let rebased: Vec<Keyframe> = if from == Frame::ZERO {
        keyframes.to_vec()
    } else {
        let (_, right) = split_keyframes(keyframes, from);
        if right.is_empty() {
            vec![Keyframe {
                frame: Frame::ZERO,
                value: evaluate_keyframes(keyframes, from).unwrap_or(keyframes[0].value),
                interpolation: Interpolation::Linear,
            }]
        } else {
            right
        }
    };
    truncate_keyframes(&rebased, span)
}

/// Re-frame a clip's effects after a trim: a head trim (larger `source_in`)
/// drops the leading keyframes, a head extension shifts them right, and a
/// shorter duration clips the tail.
fn retime_effects_for_trim(old: &Clip, updated: &Clip) -> Vec<Effect> {
    let head = updated.source_in - old.source_in;
    if head >= Frame::ZERO {
        slice_effects(&old.effects, head, head + updated.duration)
    } else {
        let extension = Frame(-head.get());
        old.effects
            .iter()
            .filter_map(|effect| {
                let shifted: Vec<Keyframe> = effect
                    .keyframes
                    .iter()
                    .map(|k| Keyframe {
                        frame: k.frame + extension,
                        value: k.value,
                        interpolation: k.interpolation,
                    })
                    .collect();
                let keyframes = if shifted.is_empty() {
                    shifted
                } else {
                    truncate_keyframes(&shifted, updated.duration)
                };
                let in_range = match effect.in_range {
                    Some(range) => {
                        let start = range.start + extension;
                        let end = range.end().min(updated.duration);
                        if end <= start {
                            return None;
                        }
                        Some(TimeRange::new(start, end - start))
                    }
                    None => None,
                };
                Some(Effect {
                    id: effect.id.clone(),
                    service: effect.service.clone(),
                    params: effect.params.clone(),
                    keyframe_param: if keyframes.is_empty() {
                        None
                    } else {
                        effect.keyframe_param.clone()
                    },
                    keyframes,
                    disabled: effect.disabled,
                    in_range,
                })
            })
            .collect()
    }
}

/// Give effects fresh ids derived from `new_clip_id`, matching DuplicateClip's
/// `{new_clip_id}-fx{n}` convention.
fn rename_effects_with_fresh_ids(
    effects: &mut [Effect],
    new_clip_id: &str,
    project: &Project,
    reserved: &[String],
) {
    let mut used: Vec<String> = Vec::new();
    for (index, effect) in effects.iter_mut().enumerate() {
        let base = format!("{new_clip_id}-fx{}", index + 1);
        let mut candidate = base.clone();
        let mut suffix = 2u32;
        while candidate == new_clip_id
            || used.iter().any(|u| u == &candidate)
            || reserved.iter().any(|r| r == &candidate)
            || id_exists(project, &candidate)
        {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        used.push(candidate.clone());
        effect.id = candidate;
    }
}

fn validate_trim(clip: &Clip) -> Result<(), EngineError> {
    if clip.duration <= Frame::ZERO {
        return Err(EngineError::InvalidOperation(
            "trim duration must be at least one frame".into(),
        ));
    }
    if clip.start < Frame::ZERO || clip.source_in < Frame::ZERO {
        return Err(EngineError::InvalidOperation(
            "trim start and source_in must be non-negative".into(),
        ));
    }
    Ok(())
}

fn validate_transition_tracks(project: &Project, transition: &Transition) -> Result<(), EngineError> {
    if project.sequence.track(&transition.to_track).is_none() {
        return Err(EngineError::InvalidOperation(format!(
            "unknown track: {}",
            transition.to_track
        )));
    }
    if let Some(from) = &transition.from_track {
        if project.sequence.track(from).is_none() {
            return Err(EngineError::InvalidOperation(format!(
                "unknown track: {from}"
            )));
        }
    }
    Ok(())
}

/// Find a clip effect that is the base effect (`grade-lgg`, `motion-qtblend`,
/// `grade-lut`) or one of its uniquely-suffixed copies (`grade-lgg-2`, ...).
fn find_effect_slot(effects: &[Effect], base_id: &str) -> Option<usize> {
    let prefix = format!("{base_id}-");
    effects
        .iter()
        .position(|effect| effect.id == base_id || effect.id.starts_with(&prefix))
}

/// Compare two effects ignoring their ids.
fn effect_same_config(a: &Effect, b: &Effect) -> bool {
    a.service == b.service
        && a.params == b.params
        && a.keyframe_param == b.keyframe_param
        && a.keyframes == b.keyframes
        && a.disabled == b.disabled
        && a.in_range == b.in_range
}

/// The base effect id when it is free, otherwise a unique suffixed variant.
fn unique_effect_id(project: &Project, base_id: &str) -> String {
    if !id_exists(project, base_id) {
        base_id.to_string()
    } else {
        unique_generated_id(project, base_id, &[])
    }
}

fn unique_generated_id(project: &Project, base: &str, reserved: &[&str]) -> String {
    let mut candidate = base.to_string();
    let mut suffix = 2u32;
    while reserved.contains(&candidate.as_str()) || id_exists(project, &candidate) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

fn ensure_no_overlap(track: &Track, clip: &Clip, ignore_clip_id: Option<&str>) -> Result<(), EngineError> {
    if clip.duration <= Frame::ZERO {
        return Err(EngineError::InvalidOperation(
            "clip duration must be at least one frame".into(),
        ));
    }
    if clip.start < Frame::ZERO {
        return Err(EngineError::InvalidOperation(
            "clip start must be non-negative".into(),
        ));
    }
    let range = clip.range();
    if let Some(other) = track.clips.iter().find(|other| {
        Some(other.id.as_str()) != ignore_clip_id && other.id != clip.id && other.range().overlaps(range)
    }) {
        return Err(EngineError::InvalidOperation(format!(
            "clip {} would overlap clip {} on track {}",
            clip.id, other.id, track.id
        )));
    }
    Ok(())
}

fn sort_clips(track: &mut Track) {
    track.clips.sort_by_key(|c| c.start);
}

fn id_exists(project: &Project, id: &str) -> bool {
    if project.id == id || project.sequence.id == id {
        return true;
    }
    if project.bin.iter().any(|s| s.id == id)
        || project.markers.iter().any(|m| m.id == id)
        || project.guides.iter().any(|g| g.id == id)
        || project.sequence.transitions.iter().any(|t| t.id == id)
    {
        return true;
    }
    for track in &project.sequence.tracks {
        if track.id == id || track.effects.iter().any(|e| e.id == id) {
            return true;
        }
        for clip in &track.clips {
            if clip.id == id || clip.effects.iter().any(|e| e.id == id) {
                return true;
            }
        }
    }
    false
}
