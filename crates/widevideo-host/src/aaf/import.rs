//! AAF Edit Protocol timeline import: read a `CompositionMob` (preferring one
//! whose `UsageCode` is `Usage_TopLevel`) out of an AAF structured-storage
//! file and turn its picture and sound `TimelineMobSlot`s into typed edit
//! operations.
//!
//! Each slot's `Sequence` is walked component by component: `Filler` advances
//! the timeline cursor, `SourceClip` resolves its `SourceID` through the mob
//! graph (MasterMob -> file SourceMob -> physical SourceMob) to the media
//! descriptor's `NetworkLocator` URL, and other components are simplified with
//! a warning: a `Transition` is flattened to a hard cut at its `CutPoint`, and
//! a single-input `OperationGroup` without a time warp imports its input
//! segment without the effect. Multi-input effects and other components are
//! skipped. Media is matched against the project bin by URL path or file name;
//! a referenced file found on disk is added to the bin. Slots use their
//! `EditRate` for unit conversion: video is converted to project frames, sound
//! from its sample rate to frames. Overlapping clips and files without
//! importable media clips are refused.

use super::store::{self, pid, MobId, Obj, Value};
use super::util;
use super::{tables, AAF_AUDIO_SAMPLE_RATE};
use crate::edl::{ensure_channel_track, matches_clip_name, nominal_frame_rate, normalise_resource};
use widevideo_core::{Clip, Frame, Operation, Project, Source, Track, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Prefix of bin source ids created for media files referenced by an AAF
/// file that were not already in the bin.
pub const AAF_IMPORT_SOURCE_PREFIX: &str = "aaf-src-";
/// Prefix of clip ids created by `import_aaf`.
pub const AAF_IMPORT_CLIP_PREFIX: &str = "aaf-";

/// Result of importing an AAF composition into typed edit operations: apply
/// `operations` as one transaction to place the tracks, sources and clips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AafImport {
    /// Composition name (`MobName`), or a fallback.
    pub title: String,
    /// Nominal integer frame rate of the project used to convert edit units.
    pub fps: u32,
    /// AddTrack / AddSource / AddClip operations, tracks and sources first.
    pub operations: Vec<Operation>,
    /// Media clips turned into `AddClip` operations.
    pub clips: usize,
    /// Components (transitions, operation groups, ...) or clips without
    /// resolvable media that were skipped.
    pub skipped: usize,
    /// Bin sources added for media files found on disk.
    pub sources_created: usize,
    /// Tracks added because the project had no track for that channel.
    pub tracks_created: usize,
    /// Notes about what the importer simplified or ignored.
    pub warnings: Vec<String>,
}

fn weak_key(obj: &Obj, pid_value: u16) -> Option<Vec<u8>> {
    match obj.get(pid_value)? {
        Value::Weak { key, .. } => Some(key.clone()),
        _ => None,
    }
}

fn weak_auid(obj: &Obj, pid_value: u16) -> Option<store::Auid> {
    let key = weak_key(obj, pid_value)?;
    key.get(..16).map(|s| {
        let mut out = [0u8; 16];
        out.copy_from_slice(s);
        out
    })
}

/// The picture/sound/timecode kind named by a component's `DataDefinition`.
fn data_def_kind(component: &Obj) -> Option<TrackKind> {
    let auid = weak_auid(component, pid::DATA_DEFINITION)?;
    if auid == store::auid_of(tables::DEF_DATADEF_PICTURE) {
        Some(TrackKind::Video)
    } else if auid == store::auid_of(tables::DEF_DATADEF_SOUND) {
        Some(TrackKind::Audio)
    } else {
        None
    }
}

fn source_basename_lower(resource: &str) -> String {
    resource
        .trim()
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

fn non_empty_text(obj: &Obj, pid_value: u16) -> Option<String> {
    obj.text(pid_value)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// Find the `NetworkLocator` URL and mob name behind a `SourceID` by walking
/// the mob graph: the referenced mob's slot for `slot_id` points at the next
/// mob, until a mob carries an essence descriptor with a locator.
fn source_media(
    mobs: &HashMap<MobId, &Obj>,
    source_id: &MobId,
    slot_id: u32,
) -> (Option<String>, Option<String>) {
    let mut current = *source_id;
    let mut current_slot = slot_id.max(1);
    let mut name: Option<String> = None;
    for _ in 0..8 {
        if current == [0u8; 32] {
            break;
        }
        let Some(mob) = mobs.get(&current) else {
            break;
        };
        if name.is_none() {
            name = non_empty_text(mob, pid::MOB_NAME);
        }
        if let Some(descriptor) = mob.strong(pid::ESSENCE_DESCRIPTION) {
            for locator in descriptor.objs(pid::LOCATOR) {
                if locator.is_a("NetworkLocator") {
                    if let Some(url) = non_empty_text(locator, pid::URL_STRING) {
                        return (Some(url), name);
                    }
                }
            }
        }
        let slots = mob.objs(pid::SLOTS);
        let slot = slots
            .iter()
            .find(|slot| slot.u32(pid::SLOT_ID) == Some(current_slot))
            .or_else(|| slots.first());
        let Some(slot) = slot else {
            break;
        };
        let Some(segment) = slot.strong(pid::SEGMENT) else {
            break;
        };
        let Some(next) = segment.mob_id(pid::SOURCE_ID) else {
            break;
        };
        current = next;
        current_slot = segment.u32(pid::SOURCE_MOB_SLOT_ID).unwrap_or(1).max(1);
    }
    (None, name)
}

struct RawSlot {
    kind: TrackKind,
    slot_name: Option<String>,
    clips: Vec<RawClip>,
}

struct RawClip {
    start: i64,
    duration: i64,
    source_in: i64,
    source_id: MobId,
    source_slot: u32,
    source_name: Option<String>,
}

/// A clip collected while walking a slot, still in the slot's edit units so
/// transition trims stay exact before conversion to project frames.
struct UnitClip {
    start_units: i64,
    length_units: i64,
    source_in_units: i64,
    source_id: MobId,
    source_slot: u32,
    source_name: Option<String>,
}

struct OpInfo {
    name: String,
    time_warp: bool,
}

type OpIndex = HashMap<store::Auid, OpInfo>;

/// Map each `OperationDefinition`'s `Identification` AUID to its name and
/// time-warp flag, so effect warnings can name the effect and skip warps.
fn operation_index(header: &Obj) -> OpIndex {
    let mut index = OpIndex::new();
    let Some(dictionary) = header.strong(pid::DICTIONARY) else {
        return index;
    };
    for def in dictionary.objs(pid::OPERATION_DEFINITIONS) {
        let Some(data) = def.data(pid::IDENTIFICATION) else {
            continue;
        };
        if data.len() < 16 {
            continue;
        }
        let mut key = [0u8; 16];
        key.copy_from_slice(&data[..16]);
        let name = non_empty_text(def, pid::NAME)
            .unwrap_or_else(|| "unknown operation".to_string());
        let time_warp = def
            .u8(pid::OPDEF_IS_TIME_WARP)
            .is_some_and(|value| value != 0);
        index.insert(key, OpInfo { name, time_warp });
    }
    index
}

/// Recursive walker over a slot's component tree (including nested
/// `Sequence`/`OperationGroup` segments) that tracks the record cursor in edit
/// units and flattens transitions.
struct SlotWalker<'a> {
    kind: TrackKind,
    mobs: &'a HashMap<MobId, &'a Obj>,
    op_index: &'a OpIndex,
    warnings: &'a mut Vec<String>,
    skipped: &'a mut usize,
    slot_label: String,
    clips: Vec<UnitClip>,
    cursor: i64,
}

impl<'a> SlotWalker<'a> {
    fn operation_info(&self, component: &Obj) -> OpInfo {
        let key = weak_key(component, pid::OPERATION);
        let auid = key.as_deref().and_then(|key| key.get(..16)).map(|bytes| {
            let mut auid = [0u8; 16];
            auid.copy_from_slice(bytes);
            auid
        });
        auid.and_then(|auid| self.op_index.get(&auid))
            .map(|info| OpInfo {
                name: info.name.clone(),
                time_warp: info.time_warp,
            })
            .unwrap_or_else(|| OpInfo {
                name: "unknown operation".to_string(),
                time_warp: false,
            })
    }

    fn walk_sequence(&mut self, sequence: &Obj, head_trim: i64) {
        let mut pending = head_trim.max(0);
        for component in sequence.objs(pid::COMPONENTS) {
            if component.is_a("Transition") {
                self.flatten_transition(component, &mut pending);
                continue;
            }
            let trim = pending;
            pending = 0;
            self.walk_segment(component, trim);
        }
    }

    /// Replace a transition with a hard cut: trim the end of the preceding
    /// segment to the cut point and trim the beginning of the succeeding
    /// segment by `CutPoint`. The cursor moves back to the cut point and the
    /// trim is handed to the next segment.
    fn flatten_transition(&mut self, component: &Obj, pending: &mut i64) {
        let length = component.i64(pid::LENGTH).unwrap_or(0).max(0);
        let cut_point = component.i64(pid::CUT_POINT).unwrap_or(0).clamp(0, length);
        if length > 0 {
            let cut = (self.cursor - length + cut_point).max(0);
            let ends_at_cursor = self
                .clips
                .last()
                .is_some_and(|clip| clip.start_units + clip.length_units == self.cursor);
            if ends_at_cursor {
                self.trim_last_clip(cut);
            }
            self.cursor = cut;
            *pending += cut_point;
        }
        *self.skipped += 1;
        self.warnings.push(format!(
            "transition on slot '{}' is not supported; replaced with a hard cut at cut point {} of {} edit units",
            self.slot_label, cut_point, length
        ));
    }

    fn trim_last_clip(&mut self, cut_units: i64) {
        let Some(last) = self.clips.last_mut() else {
            return;
        };
        if last.start_units + last.length_units <= cut_units {
            return;
        }
        let new_length = cut_units - last.start_units;
        if new_length <= 0 {
            self.clips.pop();
        } else {
            last.length_units = new_length;
        }
    }

    fn walk_segment(&mut self, component: &Obj, head_trim: i64) {
        if component.is_a("Filler") {
            let length = component.i64(pid::LENGTH).unwrap_or(0).max(0);
            let trim = head_trim.clamp(0, length);
            self.cursor += length - trim;
            return;
        }
        if component.is_a("SourceClip") {
            self.walk_source_clip(component, head_trim);
            return;
        }
        if component.is_a("Sequence") {
            self.walk_sequence(component, head_trim);
            return;
        }
        if component.is_a("OperationGroup") {
            self.walk_operation_group(component, head_trim);
            return;
        }
        let length = component.i64(pid::LENGTH).unwrap_or(0).max(0);
        let trim = head_trim.clamp(0, length);
        self.cursor += length - trim;
        *self.skipped += 1;
        let class = component.class_name().unwrap_or("Unknown");
        self.warnings.push(format!(
            "component {class} is not supported and was skipped"
        ));
    }

    fn walk_source_clip(&mut self, component: &Obj, head_trim: i64) {
        let length = component.i64(pid::LENGTH).unwrap_or(0).max(0);
        let trim = head_trim.clamp(0, length);
        let effective = length - trim;
        let start_units = self.cursor;
        self.cursor += effective;
        if effective <= 0 {
            if length == 0 {
                self.warnings.push(format!(
                    "a zero-length clip on slot '{}' was ignored",
                    self.slot_label
                ));
            }
            return;
        }
        let unit_kind = data_def_kind(component).unwrap_or(self.kind);
        if unit_kind != self.kind {
            *self.skipped += 1;
            self.warnings.push(
                "a clip whose data definition does not match its track slot was skipped"
                    .to_string(),
            );
            return;
        }
        let source_in_units = component
            .i64(pid::START_TIME)
            .unwrap_or(0)
            .max(0)
            .saturating_add(trim);
        let source_id = component.mob_id(pid::SOURCE_ID).unwrap_or([0u8; 32]);
        let source_slot = component.u32(pid::SOURCE_MOB_SLOT_ID).unwrap_or(1);
        let (_, source_name) = source_media(self.mobs, &source_id, source_slot);
        self.clips.push(UnitClip {
            start_units,
            length_units: effective,
            source_in_units,
            source_id,
            source_slot,
            source_name,
        });
    }

    fn walk_operation_group(&mut self, component: &Obj, head_trim: i64) {
        let length = component.i64(pid::LENGTH).unwrap_or(0).max(0);
        let trim = head_trim.clamp(0, length);
        let effective = length - trim;
        let info = self.operation_info(component);
        let inputs = component.objs(pid::INPUT_SEGMENTS);
        if inputs.len() == 1 && !info.time_warp {
            let input = &inputs[0];
            if input.i64(pid::LENGTH).unwrap_or(-1) == length {
                *self.skipped += 1;
                self.warnings.push(format!(
                    "effect '{}' on slot '{}' is not supported; its input segment was imported without the effect",
                    info.name, self.slot_label
                ));
                self.walk_segment(input, trim);
                return;
            }
        }
        let reason = if inputs.len() != 1 {
            format!("{} input segments", inputs.len())
        } else if info.time_warp {
            "time warp".to_string()
        } else {
            "input length differs from effect length".to_string()
        };
        *self.skipped += 1;
        self.warnings.push(format!(
            "effect '{}' on slot '{}' is not supported ({reason}) and was skipped",
            info.name, self.slot_label
        ));
        self.cursor += effective;
    }

    /// Convert the collected unit clips to project frames using the slot's
    /// edit rate, matching the importer's per-boundary rounding.
    fn finish(self, edit_rate: (i64, i64), project_rate: widevideo_core::FrameRate) -> Vec<RawClip> {
        let SlotWalker {
            warnings,
            skipped,
            slot_label,
            clips,
            ..
        } = self;
        let mut out = Vec::new();
        for unit in clips {
            let Some(start) = util::units_to_frames(unit.start_units, edit_rate, project_rate)
            else {
                *skipped += 1;
                warnings.push("a clip has an invalid edit rate and was skipped".to_string());
                continue;
            };
            let Some(end) = util::units_to_frames(
                unit.start_units + unit.length_units,
                edit_rate,
                project_rate,
            ) else {
                *skipped += 1;
                warnings.push("a clip has an invalid edit rate and was skipped".to_string());
                continue;
            };
            let duration = end - start;
            if duration <= 0 {
                warnings.push(format!(
                    "a zero-length clip on slot '{}' was ignored",
                    slot_label
                ));
                continue;
            }
            let Some(source_in) =
                util::units_to_frames(unit.source_in_units, edit_rate, project_rate)
            else {
                *skipped += 1;
                warnings.push("a clip has an invalid source in point and was skipped".to_string());
                continue;
            };
            out.push(RawClip {
                start,
                duration,
                source_in,
                source_id: unit.source_id,
                source_slot: unit.source_slot,
                source_name: unit.source_name,
            });
        }
        out
    }
}

/// Import the first (preferring top-level) composition in an AAF file as typed
/// operations for `project`.
///
/// Picture slots map to video channels and sound slots to audio channels in
/// the order they appear in the composition. `Filler` components leave gaps;
/// `SourceClip`s resolve to media through the mob graph and are matched to the
/// bin by media URL path or file name, or added as a new source when the file
/// exists (relative paths resolve against `base_dir`). Transitions are
/// flattened to a hard cut at their `CutPoint`, a single-input `OperationGroup`
/// imports its input without the effect, and other components are skipped, all
/// with warnings. Malformed files, files with no composition, files with no
/// importable media clips, and clips that overlap existing or imported clips
/// are refused before anything is changed.
pub fn import_aaf(
    project: &Project,
    bytes: &[u8],
    base_dir: Option<&Path>,
) -> Result<AafImport, String> {
    let root = store::read_file(bytes).map_err(|err| format!("not a valid AAF file: {err}"))?;
    let header = root
        .strong(pid::ROOT_HEADER)
        .ok_or_else(|| "not a valid AAF file: no Header object".to_string())?;
    if header.class_name() != Some("Header") {
        return Err("not a valid AAF file: root has no Header".to_string());
    }
    let content = header
        .strong(pid::CONTENT)
        .ok_or_else(|| "not a valid AAF file: Header has no ContentStorage".to_string())?;

    let mut mobs: HashMap<MobId, &Obj> = HashMap::new();
    let mut compositions: Vec<&Obj> = Vec::new();
    for mob in content.objs(pid::MOBS) {
        if let Some(id) = mob.mob_id(pid::MOB_ID) {
            mobs.insert(id, mob);
        }
        if mob.is_a("CompositionMob") {
            compositions.push(mob);
        }
    }
    let mut warnings: Vec<String> = Vec::new();
    let top_level = store::auid_of(super::export::AAF_USAGE_TOP_LEVEL);
    let composition = compositions
        .iter()
        .copied()
        .find(|mob| mob.auid(pid::USAGE_CODE) == Some(top_level))
        .or_else(|| compositions.first().copied())
        .ok_or_else(|| "AAF file contains no CompositionMob to import".to_string())?;
    if compositions.len() > 1 {
        warnings.push(format!(
            "AAF file contains {} compositions; only one was imported",
            compositions.len()
        ));
    }
    let title = non_empty_text(composition, pid::MOB_NAME)
        .unwrap_or_else(|| "Imported AAF".to_string());
    let project_fps = nominal_frame_rate(project.profile.frame_rate);
    let project_rate = (i64::from(project.profile.frame_rate.num), i64::from(project.profile.frame_rate.den));

    let mut raw_slots: Vec<RawSlot> = Vec::new();
    let mut skipped = 0usize;
    let op_index = operation_index(header);
    for slot in composition.objs(pid::SLOTS) {
        let Some(segment) = slot.strong(pid::SEGMENT) else {
            continue;
        };
        if segment.is_a("Timecode") {
            continue;
        }
        let kind = data_def_kind(segment).or_else(|| data_def_kind(segment.strong(pid::SEGMENT).unwrap_or(segment)));
        let Some(kind) = kind else {
            warnings.push(format!(
                "mob slot {} has no picture or sound data definition and was skipped",
                slot.u32(pid::SLOT_ID).unwrap_or(0)
            ));
            continue;
        };
        let default_rate = match kind {
            TrackKind::Video => project_rate,
            TrackKind::Audio => (i64::from(AAF_AUDIO_SAMPLE_RATE), 1),
        };
        let edit_rate = slot
            .rational(pid::EDIT_RATE)
            .filter(|(num, den)| *num > 0 && *den > 0)
            .unwrap_or(default_rate);
        let slot_name = non_empty_text(slot, pid::SLOT_NAME);
        let slot_label = slot_name.clone().unwrap_or_else(|| "?".to_string());
        let mut walker = SlotWalker {
            kind,
            mobs: &mobs,
            op_index: &op_index,
            warnings: &mut warnings,
            skipped: &mut skipped,
            slot_label,
            clips: Vec::new(),
            cursor: 0,
        };
        if segment.is_a("Sequence") {
            walker.walk_sequence(segment, 0);
        } else if segment.is_a("SourceClip")
            || segment.is_a("Filler")
            || segment.is_a("OperationGroup")
            || segment.is_a("Transition")
        {
            walker.walk_segment(segment, 0);
        } else {
            *walker.skipped += 1;
            let class = segment.class_name().unwrap_or("Unknown");
            walker.warnings.push(format!(
                "mob slot segment {class} is not a Sequence and was skipped"
            ));
        }
        let clips = walker.finish(edit_rate, project.profile.frame_rate);
        if clips.is_empty() {
            continue;
        }
        raw_slots.push(RawSlot {
            kind,
            slot_name,
            clips,
        });
    }

    if raw_slots.is_empty() {
        return Err(if warnings.is_empty() {
            "AAF composition has no picture or sound clips".to_string()
        } else {
            format!("AAF file has no importable clips: {}", warnings.join("; "))
        });
    }

    // Resolve every clip to a target channel and a bin source.
    struct Ready {
        raw: RawClip,
        kind: TrackKind,
        channel_index: usize,
        source_id: String,
        track_id: String,
        order: usize,
    }
    let mut new_sources: Vec<Source> = Vec::new();
    let mut next_source = 1usize;
    let mut ready: Vec<Ready> = Vec::new();
    let mut video_channel = 0usize;
    let mut audio_channel = 0usize;
    let mut order = 0usize;
    for slot in raw_slots {
        let channel_index = if slot.kind == TrackKind::Video {
            video_channel += 1;
            video_channel
        } else {
            audio_channel += 1;
            audio_channel
        };
        for raw in slot.clips {
            order += 1;
            let (url, mob_name) = source_media(&mobs, &raw.source_id, raw.source_slot);
            let display_name = raw
                .source_name
                .clone()
                .or(mob_name)
                .or_else(|| slot.slot_name.clone())
                .unwrap_or_else(|| format!("clip {order}"));
            let needed_frames = raw.source_in.saturating_add(raw.duration);
            match resolve_media_source(
                project,
                &mut new_sources,
                &mut next_source,
                url.as_deref(),
                &display_name,
                needed_frames,
                base_dir,
                &mut warnings,
            ) {
                Some(source_id) => ready.push(Ready {
                    raw,
                    kind: slot.kind,
                    channel_index,
                    source_id,
                    track_id: String::new(),
                    order,
                }),
                None => skipped += 1,
            }
        }
    }
    if ready.is_empty() {
        return Err(format!(
            "AAF file has no importable clips: {}",
            warnings.join("; ")
        ));
    }

    // Allocate target tracks for the channels the importable clips use.
    let mut video_ids: Vec<String> = project
        .sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
        .map(|track| track.id.clone())
        .collect();
    let mut audio_ids: Vec<String> = project
        .sequence
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .map(|track| track.id.clone())
        .collect();
    let mut used_ids: HashSet<String> = project
        .sequence
        .tracks
        .iter()
        .map(|track| track.id.clone())
        .collect();
    let mut new_tracks: Vec<Track> = Vec::new();
    for entry in &mut ready {
        entry.track_id = ensure_channel_track(
            entry.kind,
            entry.channel_index,
            &mut video_ids,
            &mut audio_ids,
            &mut used_ids,
            &mut new_tracks,
        );
    }

    // Refuse overlaps before building any operation: with existing clips on
    // the target track, and between imported clips.
    let existing: Vec<(String, i64, i64, String)> = project
        .sequence
        .tracks
        .iter()
        .flat_map(|track| {
            track.clips.iter().map(move |clip| {
                (
                    track.id.clone(),
                    clip.start.0,
                    clip.start.0 + clip.duration.0,
                    clip.id.clone(),
                )
            })
        })
        .collect();
    let mut placed: Vec<(String, i64, i64, String)> = Vec::new();
    for entry in &ready {
        let (start, end) = (entry.raw.start, entry.raw.start + entry.raw.duration);
        let display = entry.raw.source_name.as_deref().unwrap_or("clip");
        for (track_id, clip_start, clip_end, clip_id) in &existing {
            if *track_id == entry.track_id && start < *clip_end && *clip_start < end {
                return Err(format!(
                    "AAF clip '{display}' [{start} , {end}) overlaps existing clip '{clip_id}' [{clip_start} , {clip_end}) on track '{}'",
                    entry.track_id
                ));
            }
        }
        for (track_id, other_start, other_end, other_name) in &placed {
            if *track_id == entry.track_id && start < *other_end && *other_start < end {
                return Err(format!(
                    "AAF clip '{display}' [{start} , {end}) overlaps clip '{other_name}' [{other_start} , {other_end}) on track '{}'",
                    entry.track_id
                ));
            }
        }
        placed.push((entry.track_id.clone(), start, end, display.to_string()));
    }

    let mut operations: Vec<Operation> = Vec::new();
    for track in &new_tracks {
        operations.push(Operation::AddTrack {
            track: track.clone(),
        });
    }
    for source in &new_sources {
        operations.push(Operation::AddSource {
            source: source.clone(),
        });
    }
    ready.sort_by_key(|entry| {
        (
            entry.kind == TrackKind::Audio,
            entry.channel_index,
            entry.raw.start,
            entry.order,
        )
    });
    let mut clip_ids: HashSet<String> = project
        .sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter().map(|clip| clip.id.clone()))
        .collect();
    for (index, entry) in ready.iter().enumerate() {
        let number = index + 1;
        let mut id = format!("{AAF_IMPORT_CLIP_PREFIX}{number:03}");
        let mut suffix = 2usize;
        while !clip_ids.insert(id.clone()) {
            id = format!("{AAF_IMPORT_CLIP_PREFIX}{number:03}-{suffix}");
            suffix += 1;
        }
        let clip = Clip {
            id,
            source_id: Some(entry.source_id.clone()),
            resource: None,
            start: Frame(entry.raw.start),
            duration: Frame(entry.raw.duration),
            source_in: Frame(entry.raw.source_in),
            speed: 1.0,
            effects: Vec::new(),
            label: entry.raw.source_name.clone(),
            color: None,
        };
        operations.push(Operation::AddClip {
            track_id: entry.track_id.clone(),
            clip,
        });
    }

    Ok(AafImport {
        title,
        fps: project_fps,
        operations,
        clips: ready.len(),
        skipped,
        sources_created: new_sources.len(),
        tracks_created: new_tracks.len(),
        warnings,
    })
}

/// Find the bin source for an AAF clip: match the locator URL path or file
/// name against existing (and newly added) bin sources, add a new source when
/// the referenced file exists on disk (relative paths resolve against the AAF
/// file's directory), or fall back to the mob name. `None` means no media was
/// found and the clip should be skipped.
#[allow(clippy::too_many_arguments)]
fn resolve_media_source(
    project: &Project,
    new_sources: &mut Vec<Source>,
    next_source: &mut usize,
    url: Option<&str>,
    mob_name: &str,
    needed_frames: i64,
    base_dir: Option<&Path>,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let mut searched: Option<String> = None;
    let mut display_path: Option<String> = None;
    if let Some(url) = url {
        match util::url_to_path(url) {
            None => {
                warnings.push(format!(
                    "clip '{mob_name}': media URL '{url}' is not a local file and was skipped"
                ));
                return None;
            }
            Some(path) => {
                let candidate_paths: Vec<String> = vec![
                    normalise_resource(url).to_lowercase(),
                    normalise_resource(&path).to_lowercase(),
                ];
                let mut basenames = vec![source_basename_lower(&path)];
                if !url.starts_with("file:") {
                    basenames.push(source_basename_lower(url));
                }
                basenames.retain(|name| !name.is_empty());
                if let Some(source) = project.bin.iter().chain(new_sources.iter()).find(|source| {
                    let resource = source.resource.trim();
                    if resource.is_empty() {
                        return false;
                    }
                    let resource_lower = normalise_resource(resource).to_lowercase();
                    candidate_paths.iter().any(|wanted| *wanted == resource_lower)
                        || basenames
                            .iter()
                            .any(|name| *name == source_basename_lower(resource))
                }) {
                    return Some(source.id.clone());
                }
                // Relative locators arrive with URL separators; normalise them
                // so stored resources and warnings use the local separator.
                let raw: PathBuf = Path::new(&path).components().collect();
                let candidate = if raw.is_absolute() {
                    raw.clone()
                } else if let Some(dir) = base_dir {
                    dir.join(&raw)
                } else {
                    raw.clone()
                };
                searched = Some(candidate.display().to_string());
                let existing = if raw.is_file() {
                    Some((raw.clone(), raw.display().to_string()))
                } else if candidate.is_file() {
                    Some((candidate.clone(), candidate.display().to_string()))
                } else {
                    None
                };
                if let Some((found_path, stored)) = existing {
                    let mut id = format!("{AAF_IMPORT_SOURCE_PREFIX}{next_source}");
                    while project
                        .bin
                        .iter()
                        .chain(new_sources.iter())
                        .any(|source| source.id == id)
                    {
                        *next_source += 1;
                        id = format!("{AAF_IMPORT_SOURCE_PREFIX}{next_source}");
                    }
                    *next_source += 1;
                    let caption = Some(mob_name)
                        .filter(|name| !name.trim().is_empty())
                        .map(str::to_string)
                        .or_else(|| {
                            found_path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                        });
                    let length = needed_frames.max(1);
                    new_sources.push(Source {
                        id: id.clone(),
                        service: "avformat-novalidate".into(),
                        resource: stored,
                        length: Some(Frame(length)),
                        caption,
                        hash: None,
                        extra: Default::default(),
                        title: None,
                    });
                    return Some(id);
                }
                display_path = Some(path);
            }
        }
    }
    if !mob_name.trim().is_empty() {
        let source = project
            .bin
            .iter()
            .chain(new_sources.iter())
            .find(|source| matches_clip_name(source, mob_name));
        if let Some(source) = source {
            return Some(source.id.clone());
        }
    }
    let where_ = searched
        .map(|path| format!("media file '{path}'"))
        .or_else(|| display_path.map(|path| format!("media file '{path}'")))
        .unwrap_or_else(|| "the source media".to_string());
    warnings.push(format!(
        "clip '{mob_name}': {where_} was not found and no bin source matches; skipped"
    ));
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::Profile;

    fn fixture_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("aaf")
            .join("interop-timing.aaf")
    }

    /// A project with one bin source whose basename matches the fixture's
    /// `clip-c.mov`, standing in for media already known to the editor.
    fn fixture_project() -> Project {
        let mut project = Project::empty("Interop", Profile::hd_1080p25());
        project.bin.push(Source {
            id: "bin-clip-c".into(),
            service: "avformat-novalidate".into(),
            resource: "C:/archive/clip-c.mov".into(),
            length: Some(Frame(500)),
            caption: Some("clip-c".into()),
            hash: None,
            extra: Default::default(),
            title: None,
        });
        project
    }

    #[test]
    fn independent_pyaaf2_fixture_imports_timing_effects_and_media() {
        let path = fixture_path();
        let bytes = std::fs::read(&path).expect("fixture AAF");
        let base = path.parent().expect("fixture directory");
        let project = fixture_project();
        let imported = import_aaf(&project, &bytes, Some(base)).expect("fixture imports");

        assert_eq!(imported.title, "Independent AAF Interop Fixture");
        assert_eq!(imported.fps, 25);
        assert_eq!(imported.clips, 10);
        assert_eq!(imported.skipped, 6);
        assert_eq!(imported.sources_created, 3);
        assert_eq!(imported.tracks_created, 6);

        // Four picture slots and two sound slots create matching channels.
        let tracks: Vec<(String, TrackKind)> = imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddTrack { track } => Some((track.name.clone(), track.kind.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            tracks,
            vec![
                ("V1".to_string(), TrackKind::Video),
                ("V2".to_string(), TrackKind::Video),
                ("V3".to_string(), TrackKind::Video),
                ("V4".to_string(), TrackKind::Video),
                ("A1".to_string(), TrackKind::Audio),
                ("A2".to_string(), TrackKind::Audio),
            ]
        );

        // Relative locators resolve against the AAF file's directory; V2 and
        // V3 reuse the first picture source by basename (case-insensitively)
        // and A2 reuses the first sound source.
        let sources: Vec<Source> = imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddSource { source } => Some(source.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(sources.len(), 3);
        assert_eq!(sources[0].id, "aaf-src-1");
        assert_eq!(
            PathBuf::from(&sources[0].resource),
            base.join("media").join("shot one.mp4")
        );
        assert_eq!(sources[0].caption.as_deref(), Some("shot one"));
        // The first use covers source frames 10..54 (source_in + duration).
        assert_eq!(sources[0].length, Some(Frame(54)));
        assert_eq!(sources[1].id, "aaf-src-2");
        assert_eq!(
            PathBuf::from(&sources[1].resource),
            base.join("media").join("b-roll.mp4")
        );
        assert_eq!(sources[1].caption.as_deref(), Some("b-roll"));
        assert_eq!(sources[1].length, Some(Frame(33)));
        assert_eq!(sources[2].id, "aaf-src-3");
        assert_eq!(
            PathBuf::from(&sources[2].resource),
            base.join("media").join("dialog.wav")
        );
        assert_eq!(sources[2].caption.as_deref(), Some("dialog"));
        assert_eq!(sources[2].length, Some(Frame(23)));

        // Exact expected timeline, ordered by the deterministic clip ids.
        let mut clips: Vec<(String, String, i64, i64, i64, String, String)> = imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddClip { track_id, clip } => Some((
                    clip.id.clone(),
                    track_id.clone(),
                    clip.start.0,
                    clip.duration.0,
                    clip.source_in.0,
                    clip.source_id.clone().unwrap_or_default(),
                    clip.label.clone().unwrap_or_default(),
                )),
                _ => None,
            })
            .collect();
        clips.sort_by(|a, b| a.0.cmp(&b.0));
        let expected: Vec<(String, String, i64, i64, i64, String, String)> = [
            // V1: transition at cut point 4 trims the preceding clip to
            // [25, 69) and the following clip to source offset 7; the Soft
            // Blur effect passes through its input clip until frame 115.
            ("aaf-001", "v1", 25, 44, 10, "aaf-src-1", "shot one"),
            ("aaf-002", "v1", 69, 26, 7, "aaf-src-2", "b-roll"),
            ("aaf-003", "v1", 95, 20, 5, "bin-clip-c", "clip-c"),
            // V2 at 24 fps: 24..72 edit units -> frames 25..75.
            ("aaf-004", "v2", 25, 50, 25, "aaf-src-1", "Shot One"),
            // V3 at 30000/1001: 30..90 edit units -> frames 25..75.
            ("aaf-005", "v3", 25, 50, 25, "aaf-src-1", "shot one"),
            // V4: the two-input dissolve and the time warp are skipped, each
            // advancing the cursor by its length.
            ("aaf-006", "v4", 15, 15, 0, "aaf-src-1", "shot one"),
            ("aaf-007", "v4", 50, 10, 1, "aaf-src-2", "b-roll"),
            // A1 at 44.1 kHz: filler 8820 units = 5 frames, resolved clips at
            // frames 5..25 and 45..55 around two skipped references.
            ("aaf-008", "a1", 5, 20, 3, "aaf-src-3", "dialog"),
            ("aaf-009", "a1", 45, 10, 5, "aaf-src-3", "dialog"),
            // A2 at 48 kHz: start 25, source offset 24000 samples rounds to 13.
            ("aaf-010", "a2", 25, 50, 13, "aaf-src-3", "dialog"),
        ]
        .into_iter()
        .map(|(id, track, start, duration, source_in, source, label)| {
            (
                id.to_string(),
                track.to_string(),
                start,
                duration,
                source_in,
                source.to_string(),
                label.to_string(),
            )
        })
        .collect();
        assert_eq!(clips, expected);

        // Warnings name each simplified or skipped feature and unresolved clip.
        let missing_path = base.join("media").join("missing.wav");
        assert_eq!(
            imported.warnings,
            vec![
                "transition on slot 'V1' is not supported; replaced with a hard cut at cut point 4 of 10 edit units".to_string(),
                "effect 'Soft Blur' on slot 'V1' is not supported; its input segment was imported without the effect".to_string(),
                "effect 'Video Dissolve' on slot 'V4' is not supported (2 input segments) and was skipped".to_string(),
                "effect 'Test Timewarp' on slot 'V4' is not supported (time warp) and was skipped".to_string(),
                format!(
                    "clip 'missing-dialog': media file '{}' was not found and no bin source matches; skipped",
                    missing_path.display()
                ),
                "clip 'remote-shot': media URL 'https://example.com/remote.mov' is not a local file and was skipped".to_string(),
            ]
        );
    }

    #[test]
    fn independent_fixture_reimport_with_existing_clips_is_refused() {
        let path = fixture_path();
        let bytes = std::fs::read(&path).expect("fixture AAF");
        let base = path.parent().expect("fixture directory");
        let mut project = fixture_project();
        let imported = import_aaf(&project, &bytes, Some(base)).expect("fixture imports");
        for op in imported.operations {
            match op {
                Operation::AddTrack { track } => project.sequence.tracks.push(track),
                Operation::AddSource { source } => project.bin.push(source),
                Operation::AddClip { track_id, clip } => {
                    if let Some(track) = project
                        .sequence
                        .tracks
                        .iter_mut()
                        .find(|track| track.id == track_id)
                    {
                        track.clips.push(clip);
                    }
                }
                _ => {}
            }
        }
        let err = import_aaf(&project, &bytes, Some(base)).unwrap_err();
        assert!(err.contains("overlaps existing clip"), "{err}");
    }
}
