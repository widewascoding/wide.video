//! AAF Edit Protocol timeline export.
//!
//! The file is a genuine AAF structured-storage document: one `CompositionMob`
//! (usage TopLevel) with a Timecode slot and one `TimelineMobSlot` per video
//! or audio track, each holding a `Sequence` of `Filler` gaps and `SourceClip`s.
//! Every media source gets the Edit Protocol mob chain: a `MasterMob` per
//! track kind referencing a file `SourceMob` whose descriptor is a
//! `CDCIDescriptor` (picture) or `SoundDescriptor` (sound) with a
//! `NetworkLocator` to the original media, which in turn references a physical
//! `SourceMob` carrying an `ImportDescriptor`. Media is linked, not embedded.
//!
//! Video slots use the project frame rate as their edit rate. Audio slots use
//! a 48 kHz edit rate (the project model does not record a sample rate), with
//! clip times converted to samples and declared by `SoundDescriptor`.
//!
//! Timeline features AAF export cannot carry faithfully are refused with an
//! explicit error before anything is written: transitions, track or clip
//! effects, speed changes, title/generator clips without media, and non-default
//! audio track mixing. Markers, guides and track mute/hide state are not part
//! of the AAF interchange timeline and are reported in `warnings`.

use super::store::{self, enc, pid, MobId, Obj, TimeStamp, Value};
use super::util;
use super::{tables, AAF_AUDIO_SAMPLE_RATE};
use crate::edl::nominal_frame_rate;
use crate::fcpxml::is_generator_source;
use widevideo_core::{FrameRate, Project, Source, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// AAF Edit Protocol operational pattern (`0d011201-...-0105`).
pub const AAF_EDIT_PROTOCOL: &str = "0d011201-0100-0000-060e-2b3404010105";
/// `Usage_TopLevel` from the baseline `UsageType` external enumeration.
pub const AAF_USAGE_TOP_LEVEL: &str = "0d010102-0101-0700-060e-2b3404010101";

/// Result of exporting a project timeline as an AAF file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AafResult {
    /// The AAF structured-storage bytes.
    #[serde(skip)]
    pub aaf: Vec<u8>,
    /// Composition name (the project name, sanitised).
    pub title: String,
    /// Project frame rate used for video slots.
    pub frame_rate: FrameRate,
    /// Timeline length in project frames (latest clip end).
    pub duration_frames: i64,
    /// Composition mobs written (always 1).
    pub compositions: usize,
    /// Master mobs written (one per media source and track kind).
    pub masters: usize,
    /// Media-backed clips written.
    pub clips: usize,
    /// Video and audio track slots written.
    pub tracks: usize,
    /// Human-readable notes about project data the AAF file does not carry.
    pub warnings: Vec<String>,
}

fn clean_title(raw: &str) -> String {
    let line: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = line.chars().take(120).collect::<String>();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed
    }
}

fn base_name(resource: &str) -> Option<&str> {
    resource
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn media_name(source: Option<&Source>, resource: &str) -> String {
    source
        .and_then(|source| source.caption.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| base_name(resource))
        .map(|name| clean_title(name))
        .unwrap_or_else(|| "Media".to_string())
}

/// True for a direct clip resource that names a generator instead of a file.
fn is_generator_resource(resource: &str) -> bool {
    let lower = resource.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower.starts_with('<')
        || lower.starts_with('#')
        || matches!(lower.as_str(), "black" | "white" | "color" | "colour")
}

struct PlannedClip {
    clip_id: String,
    resource: String,
    start: i64,
    duration: i64,
    source_in: i64,
}

struct PlannedTrack {
    name: String,
    kind: TrackKind,
    channel: usize,
    clips: Vec<PlannedClip>,
}

struct MediaMob {
    resource: String,
    kind: TrackKind,
    name: String,
    length_frames: i64,
    master: MobId,
    file: MobId,
    physical: MobId,
}

fn data_def_ref(kind: TrackKind) -> Result<Value, String> {
    let auid = match kind {
        TrackKind::Video => tables::DEF_DATADEF_PICTURE,
        TrackKind::Audio => tables::DEF_DATADEF_SOUND,
    };
    util::weak_ref(
        "DataDefinitionWeakReference",
        store::auid_of(auid).to_vec(),
    )
}

fn timecode_def_ref() -> Result<Value, String> {
    util::weak_ref(
        "DataDefinitionWeakReference",
        store::auid_of(tables::DEF_DATADEF_TIMECODE).to_vec(),
    )
}

fn external_container_ref() -> Result<Value, String> {
    util::weak_ref(
        "ContainerDefinitionWeakReference",
        store::auid_of(tables::DEF_CONTAINERDEF_EXTERNAL).to_vec(),
    )
}

fn network_locator(url: &str) -> Result<Obj, String> {
    let mut locator = Obj::new("NetworkLocator")?;
    locator.put_text(pid::URL_STRING, url);
    Ok(locator)
}

fn timeline_slot(
    slot_id: u32,
    name: Option<&str>,
    segment: Obj,
    edit_rate: (i64, i64),
    track_number: u32,
) -> Result<Obj, String> {
    let mut slot = Obj::new("TimelineMobSlot")?;
    slot.put_u32(pid::SLOT_ID, slot_id);
    if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
        slot.put_text(pid::SLOT_NAME, name);
    }
    slot.put(pid::SEGMENT, Value::Strong(Box::new(segment)));
    slot.put_rational(pid::EDIT_RATE, edit_rate.0, edit_rate.1);
    slot.put_i64(pid::ORIGIN, 0);
    slot.put_u32(pid::PHYSICAL_TRACK_NUMBER, track_number);
    Ok(slot)
}

fn filler(kind: TrackKind, length_units: i64) -> Result<Obj, String> {
    let mut filler = Obj::new("Filler")?;
    filler.put(pid::DATA_DEFINITION, data_def_ref(kind)?);
    filler.put_i64(pid::LENGTH, length_units);
    Ok(filler)
}

fn source_clip(
    kind: TrackKind,
    length_units: i64,
    source_id: &MobId,
    source_slot_id: u32,
    start_units: i64,
) -> Result<Obj, String> {
    let mut clip = Obj::new("SourceClip")?;
    clip.put(pid::DATA_DEFINITION, data_def_ref(kind)?);
    clip.put_i64(pid::LENGTH, length_units);
    clip.put_data(pid::SOURCE_ID, enc::mob_id(source_id));
    clip.put_u32(pid::SOURCE_MOB_SLOT_ID, source_slot_id);
    clip.put_i64(pid::START_TIME, start_units);
    Ok(clip)
}

fn mob(
    class: &str,
    id: &MobId,
    name: &str,
    slots: Vec<Obj>,
    timestamp: &[u8],
) -> Result<Obj, String> {
    let mut mob = Obj::new(class)?;
    mob.put_data(pid::MOB_ID, enc::mob_id(id));
    mob.put_text(pid::MOB_NAME, name);
    mob.put(pid::SLOTS, Value::StrongVec(slots));
    mob.put_data(pid::MOB_LAST_MODIFIED, timestamp.to_vec());
    mob.put_data(pid::MOB_CREATION_TIME, timestamp.to_vec());
    Ok(mob)
}

fn definition(class: &str, auid: &str, name: &str) -> Result<Obj, String> {
    let mut obj = Obj::new(class)?;
    obj.put_auid(pid::IDENTIFICATION, &store::auid_of(auid));
    obj.put_text(pid::NAME, name);
    Ok(obj)
}

fn video_descriptor(
    project: &Project,
    rate: FrameRate,
    length_frames: i64,
    url: &str,
) -> Result<Obj, String> {
    let mut descriptor = Obj::new("CDCIDescriptor")?;
    descriptor
        .put_rational(pid::SAMPLE_RATE, i64::from(rate.num), i64::from(rate.den))
        .put_i64(pid::FILE_LENGTH, length_frames)
        .put_u32(pid::STORED_HEIGHT, project.profile.height)
        .put_u32(pid::STORED_WIDTH, project.profile.width)
        // LayoutType::FullFrame
        .put_data(pid::FRAME_LAYOUT, vec![0]);
    let mut line_map = Vec::with_capacity(8);
    for value in [0i32, 0] {
        line_map.extend_from_slice(&value.to_le_bytes());
    }
    descriptor
        .put_data(pid::VIDEO_LINE_MAP, line_map)
        .put_rational(
            pid::IMAGE_ASPECT_RATIO,
            i64::from(project.profile.display_aspect_num.max(1)),
            i64::from(project.profile.display_aspect_den.max(1)),
        )
        .put_u32(pid::COMPONENT_WIDTH, 8)
        .put_u32(pid::HORIZONTAL_SUBSAMPLING, 2)
        .put(pid::CONTAINER_FORMAT, external_container_ref()?)
        .put(
            pid::LOCATOR,
            Value::StrongVec(vec![network_locator(url)?]),
        );
    Ok(descriptor)
}

fn sound_descriptor(length_samples: i64, url: &str) -> Result<Obj, String> {
    let mut descriptor = Obj::new("SoundDescriptor")?;
    descriptor
        .put_rational(pid::SAMPLE_RATE, i64::from(AAF_AUDIO_SAMPLE_RATE), 1)
        .put_i64(pid::FILE_LENGTH, length_samples)
        .put_rational(pid::AUDIO_SAMPLING_RATE, i64::from(AAF_AUDIO_SAMPLE_RATE), 1)
        .put_u32(pid::CHANNELS, 1)
        .put_u32(pid::QUANTIZATION_BITS, 24)
        .put(pid::CONTAINER_FORMAT, external_container_ref()?)
        .put(
            pid::LOCATOR,
            Value::StrongVec(vec![network_locator(url)?]),
        );
    Ok(descriptor)
}

/// Export the project timeline as an AAF Edit Protocol file.
///
/// `title` overrides the composition and project name (defaults to the project
/// name). See the module documentation for what is written and which timeline
/// features are refused.
pub fn export_aaf(project: &Project, title: Option<&str>) -> Result<AafResult, String> {
    let rate = project.profile.frame_rate;
    if rate.num == 0 || rate.den == 0 {
        return Err("project frame rate is zero".to_string());
    }
    if !project.sequence.transitions.is_empty() {
        return Err(format!(
            "AAF export does not support timeline transitions ({} on the timeline)",
            project.sequence.transitions.len()
        ));
    }
    if let Some((track_id, _)) = project
        .track_mix
        .iter()
        .find(|(_, mix)| !mix.is_default())
    {
        return Err(format!(
            "AAF export does not support audio track mixing (track '{track_id}' has gain/pan settings)"
        ));
    }
    let title = clean_title(title.unwrap_or(&project.name));
    let mut warnings: Vec<String> = Vec::new();

    let mut planned_tracks: Vec<PlannedTrack> = Vec::new();
    let mut media: BTreeMap<(String, u8), MediaMob> = BTreeMap::new();
    let mut total_frames = 0i64;
    let mut clip_total = 0usize;
    let mut video_channel = 0usize;
    let mut video_used = false;
    let mut audio_used = false;

    for track in &project.sequence.tracks {
        if !track.effects.is_empty() {
            return Err(format!(
                "AAF export does not support track effects (track '{}' has {} effect(s))",
                track.name,
                track.effects.len()
            ));
        }
        if track.clips.is_empty() {
            continue;
        }
        let is_video = matches!(track.kind, TrackKind::Video);
        let mut audio_channel = 0usize;
        let channel = if is_video {
            video_used = true;
            video_channel += 1;
            video_channel
        } else {
            audio_used = true;
            audio_channel += 1;
            audio_channel
        };
        if track.muted || track.hidden {
            warnings.push(format!(
                "track '{}' is {} in the project; the AAF file carries its clips without mute/hide state",
                track.name,
                if track.muted { "muted" } else { "hidden" }
            ));
        }
        let mut planned_clips: Vec<PlannedClip> = Vec::new();
        for clip in &track.clips {
            if clip.start.0 < 0 || clip.duration.0 <= 0 || clip.source_in.0 < 0 {
                return Err(format!(
                    "clip '{}' has an invalid range [{}, {}) or source in {}",
                    clip.id,
                    clip.start.0,
                    clip.start.0 + clip.duration.0,
                    clip.source_in.0
                ));
            }
            if !clip.effects.is_empty() {
                return Err(format!(
                    "AAF export does not support clip effects (clip '{}' has {} effect(s))",
                    clip.id,
                    clip.effects.len()
                ));
            }
            if (clip.speed - 1.0).abs() > 1e-9 {
                return Err(format!(
                    "AAF export does not support speed changes (clip '{}' runs at {}x)",
                    clip.id, clip.speed
                ));
            }
            let source = clip
                .source_id
                .as_deref()
                .and_then(|id| project.bin.iter().find(|source| source.id == id));
            if let Some(source) = source {
                if is_generator_source(source) || source.is_title() {
                    return Err(format!(
                        "AAF export does not support title/generator clip '{}' (source '{}' has no media file)",
                        clip.id, source.id
                    ));
                }
            }
            let resource = match source {
                Some(source) if !source.resource.trim().is_empty() => {
                    source.resource.trim().to_string()
                }
                _ => match clip
                    .resource
                    .as_deref()
                    .map(str::trim)
                    .filter(|resource| !resource.is_empty())
                {
                    Some(resource) if !is_generator_resource(resource) => resource.to_string(),
                    _ => {
                        return Err(format!(
                            "AAF export does not support title/generator clip '{}' (it has no media file)",
                            clip.id
                        ))
                    }
                },
            };
            let source_length = source
                .and_then(|source| source.length)
                .map(|length| length.0)
                .filter(|length| *length > 0);
            let needed = clip.source_in.0 + clip.duration.0;
            let kind_code = u8::from(!is_video);
            let media_kind = if is_video { "picture" } else { "sound" };
            let entry = media.entry((resource.clone(), kind_code)).or_insert_with(|| MediaMob {
                resource: resource.clone(),
                kind: track.kind,
                name: media_name(source, &resource),
                length_frames: source_length.unwrap_or(needed),
                master: util::mob_id(&format!(
                    "{}/{media_kind}/master/{resource}",
                    project.id
                )),
                file: util::mob_id(&format!(
                    "{}/{media_kind}/file/{resource}",
                    project.id
                )),
                physical: util::mob_id(&format!(
                    "{}/{media_kind}/physical/{resource}",
                    project.id
                )),
            });
            entry.length_frames = entry
                .length_frames
                .max(source_length.unwrap_or(0))
                .max(needed);
            total_frames = total_frames.max(clip.start.0 + clip.duration.0);
            clip_total += 1;
            planned_clips.push(PlannedClip {
                clip_id: clip.id.clone(),
                resource,
                start: clip.start.0,
                duration: clip.duration.0,
                source_in: clip.source_in.0,
            });
        }
        let fallback_name = if is_video {
            format!("V{video_channel}")
        } else {
            format!("A{}", planned_tracks_audio_count(&planned_tracks) + 1)
        };
        let name = if track.name.trim().is_empty() {
            fallback_name
        } else {
            track.name.trim().to_string()
        };
        planned_tracks.push(PlannedTrack {
            name,
            kind: track.kind,
            channel,
            clips: planned_clips,
        });
    }

    if !project.markers.is_empty() {
        warnings.push(format!(
            "{} marker(s) are not exported; AAF export carries picture and sound only",
            project.markers.len()
        ));
    }
    if !project.guides.is_empty() {
        warnings.push(format!(
            "{} guide(s) are not exported; AAF export carries picture and sound only",
            project.guides.len()
        ));
    }

    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let timestamp_bytes = enc::timestamp(TimeStamp::from_unix_seconds(seconds));

    // Media mob chain: physical SourceMob <- file SourceMob <- MasterMob.
    let mut media_objs: Vec<Obj> = Vec::new();
    for ((_, kind_code), info) in &media {
        let kind = info.kind;
        let is_video = *kind_code == 0;
        let (edit_rate, length_units) = if is_video {
            (
                (i64::from(rate.num), i64::from(rate.den)),
                info.length_frames,
            )
        } else {
            (
                (i64::from(AAF_AUDIO_SAMPLE_RATE), 1),
                util::frame_to_samples(info.length_frames, rate),
            )
        };
        let url = util::path_to_url(&info.resource);
        let file_name = base_name(&info.resource)
            .map(clean_title)
            .unwrap_or_else(|| info.name.clone());

        let mut import_descriptor = Obj::new("ImportDescriptor")?;
        import_descriptor.put(
            pid::LOCATOR,
            Value::StrongVec(vec![network_locator(&url)?]),
        );
        let mut physical_mob = mob(
            "SourceMob",
            &info.physical,
            &file_name,
            vec![timeline_slot(
                1,
                None,
                source_clip(kind, length_units, &[0u8; 32], 0, 0)?,
                edit_rate,
                1,
            )?],
            &timestamp_bytes,
        )?;
        physical_mob.put(
            pid::ESSENCE_DESCRIPTION,
            Value::Strong(Box::new(import_descriptor)),
        );
        media_objs.push(physical_mob);

        let descriptor = if is_video {
            video_descriptor(project, rate, length_units, &url)?
        } else {
            sound_descriptor(length_units, &url)?
        };
        let mut file_mob = mob(
            "SourceMob",
            &info.file,
            &info.name,
            vec![timeline_slot(
                1,
                None,
                source_clip(kind, length_units, &info.physical, 1, 0)?,
                edit_rate,
                1,
            )?],
            &timestamp_bytes,
        )?;
        file_mob.put(pid::ESSENCE_DESCRIPTION, Value::Strong(Box::new(descriptor)));
        media_objs.push(file_mob);

        let master_mob = mob(
            "MasterMob",
            &info.master,
            &info.name,
            vec![timeline_slot(
                1,
                None,
                source_clip(kind, length_units, &info.file, 1, 0)?,
                edit_rate,
                1,
            )?],
            &timestamp_bytes,
        )?;
        media_objs.push(master_mob);
    }

    // Composition slot 1: the sequence timecode. Then one slot per track.
    let mut composition_slots: Vec<Obj> = Vec::new();
    let mut timecode = Obj::new("Timecode")?;
    timecode
        .put(pid::DATA_DEFINITION, timecode_def_ref()?)
        .put_i64(pid::LENGTH, total_frames)
        .put_i64(pid::TC_START, 0)
        .put_data(pid::TC_FPS, enc::u16v(nominal_frame_rate(rate) as u16))
        .put_bool(pid::TC_DROP, false);
    composition_slots.push(timeline_slot(
        1,
        Some("TC1"),
        timecode,
        (i64::from(rate.num), i64::from(rate.den)),
        1,
    )?);
    let mut audio_slots = 0usize;
    for (index, planned) in planned_tracks.iter().enumerate() {
        let is_video = planned.kind == TrackKind::Video;
        let unit_rate = if is_video {
            (i64::from(rate.num), i64::from(rate.den))
        } else {
            (i64::from(AAF_AUDIO_SAMPLE_RATE), 1)
        };
        let total_units = if is_video {
            total_frames
        } else {
            util::frame_to_samples(total_frames, rate)
        };
        let mut components: Vec<Obj> = Vec::new();
        let mut cursor = 0i64;
        let mut clips: Vec<&PlannedClip> = planned.clips.iter().collect();
        clips.sort_by_key(|clip| clip.start);
        for clip in clips {
            let start_units = if is_video {
                clip.start
            } else {
                util::frame_to_samples(clip.start, rate)
            };
            let end_units = if is_video {
                clip.start + clip.duration
            } else {
                util::frame_to_samples(clip.start + clip.duration, rate)
            };
            if start_units > cursor {
                components.push(filler(planned.kind, start_units - cursor)?);
            }
            let length_units = end_units - start_units;
            if length_units <= 0 {
                return Err(format!(
                    "clip '{}' is shorter than one audio sample at 48 kHz",
                    clip.clip_id
                ));
            }
            let start_time_units = if is_video {
                clip.source_in
            } else {
                util::frame_to_samples(clip.source_in, rate)
            };
            let info = media
                .get(&(clip.resource.clone(), u8::from(!is_video)))
                .ok_or_else(|| format!("clip '{}' has no media mob", clip.clip_id))?;
            components.push(source_clip(
                planned.kind,
                length_units,
                &info.master,
                1,
                start_time_units,
            )?);
            cursor = end_units;
        }
        if cursor < total_units {
            components.push(filler(planned.kind, total_units - cursor)?);
        }
        let mut sequence = Obj::new("Sequence")?;
        sequence
            .put(pid::DATA_DEFINITION, data_def_ref(planned.kind)?)
            .put_i64(pid::LENGTH, total_units)
            .put(pid::COMPONENTS, Value::StrongVec(components));
        let track_number = if is_video {
            planned.channel as u32
        } else {
            audio_slots += 1;
            audio_slots as u32
        };
        composition_slots.push(timeline_slot(
            index as u32 + 2,
            Some(&planned.name),
            sequence,
            unit_rate,
            track_number,
        )?);
    }

    let composition_id = util::mob_id(&format!("composition/{}/{}", project.id, title));
    let mut composition = mob(
        "CompositionMob",
        &composition_id,
        &title,
        composition_slots,
        &timestamp_bytes,
    )?;
    composition.put_auid(pid::USAGE_CODE, &store::auid_of(AAF_USAGE_TOP_LEVEL));

    let mut dictionary = Obj::new("Dictionary")?;
    let mut data_defs: Vec<Obj> = Vec::new();
    if video_used {
        data_defs.push(definition(
            "DataDefinition",
            tables::DEF_DATADEF_PICTURE,
            "Picture",
        )?);
    }
    if audio_used {
        data_defs.push(definition(
            "DataDefinition",
            tables::DEF_DATADEF_SOUND,
            "Sound",
        )?);
    }
    data_defs.push(definition(
        "DataDefinition",
        tables::DEF_DATADEF_TIMECODE,
        "Timecode",
    )?);
    dictionary.put(pid::DATA_DEFINITIONS, Value::StrongSet(data_defs));
    if !media.is_empty() {
        dictionary.put(
            pid::CONTAINER_DEFINITIONS,
            Value::StrongSet(vec![definition(
                "ContainerDefinition",
                tables::DEF_CONTAINERDEF_EXTERNAL,
                "External",
            )?]),
        );
    }

    let mut identification = Obj::new("Identification")?;
    identification
        .put_text(pid::COMPANY_NAME, "wide.video")
        .put_text(pid::PRODUCT_NAME, "wide.video")
        .put_text(pid::PRODUCT_VERSION_STRING, env!("CARGO_PKG_VERSION"))
        .put_auid(pid::PRODUCT_ID, &util::hash16("wide.video/product"))
        .put_data(pid::DATE, timestamp_bytes.clone())
        .put_auid(
            pid::GENERATION_AUID,
            &util::hash16(&format!(
                "wide.video/generation/{}/{}/{nanos}",
                project.id, title
            )),
        )
        .put_text(pid::PLATFORM, "wide.video");

    let mut all_mobs = Vec::with_capacity(media_objs.len() + 1);
    all_mobs.push(composition);
    all_mobs.extend(media_objs);
    let mut content = Obj::new("ContentStorage")?;
    content.put(pid::MOBS, Value::StrongSet(all_mobs));

    let mut header = Obj::new("Header")?;
    header
        .put_data(pid::BYTE_ORDER, enc::u16v(0x4949))
        .put_data(pid::LAST_MODIFIED, timestamp_bytes)
        .put(pid::CONTENT, Value::Strong(Box::new(content)))
        .put(pid::DICTIONARY, Value::Strong(Box::new(dictionary)))
        .put_data(pid::VERSION, enc::version(1, 1))
        .put(pid::IDENTIFICATION_LIST, Value::StrongVec(vec![identification]))
        .put_data(pid::OBJECT_MODEL_VERSION, enc::u32(1))
        .put_auid(
            pid::OPERATIONAL_PATTERN,
            &store::auid_of(AAF_EDIT_PROTOCOL),
        );
    let aaf = store::write_file(&header)?;

    Ok(AafResult {
        aaf,
        title,
        frame_rate: rate,
        duration_frames: total_frames,
        compositions: 1,
        masters: media.len(),
        clips: clip_total,
        tracks: planned_tracks.len(),
        warnings,
    })
}

fn planned_tracks_audio_count(tracks: &[PlannedTrack]) -> usize {
    tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aaf::import::import_aaf;
    use widevideo_core::Operation;
    use serde_json::json;

    fn test_project() -> Project {
        serde_json::from_value(json!({
            "id": "p-aaf",
            "name": "AAF Test: Cut & Colour",
            "profile": {
                "width": 1920, "height": 1080,
                "frame_rate": { "num": 25, "den": 1 },
                "progressive": true,
                "sample_aspect_num": 1, "sample_aspect_den": 1,
                "display_aspect_num": 16, "display_aspect_den": 9,
                "colorspace": 709
            },
            "bin": [
                {
                    "id": "s-a", "service": "avformat-novalidate",
                    "resource": "/media/Shots/A001_C003.mov",
                    "length": 500, "caption": "Opening shot"
                },
                {
                    "id": "s-b", "service": "avformat-novalidate",
                    "resource": "C:\\media\\b-roll.wav",
                    "length": 500
                }
            ],
            "sequence": {
                "id": "seq",
                "tracks": [
                    {
                        "id": "v1", "kind": "video", "name": "V1",
                        "clips": [
                            {
                                "id": "v-clip", "source_id": "s-a",
                                "start": 0, "duration": 75, "source_in": 10
                            },
                            {
                                "id": "v-clip2", "source_id": "s-a",
                                "start": 100, "duration": 50, "source_in": 200
                            }
                        ]
                    },
                    {
                        "id": "a1", "kind": "audio", "name": "A1",
                        "clips": [
                            {
                                "id": "a-clip", "source_id": "s-b",
                                "start": 25, "duration": 50, "source_in": 5
                            }
                        ]
                    }
                ]
            }
        }))
        .expect("valid test project")
    }

    #[test]
    fn export_writes_a_readable_structured_storage_file() {
        let project = test_project();
        let result = export_aaf(&project, None).unwrap();
        assert_eq!(result.title, "AAF Test: Cut & Colour");
        assert_eq!(result.duration_frames, 150);
        assert_eq!(result.clips, 3);
        assert_eq!(result.tracks, 2);
        assert_eq!(result.masters, 2);
        assert!(result.aaf.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]));
        let root = store::read_file(&result.aaf).unwrap();
        let header = root.strong(pid::ROOT_HEADER).unwrap();
        assert_eq!(header.class_name(), Some("Header"));
        let content = header.strong(pid::CONTENT).unwrap();
        let mobs = content.objs(pid::MOBS);
        assert_eq!(mobs.len(), 7); // composition + 3 mobs for each of 2 sources
        assert!(mobs.iter().any(|mob| mob.is_a("CompositionMob")));
        assert_eq!(mobs.iter().filter(|mob| mob.is_a("MasterMob")).count(), 2);
        assert_eq!(mobs.iter().filter(|mob| mob.is_a("SourceMob")).count(), 4);
    }

    #[test]
    fn exported_timeline_imports_back_into_operations() {
        let project = test_project();
        let exported = export_aaf(&project, None).unwrap();
        let empty = Project::empty("Empty", project.profile.clone());
        let mut target = empty;
        target.bin = project.bin.clone();
        let imported = import_aaf(&target, &exported.aaf, None).unwrap();
        assert_eq!(imported.title, "AAF Test: Cut & Colour");
        assert_eq!(imported.fps, 25);
        assert_eq!(imported.clips, 3);
        assert_eq!(imported.skipped, 0);
        assert_eq!(imported.tracks_created, 2);
        let mut clips: Vec<_> = imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddClip { track_id, clip } => Some((track_id.clone(), clip.clone())),
                _ => None,
            })
            .collect();
        clips.sort_by_key(|(_, clip)| (clip.start.clone(), clip.id.clone()));
        assert_eq!(clips.len(), 3);
        let video: Vec<_> = clips
            .iter()
            .filter(|(_, clip)| clip.start.0 >= 0 && clip.duration.0 > 0)
            .collect();
        assert!(video.iter().any(|(_, clip)| clip.start.0 == 0
            && clip.duration.0 == 75
            && clip.source_in.0 == 10));
        assert!(video.iter().any(|(_, clip)| clip.start.0 == 100
            && clip.duration.0 == 50
            && clip.source_in.0 == 200));
        assert!(video.iter().any(|(_, clip)| clip.start.0 == 25
            && clip.duration.0 == 50
            && clip.source_in.0 == 5));
        assert_eq!(imported.tracks_created, 2);
        let tracks: Vec<_> = imported
            .operations
            .iter()
            .filter_map(|op| match op {
                Operation::AddTrack { track } => Some(track.kind.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(tracks, vec![TrackKind::Video, TrackKind::Audio]);
    }

    #[test]
    fn export_refuses_unsupported_timeline_features_with_clear_errors() {
        let mut project = test_project();
        project.sequence.transitions.push(serde_json::from_value(json!({
            "id": "t1", "service": "luma", "from_track": "v1", "to_track": "v1"
        })).unwrap());
        let err = export_aaf(&project, None).unwrap_err();
        assert!(err.contains("does not support timeline transitions"), "{err}");

        let mut project = test_project();
        project.sequence.tracks[0].clips[0].speed = 2.0;
        let err = export_aaf(&project, None).unwrap_err();
        assert!(err.contains("does not support speed changes"), "{err}");

        let mut project = test_project();
        project.sequence.tracks[0].clips[0].effects.push(serde_json::from_value(json!({
            "id": "fx1", "service": "brightness", "params": {}
        })).unwrap());
        let err = export_aaf(&project, None).unwrap_err();
        assert!(err.contains("does not support clip effects"), "{err}");

        let mut project = test_project();
        project.sequence.tracks[1].effects.push(serde_json::from_value(json!({
            "id": "fx2", "service": "volume", "params": {}
        })).unwrap());
        let err = export_aaf(&project, None).unwrap_err();
        assert!(err.contains("does not support track effects"), "{err}");

        let mut project = test_project();
        project.bin.push(serde_json::from_value(json!({
            "id": "s-title", "service": "kdenlivetitle", "resource": ""
        })).unwrap());
        project.sequence.tracks[0].clips[0].source_id = Some("s-title".into());
        let err = export_aaf(&project, None).unwrap_err();
        assert!(err.contains("does not support title/generator"), "{err}");

        let mut project = test_project();
        project.track_mix.insert(
            "a1".into(),
            widevideo_core::TrackMix {
                gain_db: -3.0,
                pan: 0.0,
            },
        );
        let err = export_aaf(&project, None).unwrap_err();
        assert!(err.contains("does not support audio track mixing"), "{err}");
    }
}
