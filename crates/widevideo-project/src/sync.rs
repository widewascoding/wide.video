//! Write typed model edits back into a `.kdenlive` XML document.
//!
//! Sync is a reconciler: it makes the timeline tractors, primary playlists and
//! user effect filters match the model while leaving every node it does not
//! understand (bin producers, internal filters, Kdenlive UI state, comments)
//! untouched. Clips are matched to existing `<entry>` nodes so their properties
//! and effect filters survive.

use crate::error::ProjectError;
use crate::import::{
    analyze_document, is_effect_metadata_property, is_internal_transition, is_user_filter,
    parse_filter_range, WIDEVIDEO_ADDED_PROPERTY, WIDEVIDEO_FAVORITE_PROPERTY, WIDEVIDEO_ID_PROPERTY,
    WIDEVIDEO_KEYWORDS_PROPERTY, WIDEVIDEO_LABEL_PROPERTY, WIDEVIDEO_REVISION_PROPERTY,
    WIDEVIDEO_SOURCE_PROPERTY, WIDEVIDEO_TIMEWARP_PROPERTY, WIDEVIDEO_TIMEWARP_SOURCE_PROPERTY,
};
use crate::xml::{XmlDocument, XmlElement, XmlNode};
use widevideo_core::{
    format_keyframe_string, Clip, Effect, Frame, FrameRate, Marker, MarkerCategory, ParamValue,
    Project, Source, Track, TrackKind, TrackMix, Transition,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

const GUIDE_CATEGORIES_PROPERTY: &str = "kdenlive:docproperties.guidesCategories";
const GUIDES_PROPERTY: &str = "kdenlive:sequenceproperties.guides";


#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncReport {
    pub tracks_added: usize,
    pub tracks_removed: usize,
    pub tracks_updated: usize,
    /// Playlist entries written (new or already present).
    pub clips_added: usize,
    pub clips_updated: usize,
    pub clips_removed: usize,
    /// Project duration after sync, in frames.
    pub duration_frames: i64,
    /// Timeline markers present in the model after sync.
    #[serde(default)]
    pub markers_synced: usize,
    /// User timeline transitions present in the model after sync.
    #[serde(default)]
    pub transitions_synced: usize,
    /// User effects (clip and track) present in the model after sync.
    #[serde(default)]
    pub effects_synced: usize,
    /// Newly imported bin sources written as MLT producers.
    #[serde(default)]
    pub sources_added: usize,
    /// Existing bin sources whose producer properties were rewritten (title
    /// text, size or colour edits).
    #[serde(default)]
    pub sources_updated: usize,
    /// Bin sources removed from the model whose producers were dropped.
    #[serde(default)]
    pub sources_removed: usize,
    pub warnings: Vec<String>,
}

/// Properties on a `<transition>` node that are managed structurally rather
/// than through `Transition::params`.
const MANAGED_TRANSITION_PROPERTIES: [&str; 6] = [
    "a_track",
    "b_track",
    "mlt_service",
    "disable",
    "internal_added",
    WIDEVIDEO_ID_PROPERTY,
];

/// Apply `project` to a Kdenlive XML document that was imported from the same
/// document (see [`crate::import::import_kdenlive`]).
pub fn sync_kdenlive(doc: &mut XmlDocument, project: &Project) -> Result<SyncReport, ProjectError> {
    if doc.root.name != "mlt" {
        return Err(ProjectError::UnexpectedRoot(doc.root.name.clone()));
    }
    if !project.guides.is_empty() {
        return Err(ProjectError::Bridge(
            "project.guides is not backed by Kdenlive; timeline markers are stored in project.markers"
                .into(),
        ));
    }
    project.validate()?;

    let before = analyze_document(doc)?;
    let previous_bin = before.project.bin;
    let layout = before.layout;
    let rate = project.profile.frame_rate;
    let mut report = SyncReport::default();

    sync_profile(&mut doc.root, &project.profile);

    let mut source_producer: HashMap<String, String> = project
        .bin
        .iter()
        .filter_map(|s| {
            s.extra
                .get(WIDEVIDEO_SOURCE_PROPERTY)
                .map(|p| (s.id.clone(), p.clone()))
        })
        .collect();

    // --- reconcile bin sources (new imports / removals) ---
    let timeline_playlists: HashSet<String> = layout
        .tracks
        .iter()
        .flat_map(|t| t.playlists.iter().cloned())
        .collect();
    sync_bin_sources(
        &mut doc.root,
        project,
        &previous_bin,
        rate,
        &timeline_playlists,
        &mut source_producer,
        &mut report,
    )?;

    // --- per-clip timewarp producers for clips whose speed is not 1x ---
    let timewarp_producer =
        sync_timewarp_producers(&mut doc.root, project, rate, &source_producer, &mut report)?;

    // --- capture the sequence tractor's current track references ---
    let seq_id = layout.sequence_tractor.clone();
    let old_ref_producers: Vec<String> = {
        let seq = root_el(&doc.root, "tractor", &seq_id)
            .ok_or_else(|| ProjectError::Bridge(format!("timeline tractor {seq_id} is missing")))?;
        seq.children_named("track")
            .filter_map(|t| t.attr("producer").map(str::to_string))
            .collect()
    };
    let old_ref_elements: HashMap<String, XmlElement> = {
        let seq = root_el(&doc.root, "tractor", &seq_id)
            .ok_or_else(|| ProjectError::Bridge(format!("timeline tractor {seq_id} is missing")))?;
        seq.children_named("track")
            .filter_map(|t| t.attr("producer").map(|p| (p.to_string(), t.clone())))
            .collect()
    };

    // --- snapshot every existing clip entry by model clip id ---
    // Entries are keyed by clip id rather than by track so a clip moved to
    // another track in the model reuses its original `<entry>` (keeping its
    // `kdenlive:id` and any extra properties) on the destination track.
    // Values are `(origin track id, entry element)` so the destination track
    // can tell which of its own old entries were actually kept.
    let mut entry_pool: HashMap<String, (String, XmlElement)> = HashMap::new();
    {
        let primary_by_track: HashMap<&str, &str> = layout
            .tracks
            .iter()
            .map(|t| (t.model_id.as_str(), t.primary_playlist.as_str()))
            .collect();
        let mut entries_by_playlist: HashMap<&str, Vec<&XmlElement>> = HashMap::new();
        for (clip_id, clip_layout) in &layout.clips {
            let Some(playlist_id) = primary_by_track.get(clip_layout.track_id.as_str()) else {
                continue;
            };
            let entries = entries_by_playlist.entry(*playlist_id).or_insert_with(|| {
                root_el(&doc.root, "playlist", playlist_id)
                    .map(|pl| pl.children_named("entry").collect())
                    .unwrap_or_default()
            });
            if let Some(entry) = entries.get(clip_layout.entry_index) {
                entry_pool.insert(
                    clip_id.clone(),
                    (clip_layout.track_id.clone(), (*entry).clone()),
                );
            }
        }
    }

    // --- reconcile tracks (existing, new, removed) ---
    let mut existing: HashMap<String, crate::import::TrackLayout> = layout
        .tracks
        .iter()
        .map(|t| (t.model_id.clone(), t.clone()))
        .collect();
    let mut next_tractor = max_suffix(&doc.root, "tractor") + 1;
    let mut next_playlist = max_suffix(&doc.root, "playlist") + 1;
    let mut next_kdenlive_id = layout.next_kdenlive_id;
    let mut next_filter = max_id_suffix(&doc.root, "filter") + 1;
    let mut audio_ordinal = 0usize;
    let mut video_ordinal = 0usize;
    let mut model_tractors: Vec<String> = Vec::new();
    let mut model_kinds: Vec<TrackKind> = Vec::new();
    let mut model_is_new: Vec<bool> = Vec::new();

    for track in &project.sequence.tracks {
        let ordinal = match track.kind {
            TrackKind::Audio => {
                audio_ordinal += 1;
                audio_ordinal
            }
            TrackKind::Video => {
                video_ordinal += 1;
                video_ordinal
            }
        };
        let default_name = format!(
            "{} {ordinal}",
            match track.kind {
                TrackKind::Audio => "Audio",
                TrackKind::Video => "Video",
            }
        );
        match existing.remove(&track.id) {
            Some(tl) => {
                sync_track_contents(
                    &mut doc.root,
                    &tl,
                    track,
                    &default_name,
                    rate,
                    &entry_pool,
                    &source_producer,
                    &timewarp_producer,
                    &mut next_kdenlive_id,
                    &mut next_filter,
                    &mut report,
                    project.track_mix.get(&track.id).copied().unwrap_or_default(),
                )?;
                model_tractors.push(tl.mlt_tractor.clone());
                model_kinds.push(track.kind);
                model_is_new.push(false);
                report.tracks_updated += 1;
            }
            None => {
                let (tractor_id, playlist_a, playlist_b) = create_track(
                    &mut doc.root,
                    &seq_id,
                    track,
                    &default_name,
                    &mut next_tractor,
                    &mut next_playlist,
                )?;
                let tl = crate::import::TrackLayout {
                    model_id: track.id.clone(),
                    mlt_tractor: tractor_id.clone(),
                    playlists: vec![playlist_a.clone(), playlist_b],
                    primary_playlist: playlist_a,
                };
                sync_track_contents(
                    &mut doc.root,
                    &tl,
                    track,
                    &default_name,
                    rate,
                    &entry_pool,
                    &source_producer,
                    &timewarp_producer,
                    &mut next_kdenlive_id,
                    &mut next_filter,
                    &mut report,
                    project.track_mix.get(&track.id).copied().unwrap_or_default(),
                )?;
                model_tractors.push(tractor_id);
                model_kinds.push(track.kind);
                model_is_new.push(true);
                report.tracks_added += 1;
            }
        }
    }

    // Tracks no longer in the model: drop their tractors and playlists.
    for tl in existing.values() {
        for pid in &tl.playlists {
            remove_root_element(&mut doc.root, pid);
        }
        remove_root_element(&mut doc.root, &tl.mlt_tractor);
        report.tracks_removed += 1;
    }

    let duration = project_duration(project);

    // --- rebuild track references, remap transitions, add internal ones ---
    let original_tractors: HashSet<&str> = layout.tracks.iter().map(|t| t.mlt_tractor.as_str()).collect();
    let black_producers: Vec<String> = old_ref_producers
        .iter()
        .filter(|p| !original_tractors.contains(p.as_str()))
        .cloned()
        .collect();
    let mut next_transition = max_suffix(&doc.root, "transition") + 1;
    {
        let seq = root_el_mut(&mut doc.root, "tractor", &seq_id)
            .ok_or_else(|| ProjectError::Bridge(format!("timeline tractor {seq_id} is missing")))?;
        rebuild_track_refs(
            seq,
            &old_ref_producers,
            &old_ref_elements,
            &black_producers,
            &model_tractors,
            &model_is_new,
            &model_kinds,
            &mut next_transition,
            &mut report,
        );

        // User transitions (Kdenlive compositions) are reconciled against the
        // model after track order is final; internal ones stay untouched.
        sync_transitions(
            seq,
            project,
            black_producers.len(),
            &mut next_transition,
            &mut report,
        );

        // durations and timeline properties on the sequence tractor
        let duration_prop = seq.property("kdenlive:duration").map(str::to_string);
        if duration > Frame::ZERO {
            let last = rate.frame_to_mlt_clock(duration - Frame(1));
            seq.set_attr("out", last.clone());
            if let Some(existing) = duration_prop {
                seq.set_property(
                    "kdenlive:duration",
                    format_duration_property(&existing, duration, rate),
                );
            }
            if seq.property("kdenlive:maxduration").is_some() {
                seq.set_property("kdenlive:maxduration", duration.get().to_string());
            }
        } else {
            seq.remove_attr("out");
            if let Some(existing) = duration_prop {
                seq.set_property(
                    "kdenlive:duration",
                    format_duration_property(&existing, Frame::ZERO, rate),
                );
            }
            if seq.property("kdenlive:maxduration").is_some() {
                seq.set_property("kdenlive:maxduration", "0");
            }
        }
        if seq
            .property("kdenlive:sequenceproperties.tracksCount")
            .is_some()
        {
            seq.set_property(
                "kdenlive:sequenceproperties.tracksCount",
                project.sequence.tracks.len().to_string(),
            );
        }
    }

    // --- wrapper project tractor (newer Kdenlive files) ---
    if let Some(wrapper_id) = layout.wrapper_tractor.clone() {
        if let Some(wrapper) = root_el_mut(&mut doc.root, "tractor", &wrapper_id) {
            if duration > Frame::ZERO {
                let last = rate.frame_to_mlt_clock(duration - Frame(1));
                wrapper.set_attr("out", last.clone());
                for node in wrapper.children.iter_mut() {
                    if let XmlNode::Element(el) = node {
                        if el.name == "track"
                            && el.attr("producer") == Some(seq_id.as_str())
                            && el.attr("out").is_some()
                        {
                            el.set_attr("out", last.clone());
                        }
                    }
                }
            } else {
                wrapper.remove_attr("out");
            }
        }
    }

    // --- zone: update whichever property location the document already uses ---
    if let Some(zone) = project.zone {
        let zi = zone.start.get();
        let zo = zone.start.get() + zone.duration.get() - 1;
        let seq_has_zone = root_el(&doc.root, "tractor", &seq_id).is_some_and(|s| {
            s.property("kdenlive:sequenceproperties.zonein").is_some()
                || s.property("kdenlive:sequenceproperties.zoneout").is_some()
        });
        let main_bin_has_zone = main_bin(&doc.root).is_some_and(|b| {
            b.property("kdenlive:docproperties.zonein").is_some()
                || b.property("kdenlive:docproperties.zoneout").is_some()
        });
        if seq_has_zone || !main_bin_has_zone {
            if let Some(seq) = root_el_mut(&mut doc.root, "tractor", &seq_id) {
                seq.set_property("kdenlive:sequenceproperties.zonein", zi.to_string());
                seq.set_property("kdenlive:sequenceproperties.zoneout", zo.to_string());
            }
        } else if let Some(bin) = main_bin_mut(&mut doc.root) {
            bin.set_property("kdenlive:docproperties.zonein", zi.to_string());
            bin.set_property("kdenlive:docproperties.zoneout", zo.to_string());
        }
    } else {
        // No zone: drop the properties wherever they were written so re-import
        // sees the same cleared state.
        if let Some(seq) = root_el_mut(&mut doc.root, "tractor", &seq_id) {
            seq.remove_property("kdenlive:sequenceproperties.zonein");
            seq.remove_property("kdenlive:sequenceproperties.zoneout");
        }
        if let Some(bin) = main_bin_mut(&mut doc.root) {
            bin.remove_property("kdenlive:docproperties.zonein");
            bin.remove_property("kdenlive:docproperties.zoneout");
        }
    }

    // --- timeline markers and their categories (Kdenlive guides) ---
    sync_markers(doc, &seq_id, project, &mut report);

    // --- stabilise model ids and revision in the document ---
    stabilize_ids(doc, project)?;

    report.duration_frames = duration.get();
    Ok(report)
}

/// Serialise the categories property the way Kdenlive writes it.
fn categories_json(categories: &[MarkerCategory]) -> String {
    let items: Vec<Value> = categories
        .iter()
        .map(|c| json!({ "index": c.index, "comment": c.name, "color": c.color }))
        .collect();
    serde_json::to_string_pretty(&Value::Array(items)).unwrap_or_else(|_| "[]".into())
}

fn parse_categories_property(raw: &str) -> Option<Vec<MarkerCategory>> {
    let Value::Array(items) = serde_json::from_str::<Value>(raw).ok()? else {
        return None;
    };
    let mut categories = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(index) = obj.get("index").and_then(|v| v.as_i64()) else {
            continue;
        };
        if !seen.insert(index) {
            continue;
        }
        let name = obj
            .get("comment")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Category {}", index + 1));
        let color = obj
            .get("color")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| MarkerCategory::default_at(index).map(|c| c.color))
            .unwrap_or_else(|| "#9b59b6".to_string());
        categories.push(MarkerCategory { index, name, color });
    }
    Some(categories)
}

/// Map a model marker to the integer `type` stored in Kdenlive's guides JSON.
/// Mirrors `widevideo_core::resolve_marker_category` + the import fallback rules.
fn marker_type_index(categories: &[MarkerCategory], marker: &Marker) -> i64 {
    let name = marker
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let color = marker
        .color
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(name) = name {
        if let Some(found) = categories.iter().find(|c| c.name == name) {
            return found.index;
        }
        if let Some(default) = MarkerCategory::defaults().into_iter().find(|c| c.name == name) {
            if !categories.iter().any(|c| c.index == default.index) {
                return default.index;
            }
        }
    }
    if let Some(color) = color {
        if let Some(found) = categories
            .iter()
            .find(|c| c.color.eq_ignore_ascii_case(color))
        {
            return found.index;
        }
        if let Some(default) = MarkerCategory::defaults()
            .into_iter()
            .find(|c| c.color.eq_ignore_ascii_case(color))
        {
            if !categories.iter().any(|c| c.index == default.index) {
                return default.index;
            }
        }
    }
    categories.iter().map(|c| c.index).min().unwrap_or(0)
}

/// Write `markers` to the sequence tractor's `guides` property and the
/// category table to `main_bin`. Untouched properties keep their original
/// text; existing marker objects are reused by `widevideo:id` or position so
/// unknown JSON keys survive.
fn sync_markers(doc: &mut XmlDocument, seq_id: &str, project: &Project, report: &mut SyncReport) {
    // --- categories on main_bin ---
    let existing_categories = main_bin(&doc.root).and_then(|b| b.property_owned(GUIDE_CATEGORIES_PROPERTY));
    let categories_same = match existing_categories.as_deref() {
        Some(raw) => parse_categories_property(raw).unwrap_or_else(MarkerCategory::defaults)
            == project.marker_categories,
        // A document with no category table keeps being written without one
        // until a marker actually needs saving (then Kdenlive's table is
        // materialised too).
        None => project.marker_categories == MarkerCategory::defaults() && project.markers.is_empty(),
    };
    if !categories_same {
        if let Some(bin) = main_bin_mut(&mut doc.root) {
            bin.set_property(GUIDE_CATEGORIES_PROPERTY, categories_json(&project.marker_categories));
        } else {
            report
                .warnings
                .push("document has no main_bin playlist; marker categories were not written".into());
        }
    }

    // --- guides on the sequence tractor ---
    let Some(seq) = root_el_mut(&mut doc.root, "tractor", seq_id) else {
        return;
    };
    let existing_raw = seq.property_owned(GUIDES_PROPERTY);
    let existing_parsed = existing_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let existing_items: Vec<Map<String, Value>> = existing_parsed
        .as_ref()
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_object().cloned())
                .collect()
        })
        .unwrap_or_default();

    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut by_pos: HashMap<i64, usize> = HashMap::new();
    for (i, obj) in existing_items.iter().enumerate() {
        if let Some(id) = obj.get("widevideo:id").and_then(|v| v.as_str()) {
            by_id.entry(id.to_string()).or_insert(i);
        }
        if let Some(pos) = obj.get("pos").and_then(|v| v.as_i64()) {
            by_pos.entry(pos).or_insert(i);
        }
    }
    let mut claimed = vec![false; existing_items.len()];
    let mut desired: Vec<Map<String, Value>> = Vec::with_capacity(project.markers.len());
    for marker in &project.markers {
        let mut obj = if let Some(&i) = by_id.get(&marker.id).filter(|&&i| !claimed[i]) {
            claimed[i] = true;
            existing_items[i].clone()
        } else if let Some(&i) = by_pos
            .get(&marker.frame.get())
            .filter(|&&i| !claimed[i])
        {
            claimed[i] = true;
            existing_items[i].clone()
        } else {
            Map::new()
        };
        let type_index = marker_type_index(&project.marker_categories, marker);
        obj.insert("pos".into(), json!(marker.frame.get()));
        obj.insert("comment".into(), json!(marker.text));
        obj.insert("type".into(), json!(type_index));
        obj.insert(
            "duration".into(),
            json!(marker.duration.map(|d| d.get()).unwrap_or(0)),
        );
        let natural = format!("marker-{}", marker.frame.get());
        if marker.id == natural && !obj.contains_key("widevideo:id") {
            // Natural id: no extra key needed.
        } else {
            obj.insert("widevideo:id".into(), json!(marker.id));
        }
        desired.push(obj);
    }
    report.markers_synced = project.markers.len();
    let desired_value = Value::Array(desired.into_iter().map(Value::Object).collect());
    let unchanged = match (existing_raw.as_deref(), existing_parsed.as_ref()) {
        (None, _) => project.markers.is_empty(),
        (Some(_), Some(parsed)) => *parsed == desired_value,
        // Unparseable existing property: leave it untouched unless the model
        // actually has markers to write.
        (Some(_), None) => project.markers.is_empty(),
    };
    if !unchanged {
        seq.set_property(
            GUIDES_PROPERTY,
            serde_json::to_string_pretty(&desired_value).unwrap_or_else(|_| "[]".into()),
        );
    }
}

fn project_duration(project: &Project) -> Frame {
    let mut end = Frame::ZERO;
    for track in &project.sequence.tracks {
        for clip in &track.clips {
            let c_end = clip.end();
            if c_end > end {
                end = c_end;
            }
        }
    }
    end
}

fn sync_profile(root: &mut XmlElement, profile: &widevideo_core::Profile) {
    let existing = root
        .children
        .iter()
        .position(|n| matches!(n, XmlNode::Element(e) if e.name == "profile"));
    if existing.is_none() {
        root.children.insert(0, XmlNode::Element(XmlElement::new("profile")));
    }
    let Some(XmlNode::Element(el)) = root
        .children
        .iter_mut()
        .find(|n| matches!(n, XmlNode::Element(e) if e.name == "profile"))
    else {
        return;
    };
    el.set_attr("width", profile.width.to_string());
    el.set_attr("height", profile.height.to_string());
    el.set_attr("frame_rate_num", profile.frame_rate.num.to_string());
    el.set_attr("frame_rate_den", profile.frame_rate.den.to_string());
    el.set_attr("progressive", if profile.progressive { "1" } else { "0" });
    el.set_attr("sample_aspect_num", profile.sample_aspect_num.to_string());
    el.set_attr("sample_aspect_den", profile.sample_aspect_den.to_string());
    el.set_attr("display_aspect_num", profile.display_aspect_num.to_string());
    el.set_attr("display_aspect_den", profile.display_aspect_den.to_string());
    el.set_attr("colorspace", profile.colorspace.to_string());
    match &profile.description {
        Some(description) => el.set_attr("description", description.clone()),
        None => {
            el.remove_attr("description");
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_track_contents(
    root: &mut XmlElement,
    tl: &crate::import::TrackLayout,
    track: &Track,
    default_name: &str,
    rate: FrameRate,
    entry_pool: &HashMap<String, (String, XmlElement)>,
    source_producer: &HashMap<String, String>,
    timewarp_producer: &HashMap<String, String>,
    next_kdenlive_id: &mut i64,
    next_filter: &mut u64,
    report: &mut SyncReport,
    mix: TrackMix,
) -> Result<(), ProjectError> {
    // Disabled state: Kdenlive encodes mute/hide as `hide="3"` (both streams
    // hidden) on the track tractor and its playlists, and removes the
    // property when the track is enabled again. Locked is
    // `kdenlive:locked_track="1"`; both are written only when non-default so
    // a no-op sync does not add properties to documents that lack them.
    let disabled = track.muted || track.hidden;
    let has_tractor = root_el(root, "tractor", &tl.mlt_tractor).is_some();

    let playlist_id = tl.primary_playlist.clone();
    let playlist = root_el_mut(root, "playlist", &playlist_id)
        .ok_or_else(|| ProjectError::Bridge(format!("playlist {playlist_id} is missing")))?;
    // Set state properties before rebuilding entries so they stay ahead of
    // the entry/blank children (Kdenlive's property order).
    if disabled {
        playlist.set_property("hide", "3");
    } else {
        playlist.remove_property("hide");
    }
    if !has_tractor {
        if track.locked {
            playlist.set_property("kdenlive:locked_track", "1");
        } else {
            playlist.remove_property("kdenlive:locked_track");
        }
    }

    let mut kept: Vec<XmlNode> = Vec::new();
    let mut old_entries: Vec<XmlElement> = Vec::new();
    for node in playlist.children.drain(..) {
        match &node {
            XmlNode::Element(el) if el.name == "blank" => {}
            XmlNode::Element(el) if el.name == "entry" => old_entries.push(el.clone()),
            _ => kept.push(node),
        }
    }
    let old_entry_count = old_entries.len();

    let mut clips: Vec<&Clip> = track.clips.iter().collect();
    clips.sort_by_key(|c| c.start);

    let mut children = kept;
    let mut reused_here = 0usize;
    let mut position = Frame::ZERO;
    for clip in clips {
        if clip.start > position {
            let mut blank = XmlElement::new("blank");
            blank.set_attr("length", rate.frame_to_mlt_clock(clip.start - position));
            children.push(XmlNode::Element(blank));
        }
        let existing_entry = entry_pool.get(&clip.id).cloned().map(|(origin, entry)| {
            if origin == tl.model_id {
                reused_here += 1;
            }
            entry
        });
        let producer = clip_producer(clip, source_producer, timewarp_producer)?;
        let mut entry = match existing_entry {
            Some(entry) => {
                report.clips_updated += 1;
                entry
            }
            None => {
                report.clips_added += 1;
                let mut entry = XmlElement::new("entry");
                entry.set_property("kdenlive:id", next_kdenlive_id.to_string());
                *next_kdenlive_id += 1;
                entry
            }
        };
        entry.set_attr("producer", producer);
        entry.set_attr("in", rate.frame_to_mlt_clock(clip.source_in));
        entry.set_attr(
            "out",
            rate.frame_to_mlt_clock(clip.source_in + clip.duration - Frame(1)),
        );
        match clip.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(label) => entry.set_property(WIDEVIDEO_LABEL_PROPERTY, label),
            None => {
                entry.remove_property(WIDEVIDEO_LABEL_PROPERTY);
            }
        }
        // Clip effect filters live as children of the entry; their keyframes
        // and ranges are in producer time, offset by the clip's source in.
        sync_effects(
            &mut entry,
            &clip.effects,
            clip.source_in,
            rate,
            next_filter,
            report,
        );
        children.push(XmlNode::Element(entry));
        position = clip.end();
    }
    report.clips_removed += old_entry_count - reused_here;
    playlist.children = children;

    let tractor_id = tl.mlt_tractor.clone();
    if let Some(tractor) = root_el_mut(root, "tractor", &tractor_id) {
        let current_height = tractor
            .property("kdenlive:trackheight")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(67);
        if current_height != track.height {
            tractor.set_property("kdenlive:trackheight", track.height.to_string());
        }
        let has_name_prop = tractor.property("kdenlive:trackname").is_some();
        let existing_name = tractor.property("kdenlive:trackname").map(str::to_string);
        if existing_name.as_deref() != Some(track.name.as_str())
            && (has_name_prop || track.name != default_name)
        {
            tractor.set_property("kdenlive:trackname", track.name.clone());
        }
        if disabled {
            tractor.set_property("hide", "3");
        } else {
            tractor.remove_property("hide");
        }
        if track.locked {
            tractor.set_property("kdenlive:locked_track", "1");
        } else {
            tractor.remove_property("kdenlive:locked_track");
        }
        set_track_out(tractor, position, rate);
        // Track effect filters live on the track tractor, in timeline time.
        sync_effects(
            tractor,
            &track.effects,
            Frame::ZERO,
            rate,
            next_filter,
            report,
        );
        // Kdenlive's audio mixer drives the internal volume/panner filters.
        sync_track_mix(tractor, track.kind, mix, next_filter);
    }
    // TrackModel::setProperty copies `hide` to every playlist of the track.
    for pid in &tl.playlists {
        if pid == &playlist_id {
            continue;
        }
        if let Some(playlist) = root_el_mut(root, "playlist", pid) {
            if disabled {
                playlist.set_property("hide", "3");
            } else {
                playlist.remove_property("hide");
            }
            if !has_tractor {
                if track.locked {
                    playlist.set_property("kdenlive:locked_track", "1");
                } else {
                    playlist.remove_property("kdenlive:locked_track");
                }
            }
        }
    }
    Ok(())
}

/// Format a mixer value the way Kdenlive writes it into MLT properties: a
/// plain decimal without trailing zeros (`0.5`, `-6`, `1`).
fn format_mix_number(value: f64) -> String {
    let rounded = (value * 10000.0).round() / 10000.0;
    let mut text = format!("{rounded:.4}");
    while text.contains('.') && text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" {
        text = "0".into();
    }
    text
}

/// Apply the model's audio mixer state to Kdenlive's internal `volume` and
/// `panner` filters on an audio track tractor. Untouched defaults leave the
/// document byte-identical: the default 0 dB fader removes `level` and
/// disables the volume filter, and the centred panner writes `start="0.5"`
/// and disables the panner filter. Missing filters are created only when the
/// corresponding value is non-default.
fn sync_track_mix(
    tractor: &mut XmlElement,
    kind: TrackKind,
    mix: TrackMix,
    next_filter: &mut u64,
) {
    if kind != TrackKind::Audio {
        return;
    }
    let mut volume_idx = None;
    let mut panner_idx = None;
    for (idx, node) in tractor.children.iter().enumerate() {
        let XmlNode::Element(el) = node else { continue };
        if el.name != "filter" || el.property("internal_added") != Some("237") {
            continue;
        }
        match el.property("mlt_service") {
            Some("volume") if volume_idx.is_none() => volume_idx = Some(idx),
            Some("panner") if panner_idx.is_none() => panner_idx = Some(idx),
            _ => {}
        }
    }

    if let Some(idx) = volume_idx {
        if let XmlNode::Element(el) = &mut tractor.children[idx] {
            if mix.gain_db == 0.0 {
                el.remove_property("level");
                if el
                    .property("disable")
                    .is_some_and(|v| matches!(v.trim(), "" | "0"))
                {
                    el.set_property("disable", "1");
                }
            } else {
                let level = format_mix_number(mix.gain_db);
                if el.property("level") != Some(level.as_str()) {
                    el.set_property("level", level);
                }
                if el.property("disable") != Some("0") {
                    el.set_property("disable", "0");
                }
            }
        }
    } else if mix.gain_db != 0.0 {
        let mut el = XmlElement::new("filter");
        el.set_attr("id", format!("filter{}", *next_filter));
        *next_filter += 1;
        el.set_property("window", "75");
        el.set_property("max_gain", "20dB");
        el.set_property("mlt_service", "volume");
        el.set_property("internal_added", "237");
        el.set_property("level", format_mix_number(mix.gain_db));
        el.set_property("disable", "0");
        tractor.children.push(XmlNode::Element(el));
    }

    if let Some(idx) = panner_idx {
        if let XmlNode::Element(el) = &mut tractor.children[idx] {
            if mix.pan == 0.0 {
                if el.property("start").is_some() && el.property("start") != Some("0.5") {
                    el.set_property("start", "0.5");
                }
                if el
                    .property("disable")
                    .is_some_and(|v| matches!(v.trim(), "" | "0"))
                {
                    el.set_property("disable", "1");
                }
            } else {
                let start = format_mix_number(0.5 + mix.pan * 0.5);
                if el.property("start") != Some(start.as_str()) {
                    el.set_property("start", start);
                }
                if el.property("disable") != Some("0") {
                    el.set_property("disable", "0");
                }
            }
        }
    } else if mix.pan != 0.0 {
        let mut el = XmlElement::new("filter");
        el.set_attr("id", format!("filter{}", *next_filter));
        *next_filter += 1;
        el.set_property("channel", "-1");
        el.set_property("mlt_service", "panner");
        el.set_property("internal_added", "237");
        el.set_property("start", format_mix_number(0.5 + mix.pan * 0.5));
        el.set_property("disable", "0");
        tractor.children.push(XmlNode::Element(el));
    }
}

/// Reconcile the model's timeline transitions with the non-internal
/// `<transition>` children of the sequence tractor.
///
/// Existing nodes are updated in place (preserving their position in the
/// document, so a no-op sync stays identical); nodes whose model transition
/// disappeared are removed; new ones are appended after the last existing
/// transition. Kdenlive's internal transitions are never touched.
fn sync_transitions(
    seq: &mut XmlElement,
    project: &Project,
    black_count: usize,
    next_transition: &mut u64,
    report: &mut SyncReport,
) {
    let track_index = |track_id: &str| -> Option<usize> {
        project
            .sequence
            .tracks
            .iter()
            .position(|t| t.id == track_id)
            .map(|position| black_count + position)
    };
    let a_index = |transition: &Transition| -> usize {
        transition
            .from_track
            .as_deref()
            .and_then(track_index)
            .unwrap_or(0)
    };

    let mut matched: HashSet<String> = HashSet::new();
    let mut to_remove: Vec<usize> = Vec::new();
    for (idx, node) in seq.children.iter_mut().enumerate() {
        let XmlNode::Element(el) = node else { continue };
        if el.name != "transition" || is_internal_transition(el) {
            continue;
        }
        let model_id = el
            .property(WIDEVIDEO_ID_PROPERTY)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| el.attr("id").map(str::to_string));
        let model_transition = model_id.as_deref().and_then(|id| {
            project
                .sequence
                .transitions
                .iter()
                .find(|t| t.id == id && !matched.contains(&t.id))
        });
        let Some(transition) = model_transition else {
            to_remove.push(idx);
            continue;
        };
        matched.insert(transition.id.clone());
        let Some(b_index) = track_index(&transition.to_track) else {
            to_remove.push(idx);
            continue;
        };
        apply_transition(el, transition, a_index(transition), b_index);
    }
    for idx in to_remove.into_iter().rev() {
        seq.children.remove(idx);
        report
            .warnings
            .push("removed a transition node that is no longer in the model".into());
    }

    // New transitions: assign an XML id and write the model id when it differs.
    for transition in &project.sequence.transitions {
        if matched.contains(&transition.id) {
            continue;
        }
        let Some(b_index) = track_index(&transition.to_track) else {
            continue;
        };
        let xml_id = format!("transition{}", *next_transition);
        *next_transition += 1;
        let mut el = XmlElement::new("transition");
        el.set_attr("id", xml_id.clone());
        apply_transition(&mut el, transition, a_index(transition), b_index);
        if transition.id != xml_id {
            el.set_property(WIDEVIDEO_ID_PROPERTY, transition.id.clone());
        }
        let at = seq
            .children
            .iter()
            .rposition(|n| matches!(n, XmlNode::Element(e) if e.name == "transition"))
            .or_else(|| {
                seq.children
                    .iter()
                    .rposition(|n| matches!(n, XmlNode::Element(e) if e.name == "track"))
            })
            .map(|p| p + 1)
            .unwrap_or(seq.children.len());
        seq.children.insert(at, XmlNode::Element(el));
    }

    report.transitions_synced = project.sequence.transitions.len();
}

fn apply_transition(el: &mut XmlElement, transition: &Transition, a_track: usize, b_track: usize) {
    el.set_property("a_track", a_track.to_string());
    el.set_property("b_track", b_track.to_string());
    el.set_property("mlt_service", transition.service.clone());
    if transition.disabled {
        el.set_property("disable", "1");
    } else {
        el.remove_property("disable");
    }
    // Parameters not in the model any more are dropped; parameters that
    // remain are updated in place.
    let stale: Vec<String> = el
        .children_named("property")
        .filter_map(|prop| prop.attr("name").map(str::to_string))
        .filter(|name| {
            !MANAGED_TRANSITION_PROPERTIES.contains(&name.as_str())
                && !transition.params.contains_key(name)
        })
        .collect();
    for name in stale {
        el.remove_property(&name);
    }
    for (name, value) in &transition.params {
        el.set_property(name, param_value_text(value));
    }
}

fn param_value_text(value: &ParamValue) -> String {
    match value {
        ParamValue::Text(text) => text.clone(),
        ParamValue::Number(number) => crate::import::canonical_number_text(*number),
        ParamValue::Bool(flag) => {
            if *flag {
                "1".into()
            } else {
                "0".into()
            }
        }
    }
}

/// Reconcile the model's effects with the user `<filter>` children of `parent`
/// (a clip `<entry>` or a track `<tractor>`).
///
/// Existing user filters are matched by their `widevideo:id` property, then by
/// their XML `id`; matched filters are updated in place, filters no longer in
/// the model are removed, and new ones are appended with the next document-wide
/// `filter{n}` id. Internal filters and non-user filters are never touched.
fn sync_effects(
    parent: &mut XmlElement,
    effects: &[Effect],
    base_frame: Frame,
    rate: FrameRate,
    next_filter: &mut u64,
    report: &mut SyncReport,
) {
    let mut matched: HashSet<String> = HashSet::new();
    let mut to_remove: Vec<usize> = Vec::new();
    for (idx, node) in parent.children.iter_mut().enumerate() {
        let XmlNode::Element(el) = node else { continue };
        if el.name != "filter" {
            continue;
        }
        let managed = is_user_filter(el)
            || el
                .property(WIDEVIDEO_ID_PROPERTY)
                .is_some_and(|v| !v.trim().is_empty());
        if !managed {
            continue;
        }
        let model_id = el
            .property(WIDEVIDEO_ID_PROPERTY)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| el.attr("id").map(str::to_string));
        let effect = model_id.as_deref().and_then(|id| {
            effects
                .iter()
                .find(|e| e.id == id && !matched.contains(&e.id))
        });
        let Some(effect) = effect else {
            to_remove.push(idx);
            continue;
        };
        matched.insert(effect.id.clone());
        apply_effect(el, effect, base_frame, rate);
    }
    for idx in to_remove.into_iter().rev() {
        parent.children.remove(idx);
        report
            .warnings
            .push("removed an effect filter that is no longer in the model".into());
    }
    for effect in effects {
        if matched.contains(&effect.id) {
            continue;
        }
        let xml_id = format!("filter{}", *next_filter);
        *next_filter += 1;
        let mut el = XmlElement::new("filter");
        el.set_attr("id", xml_id.clone());
        apply_effect(&mut el, effect, base_frame, rate);
        if effect.id != xml_id {
            el.set_property(WIDEVIDEO_ID_PROPERTY, effect.id.clone());
        }
        parent.children.push(XmlNode::Element(el));
    }
    report.effects_synced += effects.len();
}

fn apply_effect(el: &mut XmlElement, effect: &Effect, base_frame: Frame, rate: FrameRate) {
    // `kdenlive_id` is the asset id the model calls `service`; `mlt_service`
    // stays paired with it (kept as-is when the service is unchanged so a
    // filter whose two ids differed still round-trips).
    let same_service = el.property("kdenlive_id") == Some(effect.service.as_str());
    if !same_service {
        el.set_property("kdenlive_id", effect.service.clone());
        el.set_property("mlt_service", effect.service.clone());
    } else if el.property("mlt_service").is_none() {
        el.set_property("mlt_service", effect.service.clone());
    }

    let existing_disabled = el
        .property("disable")
        .map(|v| !matches!(v.trim(), "" | "0"))
        .unwrap_or(false);
    if existing_disabled != effect.disabled {
        if effect.disabled {
            el.set_property("disable", "1");
        } else {
            el.remove_property("disable");
        }
    }

    let existing_range = parse_filter_range(el, rate, base_frame);
    if existing_range != effect.in_range {
        match effect.in_range {
            Some(range) => {
                let start_abs = base_frame + range.start;
                let end_abs = start_abs + range.duration - Frame(1);
                if range.start == Frame::ZERO {
                    el.remove_attr("in");
                } else {
                    el.set_attr("in", rate.frame_to_mlt_clock(start_abs));
                }
                el.set_attr("out", rate.frame_to_mlt_clock(end_abs));
            }
            None => {
                el.remove_attr("in");
                el.remove_attr("out");
            }
        }
    }

    let kf_param = effect.keyframe_param.as_deref();
    // Parameters no longer in the model are dropped; Kdenlive's own metadata
    // properties are preserved untouched.
    let stale: Vec<String> = el
        .children_named("property")
        .filter_map(|prop| prop.attr("name").map(str::to_string))
        .filter(|name| {
            !is_effect_metadata_property(name)
                && Some(name.as_str()) != kf_param
                && !effect.params.contains_key(name)
        })
        .collect();
    for name in stale {
        el.remove_property(&name);
    }
    // Write the animated parameter before the other params so a filter built
    // from scratch (for example a split's right half) keeps its keyframed
    // parameter first, which is the one import types. Existing filters keep
    // their property order because set_property updates in place.
    if let Some(param) = kf_param {
        let existing = el.property(param).map(str::to_string);
        // Keep the document's existing time style (clock vs frame numbers).
        let use_clock = existing.as_deref().map_or(true, |text| text.contains(':'));
        let formatted = format_keyframe_string(&effect.keyframes, rate, base_frame, use_clock);
        if existing.as_deref() != Some(formatted.as_str()) {
            el.set_property(param, formatted);
        }
    }
    for (name, value) in &effect.params {
        if Some(name.as_str()) == kf_param {
            continue;
        }
        let text = param_value_text(value);
        if el.property(name) != Some(text.as_str()) {
            el.set_property(name, text);
        }
    }
}

/// Write canonical favorite/keyword properties on a producer/chain and report
/// whether the element changed. Cleared metadata removes the property.
fn apply_library_metadata_properties(el: &mut XmlElement, source: &Source) -> bool {
    let metadata = widevideo_core::source_metadata(source);
    let mut changed = false;
    if metadata.favorite {
        if el.property(WIDEVIDEO_FAVORITE_PROPERTY) != Some("1") {
            el.set_property(WIDEVIDEO_FAVORITE_PROPERTY, "1");
            changed = true;
        }
    } else if el.property(WIDEVIDEO_FAVORITE_PROPERTY).is_some() {
        el.remove_property(WIDEVIDEO_FAVORITE_PROPERTY);
        changed = true;
    }
    if metadata.keywords.is_empty() {
        if el.property(WIDEVIDEO_KEYWORDS_PROPERTY).is_some() {
            el.remove_property(WIDEVIDEO_KEYWORDS_PROPERTY);
            changed = true;
        }
    } else {
        let encoded = widevideo_core::encode_keywords(&metadata.keywords);
        if el.property(WIDEVIDEO_KEYWORDS_PROPERTY) != Some(encoded.as_str()) {
            el.set_property(WIDEVIDEO_KEYWORDS_PROPERTY, encoded);
            changed = true;
        }
    }
    // Import timestamp: carried in `Source.extra` so Date Added sorting survives
    // a save/reopen. Absent on older sources and removed when the extra is gone.
    match source.extra.get(WIDEVIDEO_ADDED_PROPERTY).map(|raw| raw.trim()) {
        Some(value) if !value.is_empty() => {
            if el.property(WIDEVIDEO_ADDED_PROPERTY) != Some(value) {
                el.set_property(WIDEVIDEO_ADDED_PROPERTY, value.to_string());
                changed = true;
            }
        }
        _ => {
            if el.property(WIDEVIDEO_ADDED_PROPERTY).is_some() {
                el.remove_property(WIDEVIDEO_ADDED_PROPERTY);
                changed = true;
            }
        }
    }
    changed
}

/// Reconcile bin sources added to or removed from the model since the document
/// was imported. Existing producers are only updated in place for title or
/// library metadata changes: a new source gets a fresh `<chain>`/`<producer>`
/// node plus a `main_bin` entry, and a removed source loses both.
fn sync_bin_sources(
    root: &mut XmlElement,
    project: &Project,
    previous: &[Source],
    rate: FrameRate,
    timeline_playlists: &HashSet<String>,
    source_producer: &mut HashMap<String, String>,
    report: &mut SyncReport,
) -> Result<(), ProjectError> {
    // Removed sources: drop their producer node and main_bin entry. Timeline
    // playlists still reference the producer at this point (tracks are synced
    // after the bin), so "still in use" is decided from the model, not the XML.
    for old in previous {
        if project.bin.iter().any(|s| s.id == old.id) {
            continue;
        }
        let Some(mlt_id) = old.extra.get(WIDEVIDEO_SOURCE_PROPERTY).cloned() else {
            continue;
        };
        let referenced = project
            .sequence
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .any(|c| c.source_id.as_deref() == Some(old.id.as_str()));
        if referenced {
            continue;
        }
        let is_media = root.children.iter().any(|n| {
            matches!(n, XmlNode::Element(e)
                if (e.name == "producer" || e.name == "chain")
                    && e.attr("id") == Some(mlt_id.as_str()))
        });
        if !is_media {
            source_producer.remove(&old.id);
            continue;
        }
        // Defensive: keep any producer that some other node still names.
        // Timeline playlists are excluded: they are rewritten from the model
        // right after this step and still hold entries for removed clips.
        let still_named = root.children.iter().any(|n| match n {
            XmlNode::Element(e) if e.name == "playlist" => {
                let id = e.attr("id").unwrap_or_default();
                id != "main_bin"
                    && !timeline_playlists.contains(id)
                    && e.children_named("entry")
                        .any(|en| en.attr("producer") == Some(mlt_id.as_str()))
            }
            XmlNode::Element(e) if e.name == "tractor" => e
                .children_named("track")
                .any(|tr| tr.attr("producer") == Some(mlt_id.as_str())),
            _ => false,
        });
        if still_named {
            continue;
        }
        remove_root_element(root, &mlt_id);
        if let Some(bin) = main_bin_mut(root) {
            bin.children.retain(|node| match node {
                XmlNode::Element(e) => {
                    !(e.name == "entry" && e.attr("producer") == Some(mlt_id.as_str()))
                }
                _ => true,
            });
        }
        source_producer.remove(&old.id);
        report.sources_removed += 1;
    }

    // Existing title sources whose authored fields changed: rewrite the
    // `xmldata` of the same producer so clip entries, ids and undo/redo keep
    // pointing at it. Untouched imported titles are left byte-for-byte alone.
    for source in &project.bin {
        let Some(old) = previous.iter().find(|p| p.id == source.id) else {
            continue;
        };
        if source.title == old.title {
            continue;
        }
        let Some(title) = &source.title else {
            continue;
        };
        if source.service != widevideo_core::MLT_TITLE_SERVICE {
            continue;
        }
        let Some(mlt_id) = source.extra.get(WIDEVIDEO_SOURCE_PROPERTY).cloned() else {
            continue;
        };
        let Some(producer) = root.children.iter_mut().find_map(|node| match node {
            XmlNode::Element(el)
                if el.name == "producer" && el.attr("id") == Some(mlt_id.as_str()) =>
            {
                Some(el)
            }
            _ => None,
        }) else {
            report.warnings.push(format!(
                "title source {} has no producer {mlt_id} to update",
                source.id
            ));
            continue;
        };
        let duration = producer
            .property("length")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .map(Frame)
            .or(source.length)
            .unwrap_or(Frame(125));
        let xmldata = crate::title::title_xmldata(
            title,
            project.profile.width,
            project.profile.height,
            duration.get(),
        );
        if producer.property_owned("xmldata").as_deref() != Some(xmldata.as_str()) {
            producer.set_property("xmldata", xmldata);
            report.sources_updated += 1;
        }
    }

    // Favorite/keyword metadata changes on existing bin sources are reconciled
    // on the same producer, so clip references and Kdenlive ids keep pointing
    // at it. Metadata equal to the imported state is skipped, keeping no-op
    // syncs byte-identical even for legacy/canonical property differences.
    for source in &project.bin {
        let Some(old) = previous.iter().find(|p| p.id == source.id) else {
            continue;
        };
        if widevideo_core::source_metadata(old) == widevideo_core::source_metadata(source)
            && old.extra.get(WIDEVIDEO_ADDED_PROPERTY) == source.extra.get(WIDEVIDEO_ADDED_PROPERTY)
        {
            continue;
        }
        let Some(mlt_id) = old.extra.get(WIDEVIDEO_SOURCE_PROPERTY).cloned() else {
            continue;
        };
        let Some(producer) = root.children.iter_mut().find_map(|node| match node {
            XmlNode::Element(el)
                if (el.name == "producer" || el.name == "chain")
                    && el.attr("id") == Some(mlt_id.as_str()) =>
            {
                Some(el)
            }
            _ => None,
        }) else {
            report.warnings.push(format!(
                "source {} has no producer {mlt_id} to update metadata",
                source.id
            ));
            continue;
        };
        if apply_library_metadata_properties(producer, source) {
            report.sources_updated += 1;
        }
    }

    let mut used_kdenlive: HashSet<u64> = HashSet::new();
    for node in &root.children {
        if let XmlNode::Element(e) = node {
            if e.name == "producer" || e.name == "chain" {
                if let Some(n) = e
                    .property("kdenlive:id")
                    .and_then(|v| v.trim().parse::<u64>().ok())
                {
                    used_kdenlive.insert(n);
                }
            }
        }
    }

    for source in &project.bin {
        if previous.iter().any(|p| p.id == source.id) {
            continue;
        }
        let is_title = source.is_title();
        if source.resource.trim().is_empty() && !is_title {
            report.warnings.push(format!(
                "source {} has no resource and was not written to the document",
                source.id
            ));
            continue;
        }
        // A caller may already have pinned an MLT id that exists in the doc.
        let pinned = source
            .extra
            .get(WIDEVIDEO_SOURCE_PROPERTY)
            .filter(|id| {
                root.children.iter().any(|n| {
                    matches!(n, XmlNode::Element(e) if e.attr("id") == Some(id.as_str()))
                })
            })
            .cloned();
        let mlt_id = match pinned {
            Some(id) => id,
            None => {
                let prefix = if source.service.starts_with("avformat") {
                    "chain"
                } else {
                    "producer"
                };
                let mut n = max_suffix(root, prefix) + 1;
                loop {
                    let candidate = format!("{prefix}{n}");
                    if root_index(root, "producer", &candidate).is_none()
                        && root_index(root, "chain", &candidate).is_none()
                    {
                        break candidate;
                    }
                    n += 1;
                }
            }
        };
        let is_avformat = source.service.starts_with("avformat");
        let mut el = XmlElement::new(if is_avformat { "chain" } else { "producer" });
        el.set_attr("id", &mlt_id);
        if let Some(length) = source.length.filter(|l| *l > Frame::ZERO) {
            el.set_attr("in", "00:00:00.000");
            el.set_attr("out", rate.frame_to_mlt_clock(length - Frame(1)));
            el.set_property("length", length.get().to_string());
            el.set_property("eof", "pause");
        }
        el.set_property("resource", source.resource.clone());
        el.set_property("mlt_service", source.service.clone());
        if let Some(title) = source.title.as_ref().filter(|_| is_title) {
            let duration = source.length.filter(|l| *l > Frame::ZERO).unwrap_or(Frame(125));
            let xmldata = crate::title::title_xmldata(
                title,
                project.profile.width,
                project.profile.height,
                duration.get(),
            );
            el.set_property("xmldata", xmldata);
            // Kdenlive clip type 2 = Text (native title clip).
            el.set_property("kdenlive:clip_type", "2");
        }
        if let Some(caption) = &source.caption {
            el.set_property("kdenlive:clipname", caption.clone());
        }
        apply_library_metadata_properties(&mut el, source);
        let numeric = match source
            .id
            .strip_prefix('s')
            .and_then(|rest| rest.parse::<u64>().ok())
        {
            Some(n) if n > 0 && !used_kdenlive.contains(&n) => n,
            _ => {
                let mut n = used_kdenlive.iter().copied().max().unwrap_or(1) + 1;
                while used_kdenlive.contains(&n) {
                    n += 1;
                }
                n
            }
        };
        used_kdenlive.insert(numeric);
        el.set_property("kdenlive:id", numeric.to_string());
        el.set_property(WIDEVIDEO_ID_PROPERTY, source.id.clone());
        insert_media_node(root, XmlNode::Element(el));

        if let Some(bin) = main_bin_mut(root) {
            let mut entry = XmlElement::new("entry");
            entry.set_attr("producer", &mlt_id);
            entry.set_attr("in", "00:00:00.000");
            if let Some(length) = source.length.filter(|l| *l > Frame::ZERO) {
                entry.set_attr("out", rate.frame_to_mlt_clock(length - Frame(1)));
            }
            bin.push_element(entry);
        } else {
            report.warnings.push(format!(
                "document has no main_bin playlist; new source {} was written without a bin entry",
                source.id
            ));
        }
        source_producer.insert(source.id.clone(), mlt_id);
        report.sources_added += 1;
    }
    Ok(())
}

/// Insert a media producer/chain node right after the last existing top-level
/// producer/chain so import order (document order of producers) matches the
/// model's bin order, which appends new sources at the end.
fn insert_media_node(root: &mut XmlElement, node: XmlNode) {
    let pos = root.children.iter().rposition(|n| match n {
        XmlNode::Element(e) => matches!(e.name.as_str(), "producer" | "chain"),
        _ => false,
    });
    match pos {
        Some(index) => root.children.insert(index + 1, node),
        None => {
            let first = root.children.iter().position(|n| match n {
                XmlNode::Element(e) => {
                    matches!(e.name.as_str(), "playlist" | "tractor" | "multitrack")
                }
                _ => false,
            });
            match first {
                Some(index) => root.children.insert(index, node),
                None => root.children.push(node),
            }
        }
    }
}

/// Largest numeric suffix of any `id` attribute in the document matching
/// `prefix` (filters are nested inside entries and tractors, so this walks the
/// whole tree rather than only root children).
fn max_id_suffix(el: &XmlElement, prefix: &str) -> u64 {
    let mut max = 0u64;
    if let Some(id) = el.attr("id") {
        if let Some(rest) = id.strip_prefix(prefix) {
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(n) = rest.parse::<u64>() {
                    max = max.max(n);
                }
            }
        }
    }
    for child in el.child_elements() {
        max = max.max(max_id_suffix(child, prefix));
    }
    max
}

fn set_track_out(tractor: &mut XmlElement, duration: Frame, rate: FrameRate) {
    if duration > Frame::ZERO {
        tractor.set_attr("out", rate.frame_to_mlt_clock(duration - Frame(1)));
    } else {
        tractor.remove_attr("out");
    }
}

fn clip_producer(
    clip: &Clip,
    source_producer: &HashMap<String, String>,
    timewarp_producer: &HashMap<String, String>,
) -> Result<String, ProjectError> {
    if let Some(tw) = timewarp_producer.get(&clip.id) {
        return Ok(tw.clone());
    }
    if let Some(sid) = &clip.source_id {
        return source_producer.get(sid).cloned().ok_or_else(|| {
            ProjectError::Bridge(format!(
                "clip {} references source {sid}, which has no MLT producer mapping",
                clip.id
            ))
        });
    }
    if let Some(resource) = &clip.resource {
        if let Some(mlt_id) = resource.strip_prefix("mlt:") {
            return Ok(mlt_id.to_string());
        }
        return Err(ProjectError::Bridge(format!(
            "clip {} uses resource '{resource}' directly; adding clips from un-binned resources is not supported yet (use a source_id from the project bin)",
            clip.id
        )));
    }
    Err(ProjectError::Bridge(format!(
        "clip {} has neither source_id nor resource",
        clip.id
    )))
}

fn root_child_by_id<'a>(root: &'a XmlElement, id: &str) -> Option<&'a XmlElement> {
    root.children.iter().find_map(|node| match node {
        XmlNode::Element(el) if el.attr("id") == Some(id) => Some(el),
        _ => None,
    })
}

fn root_child_by_id_mut<'a>(root: &'a mut XmlElement, id: &str) -> Option<&'a mut XmlElement> {
    root.children.iter_mut().find_map(|node| match node {
        XmlNode::Element(el) if el.attr("id") == Some(id) => Some(el),
        _ => None,
    })
}

fn allocate_media_id(root: &XmlElement, prefix: &str) -> String {
    let mut n = max_suffix(root, prefix) + 1;
    loop {
        let candidate = format!("{prefix}{n}");
        if root_index(root, "producer", &candidate).is_none()
            && root_index(root, "chain", &candidate).is_none()
        {
            return candidate;
        }
        n += 1;
    }
}

fn parse_timewarp_speed(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && (0.01..=20.0).contains(v))
}

/// Reconcile per-clip `timewarp` producers for clips running at a speed other
/// than 1x. Nodes written by wide.video carry `widevideo:timewarp=<clip id>` so
/// they are updated in place, and are removed once the clip returns to 1x or
/// disappears. A matching untagged timewarp node from an imported Kdenlive
/// document is adopted instead of duplicated. Unknown timewarp nodes are never
/// touched. Returns the clip id -> producer id map used by `clip_producer`.
fn sync_timewarp_producers(
    root: &mut XmlElement,
    project: &Project,
    rate: FrameRate,
    source_producer: &HashMap<String, String>,
    report: &mut SyncReport,
) -> Result<HashMap<String, String>, ProjectError> {
    let mut desired: Vec<(String, String, f64)> = Vec::new();
    for track in &project.sequence.tracks {
        for clip in &track.clips {
            if (clip.speed - 1.0).abs() < 1e-9 {
                continue;
            }
            let Some(source_id) = &clip.source_id else { continue };
            let Some(source) = project.bin.iter().find(|s| &s.id == source_id) else { continue };
            if !source_producer.contains_key(source_id)
                || source.is_title()
                || source.resource.trim().is_empty()
            {
                report.warnings.push(format!(
                    "clip {} runs at speed {} but source {} cannot be wrapped in a timewarp producer",
                    clip.id, clip.speed, source_id
                ));
                continue;
            }
            desired.push((clip.id.clone(), source_id.clone(), clip.speed));
        }
    }

    let mut owned: HashMap<String, String> = HashMap::new();
    for node in &root.children {
        let XmlNode::Element(el) = node else { continue };
        if (el.name != "producer" && el.name != "chain")
            || el.property("mlt_service").map(str::trim) != Some("timewarp")
        {
            continue;
        }
        if let (Some(clip_id), Some(mlt_id)) =
            (el.property(WIDEVIDEO_TIMEWARP_PROPERTY), el.attr("id"))
        {
            owned.insert(clip_id.to_string(), mlt_id.to_string());
        }
    }
    let wanted_clips: HashSet<&str> = desired.iter().map(|(c, _, _)| c.as_str()).collect();
    let obsolete: HashSet<String> = owned
        .iter()
        .filter(|(clip_id, _)| !wanted_clips.contains(clip_id.as_str()))
        .map(|(_, mlt_id)| mlt_id.clone())
        .collect();
    if !obsolete.is_empty() {
        root.children.retain(|node| match node {
            XmlNode::Element(el) => {
                el.name == "tractor" || !obsolete.contains(el.attr("id").unwrap_or(""))
            }
            _ => true,
        });
        owned.retain(|_, mlt_id| !obsolete.contains(mlt_id));
    }

    let mut claimed: HashSet<String> = owned.values().cloned().collect();
    let mut result: HashMap<String, String> = HashMap::new();
    for (clip_id, source_id, speed) in desired {
        let Some(source) = project.bin.iter().find(|s| s.id == source_id) else { continue };
        let Some(source_mlt) = source_producer.get(&source_id) else { continue };
        let kdenlive_id = root_child_by_id(root, source_mlt)
            .and_then(|el| el.property("kdenlive:id").map(str::to_string));
        let length = source
            .length
            .filter(|l| *l > Frame::ZERO)
            .map(|l| Frame(((l.get() as f64) / speed).round().max(1.0) as i64));
        let resource = source.resource.clone();
        let speed_text = format!("{speed}");
        let composed = format!("{speed_text}:{resource}");

        let mut target_id = owned.get(&clip_id).cloned();
        if target_id.is_none() {
            // Adopt an untagged Kdenlive timewarp producer matching this clip:
            // prefer one that already names the exact wrapped producer, then
            // one matching resource and speed.
            let mut fallback: Option<String> = None;
            for node in &root.children {
                let XmlNode::Element(el) = node else { continue };
                if (el.name != "producer" && el.name != "chain")
                    || el.property("mlt_service").map(str::trim) != Some("timewarp")
                    || el.property(WIDEVIDEO_TIMEWARP_PROPERTY).is_some()
                {
                    continue;
                }
                let Some(mlt_id) = el.attr("id") else { continue };
                if claimed.contains(mlt_id) {
                    continue;
                }
                let same_speed = el
                    .property("warp_speed")
                    .and_then(parse_timewarp_speed)
                    .is_some_and(|s| (s - speed).abs() < 1e-9);
                if !same_speed {
                    continue;
                }
                if el.property(WIDEVIDEO_TIMEWARP_SOURCE_PROPERTY) == Some(source_mlt.as_str()) {
                    target_id = Some(mlt_id.to_string());
                    break;
                }
                let same_resource = el
                    .property("warp_resource")
                    .is_some_and(|r| r == resource || r.eq_ignore_ascii_case(&resource));
                if same_resource && fallback.is_none() {
                    fallback = Some(mlt_id.to_string());
                }
            }
            if target_id.is_none() {
                target_id = fallback;
            }
        }

        let mlt_id = match target_id {
            Some(id) => {
                let el = root_child_by_id_mut(root, &id).ok_or_else(|| {
                    ProjectError::Bridge(format!(
                        "timewarp producer {id} disappeared during sync"
                    ))
                })?;
                if el.property("resource") != Some(composed.as_str()) {
                    el.set_property("resource", composed);
                }
                if el.property("mlt_service").map(str::trim) != Some("timewarp") {
                    el.set_property("mlt_service", "timewarp");
                }
                if el.property("warp_speed") != Some(speed_text.as_str()) {
                    el.set_property("warp_speed", speed_text);
                }
                if el.property("warp_resource") != Some(resource.as_str()) {
                    el.set_property("warp_resource", resource);
                }
                if el.property("warp_pitch").is_none() {
                    el.set_property("warp_pitch", "0");
                }
                if el.property("eof").is_none() {
                    el.set_property("eof", "pause");
                }
                if let Some(len) = length {
                    let len_text = len.get().to_string();
                    if el.property("length") != Some(len_text.as_str()) {
                        el.set_property("length", len_text);
                    }
                    if el.attr("in") != Some("00:00:00.000") {
                        el.set_attr("in", "00:00:00.000");
                    }
                    let out = rate.frame_to_mlt_clock(len - Frame(1));
                    if el.attr("out") != Some(out.as_str()) {
                        el.set_attr("out", out);
                    }
                }
                if let Some(kid) = kdenlive_id {
                    if el.property("kdenlive:id") != Some(kid.as_str()) {
                        el.set_property("kdenlive:id", kid);
                    }
                }
                if el.property(WIDEVIDEO_TIMEWARP_PROPERTY) != Some(clip_id.as_str()) {
                    el.set_property(WIDEVIDEO_TIMEWARP_PROPERTY, clip_id.clone());
                }
                if el.property(WIDEVIDEO_TIMEWARP_SOURCE_PROPERTY) != Some(source_mlt.as_str()) {
                    el.set_property(WIDEVIDEO_TIMEWARP_SOURCE_PROPERTY, source_mlt.clone());
                }
                id
            }
            None => {
                let id = allocate_media_id(root, "producer");
                let mut el = XmlElement::new("producer");
                el.set_attr("id", &id);
                if let Some(len) = length {
                    el.set_attr("in", "00:00:00.000");
                    el.set_attr("out", rate.frame_to_mlt_clock(len - Frame(1)));
                    el.set_property("length", len.get().to_string());
                }
                el.set_property("eof", "pause");
                el.set_property("resource", composed);
                el.set_property("mlt_service", "timewarp");
                el.set_property("warp_speed", speed_text);
                el.set_property("warp_resource", resource);
                el.set_property("warp_pitch", "0");
                if let Some(kid) = kdenlive_id {
                    el.set_property("kdenlive:id", kid);
                }
                el.set_property(WIDEVIDEO_TIMEWARP_PROPERTY, clip_id.clone());
                el.set_property(WIDEVIDEO_TIMEWARP_SOURCE_PROPERTY, source_mlt.clone());
                insert_media_node(root, XmlNode::Element(el));
                id
            }
        };
        claimed.insert(mlt_id.clone());
        result.insert(clip_id, mlt_id);
    }
    Ok(result)
}

/// Create an empty Kdenlive track (tractor + two playlists) just before the
/// sequence tractor. Returns `(tractor id, playlist a id, playlist b id)`.
fn create_track(
    root: &mut XmlElement,
    seq_id: &str,
    track: &Track,
    default_name: &str,
    next_tractor: &mut u64,
    next_playlist: &mut u64,
) -> Result<(String, String, String), ProjectError> {
    let tractor_id = format!("tractor{}", *next_tractor);
    *next_tractor += 1;
    let pl_a_id = format!("playlist{}", *next_playlist);
    *next_playlist += 1;
    let pl_b_id = format!("playlist{}", *next_playlist);
    *next_playlist += 1;
    let audio = track.kind == TrackKind::Audio;

    let mut pl_a = XmlElement::new("playlist");
    pl_a.set_attr("id", &pl_a_id);
    let mut pl_b = XmlElement::new("playlist");
    pl_b.set_attr("id", &pl_b_id);
    if audio {
        pl_a.set_property("kdenlive:audio_track", "1");
        pl_b.set_property("kdenlive:audio_track", "1");
    }

    let mut tractor = XmlElement::new("tractor");
    tractor.set_attr("id", &tractor_id);
    tractor.set_attr("in", "00:00:00.000");
    if audio {
        tractor.set_property("kdenlive:audio_track", "1");
    }
    tractor.set_property("kdenlive:trackheight", track.height.to_string());
    tractor.set_property("kdenlive:timeline_active", "1");
    tractor.set_property("kdenlive:collapsed", "0");
    tractor.set_property("kdenlive:thumbs_format", "");
    tractor.set_property("kdenlive:audio_rec", "");
    if track.name != default_name {
        tractor.set_property("kdenlive:trackname", track.name.clone());
    }
    let hide = if audio { "video" } else { "audio" };
    let mut tr_a = XmlElement::new("track");
    tr_a.set_attr("hide", hide);
    tr_a.set_attr("producer", &pl_a_id);
    let mut tr_b = XmlElement::new("track");
    tr_b.set_attr("hide", hide);
    tr_b.set_attr("producer", &pl_b_id);
    tractor.push_element(tr_a);
    tractor.push_element(tr_b);

    let seq_index = root_index(root, "tractor", seq_id)
        .ok_or_else(|| ProjectError::Bridge(format!("timeline tractor {seq_id} is missing")))?;
    root.children.insert(seq_index, XmlNode::Element(pl_a));
    root.children.insert(seq_index + 1, XmlNode::Element(pl_b));
    root.children.insert(seq_index + 2, XmlNode::Element(tractor));
    Ok((tractor_id, pl_a_id, pl_b_id))
}

/// Rewrites the sequence tractor's `<track>` children in model order (black
/// tracks first), renumbers `a_track`/`b_track` on all transitions and appends
/// internal `mix`/`qtblend` transitions for newly created tracks.
#[allow(clippy::too_many_arguments)]
fn rebuild_track_refs(
    seq: &mut XmlElement,
    old_ref_producers: &[String],
    old_ref_elements: &HashMap<String, XmlElement>,
    black_producers: &[String],
    model_tractors: &[String],
    model_is_new: &[bool],
    model_kinds: &[TrackKind],
    next_transition: &mut u64,
    report: &mut SyncReport,
) {
    let has_internal = seq
        .children_named("transition")
        .any(is_internal_transition);

    let mut new_order: Vec<String> = Vec::with_capacity(black_producers.len() + model_tractors.len());
    new_order.extend(black_producers.iter().cloned());
    new_order.extend(model_tractors.iter().cloned());

    // Replace the track elements at the position of the first existing one.
    let first_track_pos = seq
        .children
        .iter()
        .position(|n| matches!(n, XmlNode::Element(e) if e.name == "track"));
    let insert_at = match first_track_pos {
        Some(pos) => seq.children[..pos]
            .iter()
            .filter(|n| !matches!(n, XmlNode::Element(e) if e.name == "track"))
            .count(),
        None => seq.children.len(),
    };
    seq.children
        .retain(|n| !matches!(n, XmlNode::Element(e) if e.name == "track"));
    for (offset, producer) in new_order.iter().enumerate() {
        let mut el = old_ref_elements
            .get(producer)
            .cloned()
            .unwrap_or_else(|| {
                let mut e = XmlElement::new("track");
                e.set_attr("producer", producer);
                e
            });
        el.set_attr("producer", producer.clone());
        seq.children.insert(insert_at + offset, XmlNode::Element(el));
    }

    // Remap transition track indices; drop transitions whose track disappeared.
    let map_index = |old: usize| -> Option<usize> {
        let producer = old_ref_producers.get(old)?;
        new_order.iter().position(|p| p == producer)
    };
    let mut to_remove: Vec<usize> = Vec::new();
    for (idx, node) in seq.children.iter_mut().enumerate() {
        let XmlNode::Element(el) = node else { continue };
        if el.name != "transition" {
            continue;
        }
        let internal = is_internal_transition(el);
        let b_old = el.property("b_track").and_then(|v| v.trim().parse::<usize>().ok());
        let a_old = el.property("a_track").and_then(|v| v.trim().parse::<usize>().ok());
        let Some(b_old) = b_old else { continue };
        match map_index(b_old) {
            Some(b_new) => {
                el.set_property("b_track", b_new.to_string());
                if let Some(a_old) = a_old {
                    if let Some(a_new) = map_index(a_old) {
                        el.set_property("a_track", a_new.to_string());
                    }
                }
            }
            None => {
                to_remove.push(idx);
                if !internal {
                    report
                        .warnings
                        .push("dropped a transition that referenced a removed track".into());
                }
            }
        }
    }
    for idx in to_remove.into_iter().rev() {
        seq.children.remove(idx);
    }

    // Internal mix/qtblend transitions for newly created tracks.
    if has_internal {
        for (i, is_new) in model_is_new.iter().enumerate() {
            if !*is_new {
                continue;
            }
            let b_track = black_producers.len() + i;
            let transition = internal_transition(
                format!("transition{}", *next_transition),
                b_track,
                model_kinds[i],
            );
            *next_transition += 1;
            let at = seq
                .children
                .iter()
                .rposition(|n| matches!(n, XmlNode::Element(e) if e.name == "transition"))
                .map(|p| p + 1)
                .unwrap_or_else(|| {
                    seq.children
                        .iter()
                        .rposition(|n| matches!(n, XmlNode::Element(e) if e.name == "track"))
                        .map(|p| p + 1)
                        .unwrap_or(seq.children.len())
                });
            seq.children.insert(at, XmlNode::Element(transition));
        }
    }
}

fn internal_transition(id: String, b_track: usize, kind: TrackKind) -> XmlElement {
    let mut tr = XmlElement::new("transition");
    tr.set_attr("id", id);
    tr.set_property("a_track", "0");
    tr.set_property("b_track", b_track.to_string());
    match kind {
        TrackKind::Audio => {
            tr.set_property("mlt_service", "mix");
            tr.set_property("kdenlive_id", "mix");
            tr.set_property("internal_added", "237");
            tr.set_property("always_active", "1");
            tr.set_property("accepts_blanks", "1");
            tr.set_property("sum", "1");
        }
        TrackKind::Video => {
            tr.set_property("compositing", "0");
            tr.set_property("distort", "0");
            tr.set_property("rotate_center", "0");
            tr.set_property("mlt_service", "qtblend");
            tr.set_property("always_active", "1");
            tr.set_property("internal_added", "237");
        }
    }
    tr
}

/// Re-analyse the synced document and write `widevideo:id` where the id derived
/// from Kdenlive's fields differs from the model id, so ids survive reopening.
fn stabilize_ids(doc: &mut XmlDocument, project: &Project) -> Result<(), ProjectError> {
    let analysis = analyze_document(doc)?;
    let layout = analysis.layout;

    if layout.tracks.len() != project.sequence.tracks.len() {
        return Err(ProjectError::Bridge(format!(
            "internal sync error: document has {} timeline tracks after sync, model has {}",
            layout.tracks.len(),
            project.sequence.tracks.len()
        )));
    }

    let mut tractor_updates: Vec<(String, String)> = Vec::new();
    let mut clip_updates: Vec<(String, Vec<(usize, String)>)> = Vec::new();

    for (i, track) in project.sequence.tracks.iter().enumerate() {
        let tl = &layout.tracks[i];
        if tl.model_id != track.id {
            tractor_updates.push((tl.mlt_tractor.clone(), track.id.clone()));
        }

        let mut clip_layouts: Vec<&crate::import::ClipLayout> = layout
            .clips
            .values()
            .filter(|c| c.track_id == tl.model_id)
            .collect();
        clip_layouts.sort_by_key(|c| c.entry_index);
        let mut model_clips: Vec<&Clip> = track.clips.iter().collect();
        model_clips.sort_by_key(|c| c.start);
        if clip_layouts.len() != model_clips.len() {
            return Err(ProjectError::Bridge(format!(
                "internal sync error: track {} has {} playlist entries after sync, model has {} clips",
                track.id,
                clip_layouts.len(),
                model_clips.len()
            )));
        }
        let mut updates = Vec::new();
        for (k, model_clip) in model_clips.iter().enumerate() {
            if clip_layouts[k].clip_id != model_clip.id {
                updates.push((clip_layouts[k].entry_index, model_clip.id.clone()));
            }
        }
        if !updates.is_empty() {
            clip_updates.push((tl.primary_playlist.clone(), updates));
        }
    }

    for (tractor_id, model_id) in tractor_updates {
        if let Some(tractor) = root_el_mut(&mut doc.root, "tractor", &tractor_id) {
            tractor.set_property(WIDEVIDEO_ID_PROPERTY, model_id);
        }
    }
    for (playlist_id, updates) in clip_updates {
        if let Some(playlist) = root_el_mut(&mut doc.root, "playlist", &playlist_id) {
            let mut entries: Vec<&mut XmlElement> = playlist
                .children
                .iter_mut()
                .filter_map(|n| match n {
                    XmlNode::Element(e) if e.name == "entry" => Some(e),
                    _ => None,
                })
                .collect();
            for (entry_index, model_id) in updates {
                if let Some(entry) = entries.get_mut(entry_index) {
                    entry.set_property(WIDEVIDEO_ID_PROPERTY, model_id);
                }
            }
        }
    }

    if project.revision > 0 {
        if let Some(seq) = root_el_mut(&mut doc.root, "tractor", &layout.sequence_tractor) {
            seq.set_property(WIDEVIDEO_REVISION_PROPERTY, project.revision.to_string());
        }
    }
    Ok(())
}

/// Kdenlive writes `kdenlive:duration` either as an MLT clock
/// (`HH:MM:SS.mmm`, newer files) or as a timecode (`HH:MM:SS:FF`, older
/// files). Keep whichever format the document already uses.
fn format_duration_property(existing: &str, duration: Frame, rate: FrameRate) -> String {
    if existing.contains('.') {
        rate.frame_to_mlt_clock(duration)
    } else {
        timecode(duration, rate)
    }
}

fn timecode(frames: Frame, rate: FrameRate) -> String {
    let fps = rate.fps().round().max(1.0) as i64;
    let total = frames.get().max(0);
    let s = total / fps;
    let ff = total % fps;
    format!("{:02}:{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60, ff)
}

fn root_index(root: &XmlElement, name: &str, id: &str) -> Option<usize> {
    root.children.iter().position(|n| {
        matches!(n, XmlNode::Element(e) if e.name == name && e.attr("id") == Some(id))
    })
}

fn root_el<'a>(root: &'a XmlElement, name: &str, id: &str) -> Option<&'a XmlElement> {
    root.children.iter().find_map(|n| match n {
        XmlNode::Element(e) if e.name == name && e.attr("id") == Some(id) => Some(e),
        _ => None,
    })
}

fn root_el_mut<'a>(root: &'a mut XmlElement, name: &str, id: &str) -> Option<&'a mut XmlElement> {
    root.children.iter_mut().find_map(|n| match n {
        XmlNode::Element(e) if e.name == name && e.attr("id") == Some(id) => Some(e),
        _ => None,
    })
}

fn main_bin(root: &XmlElement) -> Option<&XmlElement> {
    root.children.iter().find_map(|n| match n {
        XmlNode::Element(e) if e.name == "playlist" && e.attr("id") == Some("main_bin") => Some(e),
        _ => None,
    })
}

fn main_bin_mut(root: &mut XmlElement) -> Option<&mut XmlElement> {
    root.children.iter_mut().find_map(|n| match n {
        XmlNode::Element(e) if e.name == "playlist" && e.attr("id") == Some("main_bin") => Some(e),
        _ => None,
    })
}

fn remove_root_element(root: &mut XmlElement, id: &str) {
    root.children
        .retain(|n| !matches!(n, XmlNode::Element(e) if e.attr("id") == Some(id)));
}

fn max_suffix(root: &XmlElement, prefix: &str) -> u64 {
    let mut max = 0u64;
    for node in &root.children {
        if let XmlNode::Element(el) = node {
            if let Some(id) = el.attr("id") {
                if let Some(rest) = id.strip_prefix(prefix) {
                    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                        if let Ok(n) = rest.parse::<u64>() {
                            max = max.max(n);
                        }
                    }
                }
            }
        }
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::import_kdenlive;
    use crate::xml::canonicalize;
    use widevideo_core::{Engine, Frame, Marker, Operation, Track, Transaction};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;

    fn corpus(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join(name)
    }

    const FIXTURES: [&str; 5] = [
        "av.kdenlive",
        "clip-ids.kdenlive",
        "missing-proxy.kdenlive",
        "test-keyframes.kdenlive",
        "test-nesting.kdenlive",
    ];

    fn sync_engine(xml: &str, engine: &Engine) -> (String, SyncReport) {
        let mut doc = XmlDocument::parse(xml).unwrap();
        let report = sync_kdenlive(&mut doc, engine.project()).unwrap();
        (doc.serialize(), report)
    }

    fn first_difference(a: &str, b: &str) -> String {
        let pos = a
            .char_indices()
            .zip(b.chars())
            .find(|((_, ca), cb)| ca != cb)
            .map(|((i, _), _)| i)
            .unwrap_or_else(|| a.len().min(b.len()));
        let start = pos.saturating_sub(80);
        format!(
            "at byte {pos}\n  before: ...{}\n  after:  ...{}",
            &a[start..(pos + 120).min(a.len())],
            &b[start..(pos + 120).min(b.len())]
        )
    }

    #[test]
    fn noop_sync_is_canonically_identical_for_all_fixtures() {
        for name in FIXTURES {
            let xml = fs::read_to_string(corpus(name)).unwrap();
            let imported = import_kdenlive(&xml).unwrap();
            let mut doc = XmlDocument::parse(&xml).unwrap();
            let report = sync_kdenlive(&mut doc, &imported.project).unwrap();
            let out = doc.serialize();
            let before = canonicalize(&xml).unwrap();
            let after = canonicalize(&out).unwrap();
            assert!(
                before == after,
                "{name} changed on a no-op sync ({report:?}):\n{}",
                first_difference(&before, &after)
            );
            assert_eq!(report.clips_added, 0, "{name}");
            assert_eq!(report.clips_removed, 0, "{name}");
            assert_eq!(report.tracks_added, 0, "{name}");
            assert_eq!(report.tracks_removed, 0, "{name}");
        }
    }

    #[test]
    fn track_mix_round_trips_through_internal_volume_and_panner_filters() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        assert!(imported.project.track_mix.is_empty(), "fixtures start at unity/centre");
        let mut engine = Engine::new(imported.project).unwrap();

        engine
            .apply(Transaction::new(
                "fader -6 dB",
                "test",
                vec![Operation::SetTrackMix {
                    track_id: "a1".into(),
                    gain_db: Some(-6.0),
                    pan: None,
                }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        assert!(out.contains("<property name=\"level\">-6</property>"), "{out}");
        let reimported = import_kdenlive(&out).unwrap();
        let mix = reimported
            .project
            .track_mix
            .get("a1")
            .copied()
            .expect("a1 mix imported");
        assert_eq!(mix.gain_db, -6.0);
        assert_eq!(mix.pan, 0.0);
        // The volume filter is enabled (disable 0) while the untouched centred
        // panner stays disabled.
        let doc = XmlDocument::parse(&out).unwrap();
        let tractor = doc
            .root
            .children_named("tractor")
            .find(|t| t.children_named("filter").any(|f| f.property("level") == Some("-6")))
            .expect("tractor carrying the level filter");
        let volume = tractor
            .children_named("filter")
            .find(|f| f.property("level") == Some("-6"))
            .unwrap();
        assert_eq!(volume.property("disable"), Some("0"));
        assert_eq!(volume.property("mlt_service"), Some("volume"));
        assert_eq!(volume.property("internal_added"), Some("237"));
        let panner = tractor
            .children_named("filter")
            .find(|f| f.property("mlt_service") == Some("panner"))
            .unwrap();
        assert_eq!(panner.property("disable"), Some("1"));
        assert_eq!(panner.property("start"), Some("0.5"));

        // Pan to -0.25 (start 0.375) while keeping the fader; re-import sees both.
        engine
            .apply(Transaction::new(
                "pan left",
                "test",
                vec![Operation::SetTrackMix {
                    track_id: "a1".into(),
                    gain_db: None,
                    pan: Some(-0.25),
                }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        assert!(out.contains("<property name=\"start\">0.375</property>"), "{out}");
        let reimported = import_kdenlive(&out).unwrap();
        let mix = reimported.project.track_mix.get("a1").copied().unwrap();
        assert_eq!(mix.gain_db, -6.0);
        assert_eq!(mix.pan, -0.25);

        // Newly created internal filters on a fresh audio track work too: an
        // added track has no volume/panner filters until a mix is set.
        engine
            .apply(Transaction::new(
                "add audio track",
                "test",
                vec![Operation::AddTrack {
                    track: Track {
                        id: "a3".into(),
                        kind: TrackKind::Audio,
                        name: "A3".into(),
                        muted: false,
                        hidden: false,
                        locked: false,
                        height: 67,
                        clips: Vec::new(),
                        effects: Vec::new(),
                    },
                }],
            ))
            .unwrap();
        engine
            .apply(Transaction::new(
                "a3 mix",
                "test",
                vec![Operation::SetTrackMix {
                    track_id: "a3".into(),
                    gain_db: Some(3.0),
                    pan: Some(0.5),
                }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        let reimported = import_kdenlive(&out).unwrap();
        let mix = reimported.project.track_mix.get("a3").copied().unwrap();
        assert_eq!(mix.gain_db, 3.0);
        assert_eq!(mix.pan, 0.5);

        // Resetting to unity/centre restores the canonical disabled filters and
        // leaves no mixer entry on re-import.
        engine
            .apply(Transaction::new(
                "reset a1",
                "test",
                vec![Operation::SetTrackMix {
                    track_id: "a1".into(),
                    gain_db: Some(0.0),
                    pan: Some(0.0),
                }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        let reimported = import_kdenlive(&out).unwrap();
        assert!(!reimported.project.track_mix.contains_key("a1"));
        let doc = XmlDocument::parse(&out).unwrap();
        assert!(!doc.serialize().contains("<property name=\"level\">-6</property>"));
    }

    #[test]
    fn clip_speed_uses_a_per_clip_timewarp_producer_and_round_trips() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        let v1_clip = engine.project().sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(v1_clip.speed, 1.0);
        assert_eq!(v1_clip.duration, Frame(500));
        let source_id = v1_clip.source_id.clone().expect("v1 clip has a bin source");

        engine
            .apply(Transaction::new(
                "double speed",
                "test",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: v1_clip.id.clone(),
                    speed: 2.0,
                }],
            ))
            .unwrap();
        let model_clip = engine.project().sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(model_clip.speed, 2.0);
        assert_eq!(model_clip.duration, Frame(250));

        let (out, _) = sync_engine(&xml, &engine);
        let doc = XmlDocument::parse(&out).unwrap();
        let timewarps: Vec<&XmlElement> = doc
            .root
            .child_elements()
            .filter(|el| {
                el.name == "producer" && el.property("mlt_service") == Some("timewarp")
            })
            .collect();
        assert_eq!(timewarps.len(), 1, "{out}");
        let tw = timewarps[0];
        let tw_id = tw.attr("id").unwrap().to_string();
        assert_eq!(tw.property("warp_speed"), Some("2"));
        assert_eq!(tw.property("warp_resource"), Some("<producer>"));
        assert_eq!(tw.property("resource"), Some("2:<producer>"));
        assert_eq!(tw.property("warp_pitch"), Some("0"));
        assert_eq!(tw.property(WIDEVIDEO_TIMEWARP_PROPERTY), Some(v1_clip.id.as_str()));
        assert_eq!(tw.property("length"), Some("7500"));
        assert_eq!(tw.property("kdenlive:id"), Some("2"));
        // The playlist entry points at the timewarp producer, in timewarp frames.
        let entry = doc
            .root
            .child_elements()
            .filter(|el| el.name == "playlist")
            .flat_map(|pl| pl.children_named("entry"))
            .find(|e| e.attr("producer") == Some(tw_id.as_str()))
            .expect("entry referencing the timewarp producer");
        assert_eq!(entry.attr("in"), Some("00:00:00.000"));
        assert_eq!(entry.attr("out"), Some("00:00:09.960"));

        // Re-import: the clip keeps its speed, duration and underlying source.
        let re = import_kdenlive(&out).unwrap();
        let re_clip = re.project.sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(re_clip.speed, 2.0);
        assert_eq!(re_clip.duration, Frame(250));
        let source_resource = engine
            .project()
            .bin
            .iter()
            .find(|s| s.id == source_id)
            .map(|s| s.resource.clone())
            .unwrap();
        let re_source = re
            .project
            .bin
            .iter()
            .find(|s| Some(&s.id) == re_clip.source_id.as_ref())
            .unwrap();
        assert_eq!(re_source.resource, source_resource);
        assert!(!re.project.bin.iter().any(|s| s.extra.values().any(|v| v == &tw_id)));
        // The timewarp producer is not imported as an extra bin source.
        assert_eq!(re.project.bin.len(), imported_bin_len(&xml));
        // A second sync of the re-imported project is byte-identical.
        let (out2, _) = sync_engine(&out, &Engine::new(re.project).unwrap());
        assert_eq!(out, out2);

        // Returning to 1x removes the owned timewarp producer and restores the
        // original source producer on the entry.
        engine
            .apply(Transaction::new(
                "normal speed",
                "test",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: v1_clip.id.clone(),
                    speed: 1.0,
                }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        assert!(!out.contains("name=\"mlt_service\">timewarp</property>"), "{out}");
        let re = import_kdenlive(&out).unwrap();
        let re_clip = re.project.sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(re_clip.speed, 1.0);
        assert_eq!(re_clip.duration, Frame(500));
        let re_source = re
            .project
            .bin
            .iter()
            .find(|s| Some(&s.id) == re_clip.source_id.as_ref())
            .unwrap();
        assert_eq!(re_source.resource, source_resource);
    }

    /// av.kdenlive with a brightness filter on the v1 clip carrying two
    /// animations: `level` in clock form (typed on import) and `opacity` in
    /// integer frames (kept verbatim as the second animated parameter).
    fn av_with_two_animation_params() -> String {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let anchor = "  <entry producer=\"producer2\" in=\"00:00:00.000\" out=\"00:00:19.960\">\n   <property name=\"kdenlive:id\">2</property>\n";
        assert!(xml.contains(anchor), "av.kdenlive v1 entry anchor moved");
        let filter = "   <filter id=\"filter100\">\n    <property name=\"level\">00:00:02.000=1;00:00:04.000=2;00:00:06.000=3;00:00:08.000=4</property>\n    <property name=\"opacity\">50=0.1;100=0.2;150=0.3;200=0.4</property>\n    <property name=\"mlt_service\">brightness</property>\n    <property name=\"kdenlive_id\">brightness</property>\n   </filter>\n";
        xml.replacen(anchor, &format!("{anchor}{filter}"), 1)
    }

    #[test]
    fn split_and_trim_retime_clip_animation_in_synced_xml() {
        let xml = av_with_two_animation_params();
        let imported = import_kdenlive(&xml).unwrap();
        let rate = imported.project.profile.frame_rate;
        let clip = imported.project.sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(clip.source_in, Frame(0));
        assert_eq!(clip.effects.len(), 1);
        assert_eq!(clip.effects[0].keyframe_param.as_deref(), Some("level"));
        let verbatim = ParamValue::Text("50=0.1;100=0.2;150=0.3;200=0.4".into());
        assert_eq!(clip.effects[0].params.get("opacity"), Some(&verbatim));

        let mut engine = Engine::new(imported.project).unwrap();
        engine
            .apply(Transaction::new(
                "trim head and split",
                "test",
                vec![
                    Operation::TrimClip {
                        track_id: "v1".into(),
                        clip_id: clip.id.clone(),
                        start: Frame(0),
                        duration: Frame(490),
                        source_in: Frame(10),
                    },
                    Operation::SplitClip {
                        track_id: "v1".into(),
                        clip_id: clip.id.clone(),
                        at: Frame(60),
                        new_clip_id: "v1-right".into(),
                    },
                ],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        let doc = XmlDocument::parse(&out).unwrap();
        let entries: Vec<&XmlElement> = doc
            .root
            .child_elements()
            .filter(|el| el.name == "playlist")
            .flat_map(|pl| pl.children_named("entry"))
            .filter(|e| e.attr("producer") == Some("producer2"))
            .collect();
        assert_eq!(entries.len(), 2, "{out}");
        fn filter_of(entry: &XmlElement) -> &XmlElement {
            entry
                .child_elements()
                .find(|f| f.name == "filter" && f.property("kdenlive_id") == Some("brightness"))
                .expect("brightness filter on entry")
        }
        let find_entry = |in_attr: &str| -> usize {
            entries
                .iter()
                .position(|e| e.attr("in") == Some(in_attr))
                .unwrap_or_else(|| panic!("missing entry with in={in_attr}"))
        };

        // Left half: entry in = 10, keys pinned at absolute 10/50/69.
        let left = entries[find_entry("00:00:00.400")];
        let left_filter = filter_of(left);
        assert_eq!(left_filter.property("opacity"), Some("50=0.1;100=0.2;150=0.3;200=0.4"));
        let left_keys =
            widevideo_core::parse_keyframe_string(left_filter.property("level").unwrap(), rate, Frame::ZERO)
                .unwrap();
        let left_frames: Vec<i64> = left_keys.iter().map(|k| k.frame.get()).collect();
        assert_eq!(left_frames, vec![10, 50, 69], "{out}");
        assert!((left_keys[0].value - 1.0).abs() < 1e-9);
        assert!((left_keys[1].value - 1.0).abs() < 1e-9);
        assert!((left_keys[2].value - 1.38).abs() < 1e-9, "{}", left_keys[2].value);

        // Right half: entry in = 70, animation continues at absolute 70/100/150/200.
        let right = entries[find_entry("00:00:02.800")];
        let right_filter = filter_of(right);
        assert_eq!(right_filter.property("opacity"), Some("50=0.1;100=0.2;150=0.3;200=0.4"));
        let right_keys =
            widevideo_core::parse_keyframe_string(right_filter.property("level").unwrap(), rate, Frame::ZERO)
                .unwrap();
        let right_frames: Vec<i64> = right_keys.iter().map(|k| k.frame.get()).collect();
        assert_eq!(right_frames, vec![70, 100, 150, 200], "{out}");
        assert!((right_keys[0].value - 1.4).abs() < 1e-9, "{}", right_keys[0].value);
        assert!((right_keys[1].value - 2.0).abs() < 1e-9);
        assert!((right_keys[2].value - 3.0).abs() < 1e-9);
        assert!((right_keys[3].value - 4.0).abs() < 1e-9);

        // Re-import keeps both animations and a second sync is byte-identical.
        let re = import_kdenlive(&out).unwrap();
        let v1 = re.project.sequence.track("v1").unwrap();
        assert_eq!(v1.clips.len(), 2);
        for half in &v1.clips {
            assert_eq!(half.effects.len(), 1);
            assert_eq!(half.effects[0].params.get("opacity"), Some(&verbatim));
        }
        assert_eq!(v1.clips[0].source_in, Frame(10));
        assert_eq!(v1.clips[1].source_in, Frame(70));
        let (out2, _) = sync_engine(&out, &Engine::new(re.project).unwrap());
        assert_eq!(out, out2);
    }

    #[test]
    fn clip_speed_change_retimes_animation_in_synced_timewarp_document() {
        let xml = av_with_two_animation_params();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        let clip = engine.project().sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(clip.duration, Frame(500));
        engine
            .apply(Transaction::new(
                "double speed",
                "test",
                vec![Operation::SetClipSpeed {
                    track_id: "v1".into(),
                    clip_id: clip.id.clone(),
                    speed: 2.0,
                }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        let doc = XmlDocument::parse(&out).unwrap();
        let tw_id = doc
            .root
            .child_elements()
            .find(|el| {
                el.name == "producer" && el.property("mlt_service") == Some("timewarp")
            })
            .and_then(|el| el.attr("id"))
            .expect("timewarp producer")
            .to_string();
        let entry = doc
            .root
            .child_elements()
            .filter(|el| el.name == "playlist")
            .flat_map(|pl| pl.children_named("entry"))
            .find(|e| e.attr("producer") == Some(tw_id.as_str()))
            .expect("entry referencing the timewarp producer");
        let filter = entry
            .child_elements()
            .find(|f| f.name == "filter" && f.property("kdenlive_id") == Some("brightness"))
            .expect("brightness filter");
        // Typed clock keys halve (frames 50/100/150/200 -> 25/50/75/100);
        // the verbatim integer-frame animation scales the same way and keeps
        // its raw values.
        assert_eq!(
            filter.property("level"),
            Some("00:00:01.000=1;00:00:02.000=2;00:00:03.000=3;00:00:04.000=4")
        );
        assert_eq!(
            filter.property("opacity"),
            Some("25=0.1;50=0.2;75=0.3;100=0.4")
        );

        let re = import_kdenlive(&out).unwrap();
        let re_clip = re.project.sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(re_clip.speed, 2.0);
        assert_eq!(re_clip.duration, Frame(250));
        assert_eq!(re_clip.effects.len(), 1);
        let frames: Vec<i64> = re_clip.effects[0]
            .keyframes
            .iter()
            .map(|k| k.frame.get())
            .collect();
        assert_eq!(frames, vec![25, 50, 75, 100]);
        assert_eq!(
            re_clip.effects[0].params.get("opacity"),
            Some(&ParamValue::Text("25=0.1;50=0.2;75=0.3;100=0.4".into()))
        );
        let (out2, _) = sync_engine(&out, &Engine::new(re.project).unwrap());
        assert_eq!(out, out2);
    }

    fn imported_bin_len(xml: &str) -> usize {
        import_kdenlive(xml).unwrap().project.bin.len()
    }

    #[test]
    fn imported_timewarp_producer_maps_to_wrapped_source_and_is_adopted() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let tw = " <producer id=\"tw1\" in=\"00:00:00.000\" out=\"00:00:10.000\">\n    <property name=\"length\">7500</property>\n    <property name=\"eof\">pause</property>\n    <property name=\"resource\">2:&lt;producer&gt;</property>\n    <property name=\"mlt_service\">timewarp</property>\n    <property name=\"warp_speed\">2</property>\n    <property name=\"warp_resource\">&lt;producer&gt;</property>\n    <property name=\"warp_pitch\">0</property>\n    <property name=\"kdenlive:id\">2</property>\n  </producer>\n";
        let xml = xml.replacen(
            " <playlist id=\"main_bin\">",
            &format!("{tw} <playlist id=\"main_bin\">"),
            1,
        );
        let xml = xml.replacen(
            "<entry producer=\"producer1\"",
            "<entry producer=\"tw1\"",
            1,
        );
        let imported = import_kdenlive(&xml).unwrap();
        let bin_len = imported_bin_len(&xml.replacen("<entry producer=\"tw1\"", "<entry producer=\"producer1\"", 1));
        assert_eq!(imported.project.bin.len(), bin_len, "timewarp node is not a bin source");
        let clip = imported
            .project
            .sequence
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .find(|c| c.speed == 2.0)
            .cloned()
            .expect("2x clip imported");
        let source_id = clip.source_id.clone().expect("wraps a bin source");
        let source_mlt = {
            let source = imported.project.bin.iter().find(|s| s.id == source_id).unwrap();
            source.extra.get(WIDEVIDEO_SOURCE_PROPERTY).cloned()
        };
        assert_ne!(
            source_mlt.as_deref(),
            Some("tw1"),
            "clip points at the wrapped source, not the timewarp node"
        );

        // Sync adopts tw1 (adds the wide.video tag) instead of creating a second
        // timewarp producer, and the entry keeps pointing at it.
        let engine = Engine::new(imported.project).unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        let doc = XmlDocument::parse(&out).unwrap();
        let timewarps: Vec<&XmlElement> = doc
            .root
            .child_elements()
            .filter(|el| {
                el.name == "producer" && el.property("mlt_service") == Some("timewarp")
            })
            .collect();
        assert_eq!(timewarps.len(), 1, "{out}");
        assert_eq!(timewarps[0].attr("id"), Some("tw1"));
        assert_eq!(
            timewarps[0].property(WIDEVIDEO_TIMEWARP_PROPERTY),
            Some(clip.id.as_str())
        );
        let entry = doc
            .root
            .child_elements()
            .filter(|el| el.name == "playlist")
            .flat_map(|pl| pl.children_named("entry"))
            .find(|e| e.attr("producer") == Some("tw1"))
            .expect("entry still references tw1");
        assert_eq!(entry.attr("out"), Some("00:00:19.960"));
        let re = import_kdenlive(&out).unwrap();
        let re_clip = re
            .project
            .sequence
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .find(|c| c.id == clip.id)
            .unwrap()
            .clone();
        assert_eq!(re_clip.speed, 2.0);
        let re_source = re
            .project
            .bin
            .iter()
            .find(|s| Some(&s.id) == re_clip.source_id.as_ref())
            .unwrap();
        assert_eq!(re_source.resource, "<producer>");
        assert_eq!(re_source.service, "blipflash");
    }

    #[test]
    fn trim_split_and_reimport_keep_identity() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        let a2_clip = engine.project().sequence.track("a2").unwrap().clips[0].clone();
        let v1_clip = engine.project().sequence.track("v1").unwrap().clips[0].clone();
        assert_eq!(v1_clip.duration, Frame(500));
        engine
            .apply(Transaction::new(
                "trim audio, split video",
                "test",
                vec![
                    Operation::TrimClip {
                        track_id: "a2".into(),
                        clip_id: a2_clip.id.clone(),
                        start: Frame(0),
                        duration: Frame(20),
                        source_in: Frame(0),
                    },
                    Operation::SplitClip {
                        track_id: "v1".into(),
                        clip_id: v1_clip.id.clone(),
                        at: Frame(100),
                        new_clip_id: "clip-right".into(),
                    },
                ],
            ))
            .unwrap();

        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.clips_added, 1);
        assert_eq!(report.clips_removed, 0);
        assert_eq!(report.duration_frames, 500);
        // Split halves reuse the producer and get a fresh numeric kdenlive:id.
        assert!(out.contains("out=\"00:00:00.760\""), "a2 tractor out should shrink to 20 frames");
        // Unknown media metadata from the original document survives.
        assert!(out.contains("name=\"meta.media.nb_streams\"") || out.contains("name=\"set.test_image\""));

        let re = import_kdenlive(&out).unwrap().project;
        assert_eq!(re.revision, 1);
        let a2 = re.sequence.track("a2").unwrap();
        assert_eq!(a2.clips.len(), 1);
        assert_eq!(a2.clips[0].duration, Frame(20));
        assert_eq!(a2.clips[0].id, a2_clip.id);
        let v1 = re.sequence.track("v1").unwrap();
        assert_eq!(v1.clips.len(), 2);
        assert_eq!(v1.clips[0].id, v1_clip.id);
        assert_eq!(v1.clips[0].duration, Frame(100));
        assert_eq!(v1.clips[1].id, "clip-right");
        assert_eq!(v1.clips[1].start, Frame(100));
        assert_eq!(v1.clips[1].duration, Frame(400));
        assert_eq!(v1.clips[1].source_in, Frame(100));

        // A second no-op sync on the edited model is stable too.
        let mut engine2 = Engine::new(re.clone()).unwrap();
        let _ = engine2.apply(Transaction::new("touch", "test", vec![Operation::SetZone { zone: re.zone }])).unwrap();
        let (out2, _) = sync_engine(&out, &engine2);
        assert_eq!(re.sequence.tracks[2].clips.len(), 2);
        let re2 = import_kdenlive(&out2).unwrap().project;
        let v1b = re2.sequence.track("v1").unwrap();
        let ids: Vec<&str> = v1b.clips.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec![v1_clip.id.as_str(), "clip-right"]);
    }

    #[test]
    fn move_remove_and_add_from_bin() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let bin_source = imported
            .project
            .bin
            .iter()
            .find(|s| s.service == "blipflash")
            .unwrap()
            .id
            .clone();
        let mut engine = Engine::new(imported.project).unwrap();
        let a2_clip = engine.project().sequence.track("a2").unwrap().clips[0].clone();
        let v1_clip = engine.project().sequence.track("v1").unwrap().clips[0].clone();
        engine
            .apply(Transaction::new(
                "move, remove, add",
                "test",
                vec![
                    Operation::MoveClip {
                        from_track: "a2".into(),
                        clip_id: a2_clip.id.clone(),
                        to_track: "a1".into(),
                        start: Frame(10),
                    },
                    Operation::RemoveClip {
                        track_id: "v1".into(),
                        clip_id: v1_clip.id.clone(),
                    },
                    Operation::AddClip {
                        track_id: "v2".into(),
                        clip: Clip {
                            id: "new-clip".into(),
                            source_id: Some(bin_source),
                            resource: None,
                            start: Frame(25),
                            duration: Frame(50),
                            source_in: Frame(5),
                            speed: 1.0,
                            effects: Vec::new(),
                            label: None,
                            color: None,
                        },
                    },
                ],
            ))
            .unwrap();

        let (out, report) = sync_engine(&xml, &engine);
        // The clip moved from a2 to a1 reuses its original `<entry>` (one
        // update, nothing added); its old track drops the entry (one removal),
        // alongside the new clip on v2 and the removed clip on v1.
        assert_eq!(report.clips_added, 1);
        assert_eq!(report.clips_updated, 1);
        assert_eq!(report.clips_removed, 2);
        // Unknown media metadata from the original document survives.
        assert!(out.contains("name=\"set.test_image\""));

        let re = import_kdenlive(&out).unwrap().project;
        let a1 = re.sequence.track("a1").unwrap();
        assert_eq!(a1.clips.len(), 1);
        assert_eq!(a1.clips[0].id, a2_clip.id);
        assert_eq!(a1.clips[0].start, Frame(10));
        assert_eq!(a1.clips[0].duration, Frame(500));
        let a2 = re.sequence.track("a2").unwrap();
        assert_eq!(a2.clips.len(), 0);
        let v1 = re.sequence.track("v1").unwrap();
        assert_eq!(v1.clips.len(), 0);
        let v2 = re.sequence.track("v2").unwrap();
        assert_eq!(v2.clips.len(), 1);
        assert_eq!(v2.clips[0].id, "new-clip");
        assert_eq!(v2.clips[0].start, Frame(25));
        assert_eq!(v2.clips[0].duration, Frame(50));
        assert_eq!(v2.clips[0].source_in, Frame(5));
        // 10 + 500 = 510 frames is now the longest track.
        assert_eq!(report.duration_frames, 510);
    }

    #[test]
    fn adding_and_removing_tracks_updates_refs_and_transitions() {
        let xml = fs::read_to_string(corpus("clip-ids.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let source_id = imported.project.bin[0].id.clone();
        let mut engine = Engine::new(imported.project).unwrap();
        engine
            .apply(Transaction::new(
                "add video track",
                "test",
                vec![Operation::AddTrack {
                    track: Track {
                        id: "v3".into(),
                        kind: TrackKind::Video,
                        name: "Titles".into(),
                        muted: false,
                        hidden: false,
                        locked: false,
                        height: 50,
                        clips: vec![Clip {
                            id: "title-clip".into(),
                            source_id: Some(source_id),
                            resource: None,
                            start: Frame(0),
                            duration: Frame(20),
                            source_in: Frame(0),
                            speed: 1.0,
                            effects: Vec::new(),
                            label: None,
                            color: None,
                        }],
                        effects: Vec::new(),
                    },
                }],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.tracks_added, 1);
        assert_eq!(report.clips_added, 1);
        // New track tractor + playlists are created before the sequence tractor.
        assert!(out.contains("id=\"tractor5\""));
        // clip-ids.kdenlive already uses playlist0..playlist7.
        assert!(out.contains("id=\"playlist8\""));
        assert!(out.contains("id=\"playlist9\""));
        assert!(out.contains("name=\"b_track\">5</property>"));
        assert!(out.contains("name=\"kdenlive:trackname\">Titles</property>"));
        assert!(out.contains("name=\"kdenlive:sequenceproperties.tracksCount\">5</property>"));

        let re = import_kdenlive(&out).unwrap().project;
        let ids: Vec<&str> = re.sequence.tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "a2", "v1", "v2", "v3"]);
        assert_eq!(re.sequence.tracks[4].name, "Titles");
        assert_eq!(re.sequence.tracks[4].height, 50);
        assert_eq!(re.sequence.tracks[4].clips.len(), 1);

        // Now delete v1 (which holds clips) and check refs, transitions and ids.
        let mut engine2 = Engine::new(re).unwrap();
        engine2
            .apply(Transaction::new(
                "remove v1",
                "test",
                vec![Operation::RemoveTrack { track_id: "v1".into() }],
            ))
            .unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(report2.tracks_removed, 1);
        assert!(!out2.contains("id=\"tractor2\""), "removed tractor should be gone");
        assert!(!out2.contains("name=\"b_track\">5</property>"));
        let re2 = import_kdenlive(&out2).unwrap().project;
        let ids2: Vec<&str> = re2.sequence.tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids2, vec!["a1", "a2", "v2", "v3"]);
        let v2 = re2.sequence.track("v2").unwrap();
        assert_eq!(v2.clips.len(), 4);
        let v3 = re2.sequence.track("v3").unwrap();
        assert_eq!(v3.clips.len(), 1);
        assert_eq!(v3.clips[0].id, "title-clip");
    }

    #[test]
    fn sync_creates_marker_properties_when_the_document_has_none() {
        // av.kdenlive is an older document without guides or categories properties.
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        assert_eq!(imported.project.markers, Vec::new());
        assert_eq!(imported.project.marker_categories.len(), 9);
        let mut engine = Engine::new(imported.project).unwrap();
        engine
            .apply(Transaction::new(
                "add range marker",
                "test",
                vec![Operation::AddMarker {
                    marker: Marker {
                        id: "intro".into(),
                        frame: Frame(25),
                        text: "Intro end".into(),
                        color: None,
                        category: None,
                        duration: Some(Frame(5)),
                    },
                }],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.markers_synced, 1);
        assert!(out.contains("kdenlive:docproperties.guidesCategories"));
        assert!(out.contains("kdenlive:sequenceproperties.guides"));
        let re_import = import_kdenlive(&out).unwrap().project;
        assert_eq!(re_import.markers, engine.project().markers);
        assert_eq!(re_import.marker_categories, engine.project().marker_categories);
        let marker = &re_import.markers[0];
        assert_eq!(marker.id, "intro");
        assert_eq!(marker.frame, Frame(25));
        assert_eq!(marker.duration, Some(Frame(5)));
        assert_eq!(marker.text, "Intro end");
        // A no-op re-sync leaves the materialised document byte-identical.
        let engine2 = Engine::new(re_import).unwrap();
        let (out2, _) = sync_engine(&out, &engine2);
        assert_eq!(out2, out);
    }

    #[test]
    fn sync_rejects_unbacked_guides() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut doc = XmlDocument::parse(&xml).unwrap();
        let mut project = imported.project;
        project.guides.push(widevideo_core::Guide {
            id: "g1".into(),
            frame: Frame(0),
            text: "x".into(),
            color: None,
        });
        let err = sync_kdenlive(&mut doc, &project).unwrap_err();
        assert!(err.to_string().contains("project.guides"));
    }

    #[test]
    fn syncs_markers_and_categories_roundtrip() {
        let xml = fs::read_to_string(corpus("clip-ids.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        assert!(imported.project.marker_categories.iter().any(|c| c.name == "Category 1"));
        let mut engine = Engine::new(imported.project).unwrap();
        engine
            .apply(Transaction::new(
                "add markers",
                "test",
                vec![
                    Operation::AddMarker {
                        marker: Marker {
                            id: "m1".into(),
                            frame: Frame(12),
                            text: "Chapter 1".into(),
                            color: None,
                            category: None,
                            duration: Some(Frame(10)),
                        },
                    },
                    Operation::AddMarker {
                        marker: Marker {
                            id: "review".into(),
                            frame: Frame(30),
                            text: "fix \"mix\" & go".into(),
                            color: Some("#112233".into()),
                            category: Some("Review".into()),
                            duration: None,
                        },
                    },
                ],
            ))
            .unwrap();

        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.markers_synced, 2);
        assert!(out.contains("kdenlive:sequenceproperties.guides"));
        assert!(out.contains("\"Review\""));
        assert!(out.contains("\"type\": 9") || out.contains("\"type\":9"));

        let re_import = import_kdenlive(&out).unwrap();
        let re = re_import.project;
        assert_eq!(re.markers, engine.project().markers, "markers survive roundtrip");
        assert_eq!(re.marker_categories, engine.project().marker_categories);
        let m1 = re.markers.iter().find(|m| m.id == "m1").unwrap();
        assert_eq!(m1.frame, Frame(12));
        assert_eq!(m1.duration, Some(Frame(10)));
        assert_eq!(m1.category.as_deref(), Some("Category 1"));
        assert_eq!(m1.color.as_deref(), Some("#9b59b6"));
        let review = re.markers.iter().find(|m| m.id == "review").unwrap();
        assert_eq!(review.category.as_deref(), Some("Review"));
        assert_eq!(review.color.as_deref(), Some("#112233"));
        assert_eq!(review.text, "fix \"mix\" & go");

        // A no-op re-sync of the materialised XML is canonical identical.
        let engine2 = Engine::new(re).unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(report2.markers_synced, 2);
        assert_eq!(out2, out);

        // Removing every marker leaves an empty JSON array.
        let mut engine3 = Engine::new(engine2.project().clone()).unwrap();
        engine3
            .apply(Transaction::new(
                "remove markers",
                "test",
                vec![
                    Operation::RemoveMarker { marker_id: "m1".into() },
                    Operation::RemoveMarker { marker_id: "review".into() },
                ],
            ))
            .unwrap();
        let (out3, report3) = sync_engine(&out, &engine3);
        assert_eq!(report3.markers_synced, 0);
        let re3 = import_kdenlive(&out3).unwrap().project;
        assert!(re3.markers.is_empty());
        assert_eq!(re3.marker_categories, engine3.project().marker_categories);
    }

    /// av.kdenlive with one user (non-internal) luma transition v1 -> v2.
    fn av_with_user_transition() -> String {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let anchor = "  <transition id=\"transition0\">";
        let node = "  <transition id=\"transition9\">\n   <property name=\"a_track\">3</property>\n   <property name=\"b_track\">4</property>\n   <property name=\"mlt_service\">luma</property>\n   <property name=\"kdenlive_id\">luma</property>\n   <property name=\"alpha_over\">1</property>\n   <property name=\"disable\">1</property>\n  </transition>\n";
        assert!(xml.contains(anchor));
        xml.replacen(anchor, &format!("{node}{anchor}"), 1)
    }

    #[test]
    fn imports_user_transitions_and_leaves_internal_ones_in_the_dom() {
        let xml = av_with_user_transition();
        let imported = import_kdenlive(&xml).unwrap();
        let p = &imported.project;
        assert_eq!(imported.report.ignored_transitions, 0);
        assert_eq!(p.sequence.transitions.len(), 1);
        let tr = &p.sequence.transitions[0];
        assert_eq!(tr.id, "transition9");
        assert_eq!(tr.service, "luma");
        assert_eq!(tr.from_track.as_deref(), Some("v1"));
        assert_eq!(tr.to_track, "v2");
        assert!(tr.disabled);
        assert_eq!(
            tr.params.get("kdenlive_id"),
            Some(&ParamValue::Text("luma".into()))
        );
        assert_eq!(tr.params.get("alpha_over"), Some(&ParamValue::Number(1.0)));
        assert!(!tr.params.contains_key("a_track"));
        assert!(!tr.params.contains_key("disable"));
        // Internal transitions are not part of the model.
        assert!(p.sequence.transitions.iter().all(|t| t.id != "transition0"));

        // No-op sync keeps the document (and its internal transitions) intact.
        let mut engine = Engine::new(p.clone()).unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.transitions_synced, 1);
        assert_eq!(
            crate::xml::canonicalize(&xml).unwrap(),
            crate::xml::canonicalize(&out).unwrap()
        );
        // Editing an unrelated thing keeps the user transition node in place.
        engine
            .apply(Transaction::new(
                "rename",
                "test",
                vec![Operation::SetZone { zone: None }],
            ))
            .unwrap();
        let (out2, _) = sync_engine(&xml, &engine);
        let doc = XmlDocument::parse(&out2).unwrap();
        let seq = doc
            .root
            .children_named("tractor")
            .find(|t| t.attr("id") == Some("tractor4"))
            .unwrap();
        let ids: Vec<&str> = seq
            .children_named("transition")
            .filter_map(|t| t.attr("id"))
            .collect();
        assert_eq!(ids, vec!["transition9", "transition0", "transition1", "transition2", "transition3"]);
    }

    #[test]
    fn transitions_add_update_remove_and_follow_track_reorder() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        let dissolve = Transition {
            id: "dissolve".into(),
            service: "luma".into(),
            from_track: Some("v1".into()),
            to_track: "v2".into(),
            params: BTreeMap::from([
                ("kdenlive_id".into(), ParamValue::Text("luma".into())),
                ("alpha_over".into(), ParamValue::Number(1.0)),
            ]),
            disabled: false,
        };
        engine
            .apply(Transaction::new(
                "add dissolve",
                "test",
                vec![Operation::AddTransition {
                    transition: dissolve.clone(),
                }],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.transitions_synced, 1);
        let re = import_kdenlive(&out).unwrap().project;
        assert_eq!(re.sequence.transitions, vec![dissolve.clone()]);

        // The new node lives on the sequence tractor with a generated XML id,
        // Kdenlive-visible properties and a stable widevideo:id.
        let doc = XmlDocument::parse(&out).unwrap();
        let seq = doc
            .root
            .children_named("tractor")
            .find(|t| t.attr("id") == Some("tractor4"))
            .unwrap();
        let node = seq
            .children_named("transition")
            .find(|t| t.property("widevideo:id") == Some("dissolve"))
            .expect("synced transition node");
        assert_eq!(node.property("a_track"), Some("3"));
        assert_eq!(node.property("b_track"), Some("4"));
        assert_eq!(node.property("mlt_service"), Some("luma"));
        assert_eq!(node.property("alpha_over"), Some("1"));
        assert_eq!(node.property("disable"), None);
        assert!(node.attr("id").is_some());
        // Internal transitions still present.
        assert_eq!(
            seq.children_named("transition")
                .filter(|t| t.property("internal_added") == Some("237"))
                .count(),
            4
        );

        // No-op re-sync of the materialised document (now holding a property
        // transition) is canonical identical and keeps user + internal nodes.
        let mut engine2 = Engine::new(re.clone()).unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(report2.transitions_synced, 1);
        assert_eq!(out2, out);
        assert_eq!(
            engine2.project().sequence.transitions,
            vec![dissolve.clone()]
        );

        // Disable through replace: RemoveTransition + AddTransition in one batch.
        // (The model has no UpdateTransition op; replace = remove + add.)
        let mut disabled = dissolve.clone();
        disabled.disabled = true;
        engine2
            .apply(Transaction::new(
                "disable dissolve",
                "test",
                vec![
                    Operation::RemoveTransition {
                        transition_id: "dissolve".into(),
                    },
                    Operation::AddTransition {
                        transition: disabled.clone(),
                    },
                ],
            ))
            .unwrap();
        let (out3, _) = sync_engine(&out, &engine2);
        let re3 = import_kdenlive(&out3).unwrap().project;
        assert!(re3.sequence.transitions[0].disabled);
        assert_eq!(re3.sequence.transitions[0].id, "dissolve");

        // Reorder tracks: v2 (index 4) moves to the bottom of the track list
        // (model index 2), so indices are recomputed for the transition.
        engine2
            .apply(Transaction::new(
                "reorder v2",
                "test",
                vec![Operation::ReorderTrack {
                    track_id: "v2".into(),
                    to_index: 2,
                }],
            ))
            .unwrap();
        let (out4, _) = sync_engine(&out3, &engine2);
        let re4 = import_kdenlive(&out4).unwrap().project;
        assert_eq!(re4.sequence.tracks[2].id, "v2");
        let tr4 = &re4.sequence.transitions[0];
        assert_eq!(tr4.from_track.as_deref(), Some("v1"));
        assert_eq!(tr4.to_track, "v2");
        let doc4 = XmlDocument::parse(&out4).unwrap();
        let seq4 = doc4
            .root
            .children_named("tractor")
            .find(|t| t.attr("id") == Some("tractor4"))
            .unwrap();
        let node4 = seq4
            .children_named("transition")
            .find(|t| t.property("widevideo:id") == Some("dissolve"))
            .unwrap();
        // black=0, a1=1, a2=2, v2=3, v1=4
        assert_eq!(node4.property("a_track"), Some("4"));
        assert_eq!(node4.property("b_track"), Some("3"));

        // Removing the transition removes the node; internal ones survive.
        engine2
            .apply(Transaction::new(
                "remove dissolve",
                "test",
                vec![Operation::RemoveTransition {
                    transition_id: "dissolve".into(),
                }],
            ))
            .unwrap();
        let (out5, report5) = sync_engine(&out4, &engine2);
        assert_eq!(report5.transitions_synced, 0);
        let re5 = import_kdenlive(&out5).unwrap().project;
        assert!(re5.sequence.transitions.is_empty());
        assert!(out5.contains("internal_added"));
    }

    #[test]
    fn track_mute_hide_lock_sync_and_reimport() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        engine
            .apply(Transaction::new(
                "track state",
                "test",
                vec![
                    Operation::SetTrackState {
                        track_id: "a1".into(),
                        muted: Some(true),
                        hidden: None,
                        locked: None,
                    },
                    Operation::SetTrackState {
                        track_id: "v1".into(),
                        muted: None,
                        hidden: Some(true),
                        locked: None,
                    },
                    Operation::SetTrackState {
                        track_id: "v2".into(),
                        muted: None,
                        hidden: None,
                        locked: Some(true),
                    },
                ],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        let re = import_kdenlive(&out).unwrap().project;
        let track = |id: &str| re.sequence.track(id).unwrap();
        assert!(track("a1").muted && !track("a1").hidden && !track("a1").locked);
        assert!(!track("a2").muted && !track("a2").hidden && !track("a2").locked);
        assert!(track("v1").hidden && !track("v1").muted);
        assert!(!track("v2").hidden && track("v2").locked);
        // Kdenlive's encoding: hide=3 on the tractor and both playlists of the
        // disabled tracks; kdenlive:locked_track=1 on the locked tractor only.
        let doc = XmlDocument::parse(&out).unwrap();
        let tractor = |id: &str| {
            doc.root
                .children_named("tractor")
                .find(|t| t.attr("id") == Some(id))
                .unwrap()
        };
        let playlist = |id: &str| {
            doc.root
                .children_named("playlist")
                .find(|p| p.attr("id") == Some(id))
                .unwrap()
        };
        assert_eq!(tractor("tractor0").property("hide"), Some("3"));
        assert_eq!(playlist("playlist0").property("hide"), Some("3"));
        assert_eq!(playlist("playlist1").property("hide"), Some("3"));
        assert_eq!(tractor("tractor1").property("hide"), None);
        assert_eq!(tractor("tractor2").property("hide"), Some("3"));
        assert_eq!(playlist("playlist4").property("hide"), Some("3"));
        assert_eq!(playlist("playlist5").property("hide"), Some("3"));
        assert_eq!(tractor("tractor3").property("kdenlive:locked_track"), Some("1"));
        assert_eq!(playlist("playlist6").property("kdenlive:locked_track"), None);

        // No-op re-sync is canonical identical.
        let engine2 = Engine::new(re.clone()).unwrap();
        let (out2, _) = sync_engine(&out, &engine2);
        assert_eq!(
            crate::xml::canonicalize(&out).unwrap(),
            crate::xml::canonicalize(&out2).unwrap()
        );

        // Clearing the flags removes the properties again.
        let mut engine3 = Engine::new(re).unwrap();
        engine3
            .apply(Transaction::new(
                "clear state",
                "test",
                vec![
                    Operation::SetTrackState {
                        track_id: "a1".into(),
                        muted: Some(false),
                        hidden: None,
                        locked: None,
                    },
                    Operation::SetTrackState {
                        track_id: "v1".into(),
                        muted: None,
                        hidden: Some(false),
                        locked: None,
                    },
                    Operation::SetTrackState {
                        track_id: "v2".into(),
                        muted: None,
                        hidden: Some(false),
                        locked: Some(false),
                    },
                ],
            ))
            .unwrap();
        let (out3, _) = sync_engine(&out, &engine3);
        assert!(!out3.contains("name=\"hide\""));
        assert!(!out3.contains("kdenlive:locked_track"));
        let re3 = import_kdenlive(&out3).unwrap().project;
        for t in &re3.sequence.tracks {
            assert!(!t.muted && !t.hidden && !t.locked, "track {}", t.id);
        }
    }

    #[test]
    fn cross_track_clip_move_keeps_its_original_entry_and_kdenlive_id() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        // Move the clip on a2 (entry kdenlive:id 2) onto the empty track a1.
        let moved = engine.project().sequence.track("a2").unwrap().clips[0].clone();
        engine
            .apply(Transaction::new(
                "move a2 clip",
                "test",
                vec![Operation::MoveClip {
                    from_track: "a2".into(),
                    clip_id: moved.id.clone(),
                    to_track: "a1".into(),
                    start: Frame(10),
                }],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        // The entry is reused on the destination (an update, not an add or a
        // freshly numbered entry); its old track counts it as removed.
        assert_eq!(report.clips_added, 0);
        assert_eq!(report.clips_removed, 1);
        assert_eq!(report.clips_updated, 2);

        // a1's primary playlist (playlist0) now holds the moved entry with the
        // original kdenlive:id 2 preserved; its timeline entry on a2 is gone.
        let doc = XmlDocument::parse(&out).unwrap();
        let playlist = |id: &str| {
            doc.root
                .children_named("playlist")
                .find(|p| p.attr("id") == Some(id))
                .unwrap()
        };
        let a1_entries: Vec<&XmlElement> = playlist("playlist0").children_named("entry").collect();
        assert_eq!(a1_entries.len(), 1);
        assert_eq!(a1_entries[0].property("kdenlive:id"), Some("2"));
        assert_eq!(
            playlist("playlist2").children_named("entry").count(),
            0,
            "a2 gave up its entry to a1"
        );
        // No fresh entry number was minted for the move.
        let ids: Vec<i64> = doc
            .root
            .children_named("playlist")
            .flat_map(|pl| pl.children_named("entry"))
            .filter_map(|e| e.property("kdenlive:id").and_then(|v| v.parse().ok()))
            .collect();
        assert_eq!(ids.iter().copied().max(), Some(2));

        let re = import_kdenlive(&out).unwrap().project;
        let a1 = re.sequence.track("a1").unwrap();
        assert!(a1
            .clips
            .iter()
            .any(|c| c.id == moved.id && c.start == Frame(10) && c.duration == moved.duration));
        let a2 = re.sequence.track("a2").unwrap();
        assert!(a2.clips.is_empty());
        // No-op re-sync stays identical.
        let engine2 = Engine::new(re).unwrap();
        let (out2, _) = sync_engine(&out, &engine2);
        assert_eq!(out2, out);
    }

    #[test]
    fn clip_labels_roundtrip_through_entries() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        let mut clip = engine.project().sequence.track("a2").unwrap().clips[0].clone();
        clip.id = "labelled-clip".into();
        clip.start = Frame(10);
        clip.label = Some("My Shot".into());
        engine
            .apply(Transaction::new(
                "add labelled clip",
                "test",
                vec![Operation::AddClip {
                    track_id: "a1".into(),
                    clip: clip.clone(),
                }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        let doc = XmlDocument::parse(&out).unwrap();
        let entry = doc
            .root
            .children_named("playlist")
            .find(|p| p.attr("id") == Some("playlist0"))
            .unwrap()
            .children_named("entry")
            .find(|e| e.property("widevideo:id") == Some("labelled-clip"))
            .expect("labelled entry");
        assert_eq!(entry.property("widevideo:label"), Some("My Shot"));

        let re = import_kdenlive(&out).unwrap().project;
        let restored = re.sequence.track("a1").unwrap().clips[0].clone();
        assert_eq!(restored.id, "labelled-clip");
        assert_eq!(restored.label.as_deref(), Some("My Shot"));
        // A no-op re-sync stays byte-identical.
        let engine2 = Engine::new(re.clone()).unwrap();
        let (out2, _) = sync_engine(&out, &engine2);
        assert_eq!(out2, out);

        // Clearing the label removes the property from the reused entry.
        let mut cleared = clip;
        cleared.label = None;
        let mut engine3 = Engine::new(re).unwrap();
        engine3
            .apply(Transaction::new(
                "clear label",
                "test",
                vec![
                    Operation::RemoveClip {
                        track_id: "a1".into(),
                        clip_id: "labelled-clip".into(),
                    },
                    Operation::AddClip {
                        track_id: "a1".into(),
                        clip: cleared,
                    },
                ],
            ))
            .unwrap();
        let (out3, _) = sync_engine(&out, &engine3);
        let doc3 = XmlDocument::parse(&out3).unwrap();
        let entry3 = doc3
            .root
            .children_named("playlist")
            .find(|p| p.attr("id") == Some("playlist0"))
            .unwrap()
            .children_named("entry")
            .find(|e| e.property("widevideo:id") == Some("labelled-clip"))
            .expect("cleared entry");
        assert_eq!(entry3.property("widevideo:label"), None);
        let re3 = import_kdenlive(&out3).unwrap().project;
        assert_eq!(re3.sequence.track("a1").unwrap().clips[0].label, None);
    }

    #[test]
    fn syncs_effect_updates_additions_and_removals() {
        use widevideo_core::{Interpolation, Keyframe, TimeRange};

        fn count_filters(el: &XmlElement) -> usize {
            usize::from(el.name == "filter") + el.child_elements().map(count_filters).sum::<usize>()
        }
        fn playlist_entry<'a>(playlist: &'a XmlElement) -> &'a XmlElement {
            playlist
                .children_named("entry")
                .next()
                .expect("entry in playlist")
        }

        let xml = fs::read_to_string(corpus("test-keyframes.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        assert_eq!(imported.report.effects, 2);
        let mut engine = Engine::new(imported.project).unwrap();

        let (out0, report0) = sync_engine(&xml, &engine);
        assert_eq!(report0.effects_synced, 2);
        assert_eq!(
            crate::xml::canonicalize(&xml).unwrap(),
            crate::xml::canonicalize(&out0).unwrap()
        );

        // Update the clip effect (keyframes, static param, disabled, range)
        // and add a new track effect with a non-XML model id.
        let clip_id = engine.project().sequence.track("v1").unwrap().clips[0]
            .id
            .clone();
        let mut clip_fx = engine.project().sequence.track("v1").unwrap().clips[0].effects[0].clone();
        clip_fx.keyframes = vec![
            Keyframe {
                frame: Frame(0),
                value: 1.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(2),
                value: 3.0,
                interpolation: Interpolation::Linear,
            },
        ];
        clip_fx
            .params
            .insert("opacity".into(), ParamValue::Number(0.5));
        clip_fx.disabled = true;
        clip_fx.in_range = Some(TimeRange::new(Frame(1), Frame(5)));
        let vignette = Effect {
            id: "vignette".into(),
            service: "brightness".into(),
            params: BTreeMap::from([("start".into(), ParamValue::Number(1.0))]),
            keyframe_param: Some("level".into()),
            keyframes: vec![
                Keyframe {
                    frame: Frame(0),
                    value: 1.0,
                    interpolation: Interpolation::Linear,
                },
                Keyframe {
                    frame: Frame(8),
                    value: 0.5,
                    interpolation: Interpolation::Smooth,
                },
            ],
            disabled: false,
            in_range: Some(TimeRange::new(Frame(2), Frame(10))),
        };
        engine
            .apply(Transaction::new(
                "shape effects",
                "test",
                vec![
                    Operation::UpdateEffect {
                        track_id: "v1".into(),
                        clip_id: Some(clip_id.clone()),
                        effect: clip_fx.clone(),
                    },
                    Operation::AddEffect {
                        track_id: "v1".into(),
                        clip_id: None,
                        effect: vignette.clone(),
                    },
                ],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.effects_synced, 3);
        let doc = XmlDocument::parse(&out).unwrap();

        let playlist4 = doc
            .root
            .children_named("playlist")
            .find(|p| p.attr("id") == Some("playlist4"))
            .unwrap();
        let entry = playlist_entry(playlist4);
        let fx6 = entry
            .children_named("filter")
            .find(|f| f.attr("id") == Some("filter6"))
            .expect("updated clip effect keeps its filter node");
        assert_eq!(fx6.property("disable"), Some("1"));
        assert_eq!(fx6.property("level"), Some("00:00:00.000=1;00:00:00.080=3"));
        assert_eq!(fx6.property("opacity"), Some("0.5"));
        assert_eq!(fx6.property("start"), Some("1"));
        assert_eq!(fx6.property("kdenlive_id"), Some("brightness"));
        assert_eq!(fx6.property("kdenlive:collapsed"), Some("0"));
        assert_eq!(fx6.attr("in"), Some("00:00:00.040"));
        assert_eq!(fx6.attr("out"), Some("00:00:00.200"));

        let tractor2 = doc
            .root
            .children_named("tractor")
            .find(|t| t.attr("id") == Some("tractor2"))
            .unwrap();
        let ids: Vec<&str> = tractor2
            .children_named("filter")
            .filter_map(|f| f.attr("id"))
            .collect();
        assert_eq!(ids, vec!["filter7", "filter10"]);
        let new_fx = tractor2
            .children_named("filter")
            .find(|f| f.property(WIDEVIDEO_ID_PROPERTY) == Some("vignette"))
            .expect("new track effect filter");
        assert_eq!(new_fx.property("widevideo:id"), Some("vignette"));
        assert_eq!(new_fx.property("kdenlive_id"), Some("brightness"));
        assert_eq!(new_fx.property("mlt_service"), Some("brightness"));
        assert_eq!(new_fx.property("start"), Some("1"));
        assert_eq!(
            new_fx.property("level"),
            Some("00:00:00.000=1;00:00:00.320~=0.5")
        );
        assert_eq!(new_fx.attr("in"), Some("00:00:00.080"));
        assert_eq!(new_fx.attr("out"), Some("00:00:00.440"));
        assert_eq!(new_fx.property("disable"), None);

        // Re-import reproduces the model effects exactly, including the
        // custom id and the smooth interpolation marker.
        let re = import_kdenlive(&out).unwrap();
        let v1_re = re.project.sequence.track("v1").unwrap();
        let v1_model = engine.project().sequence.track("v1").unwrap();
        assert_eq!(v1_re.effects, v1_model.effects);
        assert_eq!(v1_re.clips[0].effects, v1_model.clips[0].effects);
        assert_eq!(v1_re.effects[1].id, "vignette");
        assert_eq!(
            v1_re.effects[1].keyframes[1].interpolation,
            Interpolation::Smooth
        );

        // A no-op re-sync of the materialised XML is byte-identical.
        let mut engine2 = Engine::new(re.project).unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(out2, out);
        assert_eq!(report2.effects_synced, 3);

        // Removing the clip effect drops its user filter node only.
        let filters_before = count_filters(&doc.root);
        engine2
            .apply(Transaction::new(
                "remove clip effect",
                "test",
                vec![Operation::RemoveEffect {
                    track_id: "v1".into(),
                    clip_id: Some(clip_id.clone()),
                    effect_id: "filter6".into(),
                }],
            ))
            .unwrap();
        let (out3, report3) = sync_engine(&out, &engine2);
        assert_eq!(report3.effects_synced, 2);
        let doc3 = XmlDocument::parse(&out3).unwrap();
        assert_eq!(count_filters(&doc3.root), filters_before - 1);
        let playlist4 = doc3
            .root
            .children_named("playlist")
            .find(|p| p.attr("id") == Some("playlist4"))
            .unwrap();
        assert_eq!(playlist_entry(playlist4).children_named("filter").count(), 0);
        let re3 = import_kdenlive(&out3).unwrap().project;
        let v1_re3 = re3.sequence.track("v1").unwrap();
        assert!(v1_re3.clips[0].effects.is_empty());
        assert_eq!(v1_re3.effects.len(), 2);

        // Undo brings the effect back; it returns as a new filter node with
        // its original model id preserved through widevideo:id.
        engine2.undo("test").unwrap();
        let (out4, _) = sync_engine(&out3, &engine2);
        let re4 = import_kdenlive(&out4).unwrap().project;
        let v1_re4 = re4.sequence.track("v1").unwrap();
        assert_eq!(v1_re4.clips[0].effects, v1_model.clips[0].effects);
        assert_eq!(v1_re4.clips[0].effects[0].id, "filter6");
    }

    #[test]
    fn clearing_the_zone_removes_zone_properties_and_reimports_clean() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        assert!(imported.project.zone.is_some());
        let mut engine = Engine::new(imported.project).unwrap();
        engine
            .apply(Transaction::new(
                "cleared",
                "test",
                vec![Operation::SetZone { zone: None }],
            ))
            .unwrap();
        let (out, _) = sync_engine(&xml, &engine);
        assert!(!out.contains("sequenceproperties.zonein"));
        assert!(!out.contains("sequenceproperties.zoneout"));
        assert!(!out.contains("docproperties.zonein"));
        assert!(!out.contains("docproperties.zoneout"));
        let re = import_kdenlive(&out).unwrap().project;
        assert!(re.zone.is_none());
    }

    #[test]
    fn imported_bin_sources_roundtrip_and_removed_ones_disappear() {
        use widevideo_core::{Clip, Source};
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        assert_eq!(imported.project.bin.len(), 3);
        let mut engine = Engine::new(imported.project).unwrap();
        let source = Source {
            id: "s40".into(),
            service: "avformat-novalidate".into(),
            resource: "media/clip.mp4".into(),
            length: Some(Frame(250)),
            caption: Some("clip".into()),
            hash: None,
            extra: BTreeMap::new(),
            title: None,
        };
        let clip = Clip {
            id: "clip-import".into(),
            source_id: Some("s40".into()),
            resource: None,
            start: Frame(0),
            duration: Frame(100),
            source_in: Frame(0),
            speed: 1.0,
            effects: Vec::new(),
            label: None,
            color: None,
        };
        engine
            .apply(Transaction::new(
                "import",
                "test",
                vec![
                    Operation::AddSource {
                        source: source.clone(),
                    },
                    Operation::AddClip {
                        track_id: "v2".into(),
                        clip,
                    },
                ],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.sources_added, 1);
        assert!(out.contains("media/clip.mp4"));
        let re = import_kdenlive(&out).unwrap().project;
        let re_source = re.bin.iter().find(|s| s.id == "s40").expect("imported source");
        assert_eq!(re_source.service, "avformat-novalidate");
        assert_eq!(re_source.resource, "media/clip.mp4");
        assert_eq!(re_source.length, Some(Frame(250)));
        assert_eq!(re_source.caption.as_deref(), Some("clip"));
        let placed = re
            .sequence
            .track("v2")
            .unwrap()
            .clips
            .iter()
            .find(|c| c.id == "clip-import")
            .expect("imported clip");
        assert_eq!(placed.source_id.as_deref(), Some("s40"));

        // A second sync after re-import is a canonical no-op.
        let mut engine2 = Engine::new(re.clone()).unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(report2.sources_added, 0);
        assert_eq!(report2.sources_removed, 0);
        assert_eq!(
            canonicalize(&out).unwrap(),
            canonicalize(&out2).unwrap()
        );

        // Removing the clip and its source drops the producer and bin entry.
        engine2
            .apply(Transaction::new(
                "remove",
                "test",
                vec![
                    Operation::RemoveClip {
                        track_id: "v2".into(),
                        clip_id: "clip-import".into(),
                    },
                    Operation::RemoveSource {
                        source_id: "s40".into(),
                    },
                ],
            ))
            .unwrap();
        let (out3, report3) = sync_engine(&out2, &engine2);
        assert_eq!(report3.sources_removed, 1);
        assert!(!out3.contains("media/clip.mp4"));
        let re3 = import_kdenlive(&out3).unwrap().project;
        assert!(re3.bin.iter().all(|s| s.id != "s40"));
        assert_eq!(re3.bin.len(), 3);
    }

    #[test]
    fn native_title_clips_roundtrip_and_edits_rewrite_xmldata_in_place() {
        use widevideo_core::{Clip, Source, Title};
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let mut engine = Engine::new(imported.project).unwrap();
        let title = Title {
            text: "Título <1> & Ω 世界".into(),
            font_size: 56,
            color: "#ffdc28".into(),
        };
        let source = Source {
            id: "title-1".into(),
            service: "kdenlivetitle".into(),
            resource: String::new(),
            length: Some(Frame(50)),
            caption: Some("Título <1> & Ω 世界".into()),
            hash: None,
            extra: BTreeMap::new(),
            title: Some(title.clone()),
        };
        let clip = Clip {
            id: "title-clip-1".into(),
            source_id: Some("title-1".into()),
            resource: None,
            start: Frame(0),
            duration: Frame(50),
            source_in: Frame(0),
            speed: 1.0,
            effects: Vec::new(),
            label: None,
            color: None,
        };
        engine
            .apply(Transaction::new(
                "add title",
                "test",
                vec![
                    Operation::AddSource { source },
                    Operation::AddClip {
                        track_id: "v2".into(),
                        clip,
                    },
                ],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.sources_added, 1);
        assert_eq!(report.sources_updated, 0);
        // The native title producer: embedded xmldata, empty resource, text
        // clip type and a main_bin entry alongside its timeline entry.
        assert!(out.contains("<property name=\"mlt_service\">kdenlivetitle</property>"));
        assert!(out.contains("<property name=\"resource\"/>"));
        assert!(out.contains("<property name=\"kdenlive:clip_type\">2</property>"));
        assert!(out.contains("<property name=\"xmldata\">"));
        assert!(out.contains("font-pixel-size=\"56\""));
        assert!(out.contains("font-color=\"255,220,40,255\""));
        let parsed_doc = XmlDocument::parse(&out).unwrap();
        let title_producer_id = parsed_doc
            .root
            .child_elements()
            .find(|el| {
                el.name == "producer"
                    && el.property("mlt_service") == Some("kdenlivetitle")
            })
            .and_then(|el| el.attr("id"))
            .expect("title producer written")
            .to_string();
        let main_bin = parsed_doc
            .root
            .children_named("playlist")
            .find(|p| p.attr("id") == Some("main_bin"))
            .unwrap();
        assert!(main_bin
            .children_named("entry")
            .any(|e| e.attr("producer") == Some(title_producer_id.as_str())));

        // Re-import: title fields, id and clip link survive, with no warning
        // about a non-media generator.
        let imported_title = import_kdenlive(&out).unwrap();
        assert!(imported_title
            .report
            .warnings
            .iter()
            .all(|w| !w.contains("title-1") && !w.contains("not a media source")));
        let re_source = imported_title
            .project
            .bin
            .iter()
            .find(|s| s.id == "title-1")
            .expect("title source imported");
        assert_eq!(re_source.service, "kdenlivetitle");
        assert_eq!(re_source.resource, "");
        assert_eq!(re_source.length, Some(Frame(50)));
        assert!(re_source.is_title());
        assert_eq!(re_source.title.as_ref(), Some(&title));
        let placed = imported_title
            .project
            .sequence
            .track("v2")
            .unwrap()
            .clips
            .iter()
            .find(|c| c.id == "title-clip-1")
            .expect("title clip imported");
        assert_eq!(placed.source_id.as_deref(), Some("title-1"));
        assert_eq!(
            re_source.extra.get(WIDEVIDEO_SOURCE_PROPERTY).map(String::as_str),
            Some(title_producer_id.as_str())
        );

        // A second sync without edits is a canonical no-op.
        let engine2 = Engine::new(imported_title.project.clone()).unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(report2.sources_added, 0);
        assert_eq!(report2.sources_updated, 0);
        assert_eq!(canonicalize(&out).unwrap(), canonicalize(&out2).unwrap());

        // Editing the title rewrites only xmldata on the same producer.
        let mut engine3 = Engine::new(imported_title.project).unwrap();
        let updated = Title {
            text: "Nuevo título Ω".into(),
            font_size: 72,
            color: "#00ff88".into(),
        };
        engine3
            .apply(Transaction::new(
                "edit title",
                "test",
                vec![Operation::UpdateTitle {
                    source_id: "title-1".into(),
                    title: updated.clone(),
                }],
            ))
            .unwrap();
        let (out3, report3) = sync_engine(&out2, &engine3);
        assert_eq!(report3.sources_updated, 1);
        assert_eq!(report3.sources_added, 0);
        assert!(out3.contains("font-pixel-size=\"72\""));
        assert!(out3.contains("font-color=\"0,255,136,255\""));
        assert!(out3.contains("Nuevo título Ω"));
        assert!(!out3.contains("255,220,40"));
        let re3 = import_kdenlive(&out3).unwrap().project;
        let re3_source = re3.bin.iter().find(|s| s.id == "title-1").unwrap();
        assert_eq!(re3_source.title.as_ref(), Some(&updated));
        assert_eq!(
            re3_source.extra.get(WIDEVIDEO_SOURCE_PROPERTY).map(String::as_str),
            Some(title_producer_id.as_str()),
            "title edits keep the producer identity"
        );

        // Undo in the core model brings the original title back into the doc.
        engine3.undo("test").unwrap();
        let (out4, report4) = sync_engine(&out3, &engine3);
        assert_eq!(report4.sources_updated, 1);
        let re4 = import_kdenlive(&out4).unwrap().project;
        let re4_source = re4.bin.iter().find(|s| s.id == "title-1").unwrap();
        assert_eq!(re4_source.title.as_ref(), Some(&title));
    }

    /// Minimal one-track project whose only producer is an embedded native
    /// title carrying `xmldata`.
    fn title_only_project(xmldata: &str) -> String {
        let escaped = xmldata
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<mlt LC_NUMERIC=\"C\" version=\"7.43.0\" title=\"title-test\" producer=\"main_bin\">\n\
 <profile frame_rate_num=\"25\" frame_rate_den=\"1\" width=\"640\" height=\"360\" progressive=\"1\" sample_aspect_num=\"1\" sample_aspect_den=\"1\" display_aspect_num=\"16\" display_aspect_den=\"9\" colorspace=\"709\" description=\"640x360 25 fps\"/>\n\
 <producer id=\"producer0\" in=\"00:00:00.000\" out=\"00:00:01.960\">\n\
  <property name=\"length\">50</property><property name=\"eof\">pause</property><property name=\"resource\"/><property name=\"mlt_service\">kdenlivetitle</property><property name=\"xmldata\">{escaped}</property><property name=\"kdenlive:clipname\">Rich title</property><property name=\"kdenlive:id\">2</property><property name=\"kdenlive:clip_type\">2</property>\n\
 </producer>\n\
 <playlist id=\"main_bin\"><property name=\"xml_retain\">1</property></playlist>\n\
 <playlist id=\"playlist0\"><entry producer=\"producer0\" in=\"00:00:00.000\" out=\"00:00:01.960\"/></playlist>\n\
 <tractor id=\"tractor0\" in=\"00:00:00.000\" out=\"00:00:01.960\">\n\
  <property name=\"kdenlive:projectTractor\">1</property><property name=\"kdenlive:sequenceproperties.tracksCount\">1</property>\n\
  <track producer=\"playlist0\"/>\n\
 </tractor>\n\
</mlt>\n"
        )
    }

    #[test]
    fn imported_multi_item_and_styled_titles_stay_opaque_and_are_never_flattened() {
        let rich_doc = r#"<kdenlivetitle width="640" height="360" out="49" LC_NUMERIC="C">
 <item z-index="0" type="QGraphicsRectItem">
  <position x="10" y="10"><transform>1,0,0,0,1,0,0,0,1</transform></position>
  <content rect="0,0,600,80" brushcolor="255,0,0,255" brushstyle="solidPattern" pencolor="0,0,0,255" penwidth="0"/>
 </item>
 <item z-index="1" type="QGraphicsTextItem">
  <position x="100" y="120"><transform>1,0,0,0,1,0,0,0,1</transform></position>
  <content font-color="255,220,40,255" font-outline-color="0,0,0,255" font-pixel-size="56" font-italic="1" font-underline="0" font-weight="75" font="Arial" font-outline="2">Rich title</content>
 </item>
 <item z-index="2" type="QGraphicsTextItem">
  <position x="20" y="200"><transform>1,0,0,0,1,0,0,0,1</transform></position>
  <content font-color="255,255,255,255" font-pixel-size="24" font="DejaVu Sans" font-weight="50" font-italic="0" font-underline="0" font-outline="0">Subtitle</content>
 </item>
 <startviewport rect="0,0,640,360"/>
 <endviewport rect="0,0,640,360"/>
 <background color="0,40,120,255"/>
</kdenlivetitle>"#;
        let xml = title_only_project(rich_doc);
        let imported = import_kdenlive(&xml).unwrap();
        // Import warns explicitly and keeps the producer opaque instead of
        // turning it into an editable title source.
        let warning = imported
            .report
            .warnings
            .iter()
            .find(|w| w.contains("producer0") && w.contains("native title"))
            .unwrap_or_else(|| panic!("missing opaque-title warning: {:?}", imported.report.warnings));
        assert!(
            warning.contains("opaque")
                && warning.contains("preserved untouched")
                && (warning.contains("3 items") || warning.contains("background")),
            "{warning}"
        );
        assert!(
            imported.project.bin.iter().all(|s| s.title.is_none()),
            "rich title must not become an editable title source: {:?}",
            imported.project.bin
        );
        let track = &imported.project.sequence.tracks[0];
        let clip = &track.clips[0];
        assert_eq!(clip.source_id, None);
        assert_eq!(clip.resource.as_deref(), Some("mlt:producer0"));
        assert_eq!(clip.duration, Frame(50));

        // A no-op sync leaves the whole document canonically identical,
        // including the rich xmldata and the opaque clip reference.
        let engine = Engine::new(imported.project.clone()).unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert_eq!(report.sources_updated, 0);
        assert_eq!(report.clips_removed, 0);
        assert_eq!(
            canonicalize(&xml).unwrap(),
            canonicalize(&out).unwrap(),
            "opaque title changed on a no-op sync"
        );
        assert!(out.contains("Rich title") && out.contains("Arial") && out.contains("brushcolor"));

        // After an unrelated edit the opaque title producer, its xmldata and
        // the clip that references it are still untouched (never flattened).
        let mut engine2 = Engine::new(imported.project).unwrap();
        engine2
            .apply(Transaction::new(
                "add marker",
                "test",
                vec![Operation::AddMarker {
                    marker: Marker {
                        id: "marker-10".into(),
                        frame: Frame(10),
                        text: "note".into(),
                        color: None,
                        category: None,
                        duration: None,
                    },
                }],
            ))
            .unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(report2.sources_updated, 0);
        assert_eq!(report2.clips_removed, 0);
        assert!(out2.contains("Rich title"), "rich title text was lost");
        assert!(out2.contains("font=\"Arial\""), "styled text was flattened");
        assert!(out2.contains("brushcolor=\"255,0,0,255\""), "shape item was lost");
        assert!(out2.contains("color=\"0,40,120,255\""), "background was reset");
        assert!(out2.contains("producer=\"producer0\""));
        let rich_after = out2
            .split("name=\"xmldata\">")
            .nth(1)
            .and_then(|rest| rest.split("</property>").next())
            .unwrap();
        assert_eq!(
            rich_after,
            xml.split("name=\"xmldata\">")
                .nth(1)
                .and_then(|rest| rest.split("</property>").next())
                .unwrap(),
            "opaque xmldata was rewritten"
        );
        let re = import_kdenlive(&out2).unwrap();
        assert!(re.project.bin.iter().all(|s| s.title.is_none()));
        assert!(re
            .report
            .warnings
            .iter()
            .any(|w| w.contains("producer0") && w.contains("native title")));

        // A plain single-text-item title in the editable style is imported as
        // a title source (warning-free) and edits rewrite its xmldata.
        let plain = widevideo_core::Title {
            text: "Plain".into(),
            font_size: 40,
            color: "#ffdc28".into(),
        };
        let plain_doc = crate::title::title_xmldata(&plain, 640, 360, 50);
        let plain_xml = title_only_project(&plain_doc);
        let plain_imported = import_kdenlive(&plain_xml).unwrap();
        assert!(plain_imported
            .report
            .warnings
            .iter()
            .all(|w| !w.contains("producer0")), "{:?}", plain_imported.report.warnings);
        let source = &plain_imported.project.bin[0];
        assert_eq!(source.title.as_ref(), Some(&plain));
    }

    fn metadata_target<'a>(root: &XmlElement, bin: &'a [widevideo_core::Source]) -> &'a widevideo_core::Source {
        bin.iter()
            .find(|source| {
                let Some(mlt_id) = source.extra.get(WIDEVIDEO_SOURCE_PROPERTY) else {
                    return false;
                };
                root_el(root, "producer", mlt_id).is_some()
                    || root_el(root, "chain", mlt_id).is_some()
            })
            .expect("bin source backed by a producer/chain")
    }

    #[test]
    fn library_metadata_roundtrips_updates_in_place_and_reads_legacy_values() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let base_doc = XmlDocument::parse(&xml).unwrap();
        let target = metadata_target(&base_doc.root, &imported.project.bin);
        let source_id = target.id.clone();
        let mlt_id = target
            .extra
            .get(WIDEVIDEO_SOURCE_PROPERTY)
            .cloned()
            .unwrap();

        // Mark favorite + canonical keywords through the typed operation.
        let mut engine = Engine::new(imported.project.clone()).unwrap();
        engine
            .apply(Transaction::new(
                "mark library source",
                "human",
                vec![Operation::SetSourceMetadata {
                    source_id: source_id.clone(),
                    favorite: true,
                    keywords: vec![" Interview ".into(), "interview".into(), "B-Roll".into()],
                }],
            ))
            .unwrap();
        let (out, report) = sync_engine(&xml, &engine);
        assert!(report.sources_updated >= 1, "{report:?}");
        let doc = XmlDocument::parse(&out).unwrap();
        let producer = root_el(&doc.root, "producer", &mlt_id)
            .or_else(|| root_el(&doc.root, "chain", &mlt_id))
            .expect("existing producer kept");
        assert_eq!(producer.property(WIDEVIDEO_FAVORITE_PROPERTY), Some("1"));
        assert_eq!(producer.property(WIDEVIDEO_KEYWORDS_PROPERTY), Some("Interview, B-Roll"));
        // Existing producer updated in place: no new main_bin entry.
        assert_eq!(
            main_bin(&base_doc.root).unwrap().children_named("entry").count(),
            main_bin(&doc.root).unwrap().children_named("entry").count()
        );

        // Re-import sees the same metadata.
        let reimported = import_kdenlive(&out).unwrap();
        let re_source = reimported
            .project
            .bin
            .iter()
            .find(|s| s.id == source_id)
            .unwrap();
        let metadata = widevideo_core::source_metadata(re_source);
        assert!(metadata.favorite);
        assert_eq!(metadata.keywords, vec!["Interview", "B-Roll"]);

        // No-op sync of the materialised document stays canonically identical.
        let engine2 = Engine::new(reimported.project.clone()).unwrap();
        let (out2, report2) = sync_engine(&out, &engine2);
        assert_eq!(report2.sources_updated, 0);
        assert_eq!(
            canonicalize(&out).unwrap(),
            canonicalize(&out2).unwrap(),
            "library metadata no-op sync changed the document"
        );

        // Update in place: unmark favorite and change keywords to one entry.
        let mut engine2 = engine2;
        engine2
            .apply(Transaction::new(
                "change keywords",
                "human",
                vec![Operation::SetSourceMetadata {
                    source_id: source_id.clone(),
                    favorite: false,
                    keywords: vec!["Night".into()],
                }],
            ))
            .unwrap();
        let (out3, report3) = sync_engine(&out, &engine2);
        assert!(report3.sources_updated >= 1, "{report3:?}");
        let doc3 = XmlDocument::parse(&out3).unwrap();
        let producer3 = root_el(&doc3.root, "producer", &mlt_id)
            .or_else(|| root_el(&doc3.root, "chain", &mlt_id))
            .expect("existing producer kept after update");
        assert_eq!(producer3.property(WIDEVIDEO_FAVORITE_PROPERTY), None);
        assert_eq!(producer3.property(WIDEVIDEO_KEYWORDS_PROPERTY), Some("Night"));
        assert_eq!(
            main_bin(&doc.root).unwrap().children_named("entry").count(),
            main_bin(&doc3.root).unwrap().children_named("entry").count()
        );

        // Undo restores the previous metadata in the document too.
        engine2.undo("human").unwrap();
        let (out4, _) = sync_engine(&out3, &engine2);
        let doc4 = XmlDocument::parse(&out4).unwrap();
        let producer4 = root_el(&doc4.root, "producer", &mlt_id)
            .or_else(|| root_el(&doc4.root, "chain", &mlt_id))
            .unwrap();
        assert_eq!(producer4.property(WIDEVIDEO_FAVORITE_PROPERTY), Some("1"));
        assert_eq!(producer4.property(WIDEVIDEO_KEYWORDS_PROPERTY), Some("Interview, B-Roll"));
        assert_eq!(
            producer4
                .children_named("property")
                .filter(|p| p.attr("name") == Some(WIDEVIDEO_FAVORITE_PROPERTY)
                    || p.attr("name") == Some(WIDEVIDEO_KEYWORDS_PROPERTY))
                .count(),
            2,
            "undo must not duplicate metadata properties"
        );

        // Clearing all metadata removes both properties.
        engine2
            .apply(Transaction::new(
                "clear metadata",
                "human",
                vec![Operation::SetSourceMetadata {
                    source_id: source_id.clone(),
                    favorite: false,
                    keywords: Vec::new(),
                }],
            ))
            .unwrap();
        let (out5, _) = sync_engine(&out4, &engine2);
        let doc5 = XmlDocument::parse(&out5).unwrap();
        let producer5 = root_el(&doc5.root, "producer", &mlt_id)
            .or_else(|| root_el(&doc5.root, "chain", &mlt_id))
            .unwrap();
        assert_eq!(producer5.property(WIDEVIDEO_FAVORITE_PROPERTY), None);
        assert_eq!(producer5.property(WIDEVIDEO_KEYWORDS_PROPERTY), None);

        // Legacy/hand-edited values import leniently and a no-op sync keeps
        // the original spelling untouched.
        let legacy = out
            .replace(
                "<property name=\"widevideo:favorite\">1</property>",
                "<property name=\"widevideo:favorite\">true</property>",
            )
            .replace(
                "<property name=\"widevideo:keywords\">Interview, B-Roll</property>",
                "<property name=\"widevideo:keywords\"> interview ,INTERVIEW, b-roll </property>",
            );
        assert_ne!(legacy, out, "legacy substitutions did not apply");
        let legacy_import = import_kdenlive(&legacy).unwrap();
        let legacy_source = legacy_import
            .project
            .bin
            .iter()
            .find(|s| s.id == source_id)
            .unwrap();
        let legacy_meta = widevideo_core::source_metadata(legacy_source);
        assert!(legacy_meta.favorite);
        assert_eq!(legacy_meta.keywords, vec!["interview", "b-roll"]);
        let legacy_engine = Engine::new(legacy_import.project.clone()).unwrap();
        let (legacy_out, legacy_report) = sync_engine(&legacy, &legacy_engine);
        assert_eq!(legacy_report.sources_updated, 0);
        assert_eq!(
            canonicalize(&legacy).unwrap(),
            canonicalize(&legacy_out).unwrap()
        );
        // The import canonicalizes in memory even though sync leaves XML alone.
        assert_eq!(
            legacy_source.extra.get(WIDEVIDEO_FAVORITE_PROPERTY).map(String::as_str),
            Some("1")
        );
        assert_eq!(
            legacy_source.extra.get(WIDEVIDEO_KEYWORDS_PROPERTY).map(String::as_str),
            Some("interview, b-roll")
        );
    }
}
