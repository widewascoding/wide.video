//! Import a `.kdenlive` project into the typed wide.video model.
//!
//! The import is read-only and lossy in one direction only: the XML document
//! stays the source of truth for everything the typed model does not cover
//! (effects, transitions, Kdenlive UI state). `crate::sync` writes model edits
//! back into that same document, so import -> edit -> sync keeps all of it.

use crate::error::ProjectError;
use crate::xml::{XmlDocument, XmlElement};
use widevideo_core::{
    parse_keyframe_string, Clip, Effect, Frame, FrameRate, Marker, MarkerCategory, ParamValue,
    Profile, Project, Sequence, Source, TimeRange, Track, TrackKind, TrackMix, Transition,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Property written on a timeline tractor or playlist entry when the model id
/// differs from the id derived from Kdenlive's own fields.
pub const WIDEVIDEO_ID_PROPERTY: &str = "widevideo:id";
/// Property stored on bin sources to remember the MLT producer/chain id.
pub const WIDEVIDEO_SOURCE_PROPERTY: &str = "widevideo:producer";
/// Revision property stored on the sequence tractor.
pub const WIDEVIDEO_REVISION_PROPERTY: &str = "widevideo:revision";
/// Property on a timewarp producer written by wide.video, holding the clip id it
/// was created for. Timewarp producers without it are treated as opaque.
pub const WIDEVIDEO_TIMEWARP_PROPERTY: &str = "widevideo:timewarp";
/// Property on a timewarp producer written by wide.video, naming the XML
/// producer id it wraps. It disambiguates sources that share a resource.
pub const WIDEVIDEO_TIMEWARP_SOURCE_PROPERTY: &str = "widevideo:timewarp-source";
/// Optional display label on a timeline clip entry (`Clip::label`).
pub const WIDEVIDEO_LABEL_PROPERTY: &str = "widevideo:label";
/// Bin-source Library metadata keys (same names in `Source.extra` and XML).
pub use widevideo_core::{
    WIDEVIDEO_ADDED_PROPERTY, WIDEVIDEO_FAVORITE_PROPERTY, WIDEVIDEO_KEYWORDS_PROPERTY,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportReport {
    pub warnings: Vec<String>,
    pub tracks: usize,
    pub clips: usize,
    pub sources: usize,
    /// User effects (clip and track filters) imported into the typed model.
    #[serde(default)]
    pub effects: usize,
    /// Filters present in the XML that stay DOM-only (internal filters,
    /// non-user filters, and filters Kdenlive does not consider effects).
    pub ignored_filters: usize,
    /// Non-internal transitions that could not be mapped to timeline tracks.
    /// Timeline transitions are otherwise modelled in `sequence.transitions`;
    /// Kdenlive's internal (`internal_added`) mix/compositing transitions are
    /// always left in the DOM only.
    pub ignored_transitions: usize,
    /// True when bin-clip markers (`kdenlive:markers` on producers/sequences)
    /// are present; they are preserved in the DOM but not modelled. Timeline
    /// markers (Kdenlive's `sequenceproperties.guides`) are modelled.
    pub ignored_markers: bool,
}

#[derive(Debug, Clone)]
pub struct Imported {
    pub project: Project,
    pub report: ImportReport,
}

impl Imported {
    pub fn from_xml(xml: &str) -> Result<Self, ProjectError> {
        let doc = XmlDocument::parse(xml)?;
        let analysis = analyze_document(&doc)?;
        Ok(Self {
            project: analysis.project,
            report: analysis.report,
        })
    }
}

/// Import a `.kdenlive` project string into the typed model.
pub fn import_kdenlive(xml: &str) -> Result<Imported, ProjectError> {
    Imported::from_xml(xml)
}

/// Where each model object lives in the originating XML document.
#[derive(Debug, Clone, Default)]
pub(crate) struct Layout {
    /// Wrapper tractor (`kdenlive:projectTractor=1`) when the sequence is nested.
    pub wrapper_tractor: Option<String>,
    pub sequence_tractor: String,
    pub tracks: Vec<TrackLayout>,
    /// Keyed by model clip id.
    pub clips: HashMap<String, ClipLayout>,
    /// Next unused numeric `kdenlive:id` for new timeline clips.
    pub next_kdenlive_id: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct TrackLayout {
    pub model_id: String,
    /// Timeline tractor id (or the playlist id for wrapper-less tracks).
    pub mlt_tractor: String,
    pub playlists: Vec<String>,
    pub primary_playlist: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ClipLayout {
    pub track_id: String,
    pub clip_id: String,
    /// Index among `<entry>` elements of the primary playlist.
    pub entry_index: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Analysis {
    pub project: Project,
    pub report: ImportReport,
    pub layout: Layout,
}

pub(crate) fn analyze_document(doc: &XmlDocument) -> Result<Analysis, ProjectError> {
    let root = &doc.root;
    if root.name != "mlt" {
        return Err(ProjectError::UnexpectedRoot(root.name.clone()));
    }
    let mut warnings: Vec<String> = Vec::new();

    let rate = profile_rate(root, &mut warnings)?;
    let profile = build_profile(root, rate);
    let doc_props = main_bin_doc_properties(root);

    let tractor_nodes: Vec<&XmlElement> = root.children_named("tractor").collect();
    let tractors_by_id: HashMap<&str, &XmlElement> = tractor_nodes
        .iter()
        .filter_map(|t| t.attr("id").map(|id| (id, *t)))
        .collect();
    let playlists_by_id: HashMap<&str, &XmlElement> = root
        .children_named("playlist")
        .filter_map(|p| p.attr("id").map(|id| (id, p)))
        .collect();
    let producer_nodes: Vec<&XmlElement> = root
        .child_elements()
        .filter(|el| el.name == "producer" || el.name == "chain")
        .collect();

    // --- locate the sequence tractor (direct or wrapped by projectTractor) ---
    let referenced: HashSet<&str> = tractor_nodes
        .iter()
        .flat_map(|t| t.children_named("track"))
        .filter_map(|tr| tr.attr("producer"))
        .collect();
    let top = tractor_nodes
        .iter()
        .rev()
        .find(|t| t.property("kdenlive:projectTractor") == Some("1"))
        .copied()
        .or_else(|| {
            tractor_nodes
                .iter()
                .rev()
                .find(|t| {
                    t.attr("id").is_some_and(|id| !referenced.contains(id))
                        && (t.property("kdenlive:sequenceproperties.tracksCount").is_some()
                            || t.property("kdenlive:sequenceproperties.activeTrack").is_some())
                })
                .copied()
        })
        .or_else(|| {
            tractor_nodes
                .iter()
                .rev()
                .find(|t| t.attr("id").is_some_and(|id| !referenced.contains(id)))
                .copied()
        })
        .or_else(|| tractor_nodes.last().copied())
        .ok_or_else(|| {
            ProjectError::Bridge("project contains no <tractor>; not a Kdenlive timeline".into())
        })?;

    let top_tracks: Vec<&XmlElement> = top.children_named("track").collect();
    let wrapped = if top_tracks.len() == 1 {
        top_tracks[0]
            .attr("producer")
            .and_then(|p| tractors_by_id.get(p).copied())
    } else {
        None
    };
    let (wrapper_tractor, sequence) = match wrapped {
        Some(seq) => (Some(top), seq),
        None => (None, top),
    };
    let sequence_tractor = sequence
        .attr("id")
        .ok_or_else(|| ProjectError::Bridge("timeline tractor has no id".into()))?
        .to_string();

    // --- project-level properties ---
    let seq_props = prefixed_properties(sequence, "kdenlive:sequenceproperties.");
    let project_id = doc_props
        .get("documentid")
        .cloned()
        .or_else(|| doc_props.get("uuid").cloned())
        .or_else(|| seq_props.get("documentuuid").cloned())
        .or_else(|| nonempty(sequence.property(WIDEVIDEO_ID_PROPERTY)).map(str::to_string))
        .unwrap_or_else(|| "project".into());
    let name = nonempty(sequence.property("kdenlive:clipname"))
        .or_else(|| nonempty(root.attr("title")))
        .unwrap_or("Untitled")
        .to_string();
    let revision = sequence
        .property(WIDEVIDEO_REVISION_PROPERTY)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let zone = {
        let zi = seq_props
            .get("zonein")
            .or_else(|| doc_props.get("zonein"))
            .and_then(|v| v.trim().parse::<i64>().ok());
        let zo = seq_props
            .get("zoneout")
            .or_else(|| doc_props.get("zoneout"))
            .and_then(|v| v.trim().parse::<i64>().ok());
        match (zi, zo) {
            (Some(a), Some(b)) if a >= 0 && b >= a => Some(TimeRange::new(Frame(a), Frame(b - a + 1))),
            _ => None,
        }
    };

    // --- media sources ---
    let mut bin: Vec<Source> = Vec::new();
    let mut producer_to_source: HashMap<String, String> = HashMap::new();
    let mut used_source_ids: HashSet<String> = HashSet::new();
    let mut resource_to_source: HashMap<String, String> = HashMap::new();
    // Timewarp producers wrap a media resource for a per-clip speed change.
    // They are not bin sources themselves: resolve each one to the wrapped
    // bin source after the bin loop has recorded every source's resource.
    let mut timewarp_nodes: Vec<(String, f64, String, Option<String>, Option<String>)> = Vec::new();
    for el in &producer_nodes {
        let Some(mlt_id) = el.attr("id") else { continue };
        if el.property("mlt_service") != Some("timewarp") {
            continue;
        }
        if let Some((speed, resource)) = read_timewarp_producer(el) {
            timewarp_nodes.push((
                mlt_id.to_string(),
                speed,
                resource,
                el.property(WIDEVIDEO_TIMEWARP_SOURCE_PROPERTY).map(str::to_string),
                el.property("kdenlive:id").map(str::to_string),
            ));
        }
    }
    let timewarp_ids: HashSet<&str> = timewarp_nodes.iter().map(|(id, ..)| id.as_str()).collect();
    for el in &producer_nodes {
        let Some(mlt_id) = el.attr("id") else { continue };
        if timewarp_ids.contains(mlt_id) {
            continue;
        }
        if is_non_media_producer(el) {
            if let Some(reason) = opaque_native_title_reason(el) {
                warnings.push(format!(
                    "producer '{mlt_id}' is a native title that cannot be edited as plain text ({reason}); kept opaque and preserved untouched"
                ));
            }
            continue;
        }
        let wide_id = nonempty(el.property(WIDEVIDEO_ID_PROPERTY)).map(str::to_string);
        let kd = nonempty(el.property("kdenlive:id")).map(str::to_string);
        let base = match (&wide_id, &kd) {
            (Some(v), _) => v.clone(),
            (None, Some(v)) => format!("s{}", v.trim()),
            (None, None) => format!("src-{mlt_id}"),
        };
        let id = unique_id(&base, &mut used_source_ids);
        let length = el
            .property("length")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .map(Frame)
            .or_else(|| {
                el.attr("out")
                    .and_then(|o| parse_frame_attr(o, rate).ok())
                    .map(|o| o + Frame(1))
            });
        let mut extra = BTreeMap::new();
        extra.insert(WIDEVIDEO_SOURCE_PROPERTY.to_string(), mlt_id.to_string());
        let favorite = el
            .property(WIDEVIDEO_FAVORITE_PROPERTY)
            .map(|raw| {
                let value = raw.trim();
                value == "1" || value.eq_ignore_ascii_case("true")
            })
            .unwrap_or(false);
        if favorite {
            extra.insert(WIDEVIDEO_FAVORITE_PROPERTY.to_string(), "1".to_string());
        }
        if let Some(raw) = el.property(WIDEVIDEO_KEYWORDS_PROPERTY) {
            let keywords = widevideo_core::parse_keywords(raw);
            if !keywords.is_empty() {
                extra.insert(
                    WIDEVIDEO_KEYWORDS_PROPERTY.to_string(),
                    widevideo_core::encode_keywords(&keywords),
                );
            }
        }
        if let Some(raw) = el.property(WIDEVIDEO_ADDED_PROPERTY) {
            let value = raw.trim();
            if !value.is_empty() {
                extra.insert(WIDEVIDEO_ADDED_PROPERTY.to_string(), value.to_string());
            }
        }
        let service = el
            .property_owned("mlt_service")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| el.name.clone());
        let title = if service == widevideo_core::MLT_TITLE_SERVICE {
            el.property_owned("xmldata")
                .and_then(|xml| crate::title::parse_title_xmldata(&xml))
        } else {
            None
        };
        let resource = el.property_owned("resource").unwrap_or_default();
        if !resource.trim().is_empty() {
            resource_to_source
                .entry(resource.clone())
                .or_insert_with(|| id.clone());
        }
        bin.push(Source {
            id: id.clone(),
            service,
            resource,
            length,
            caption: nonempty(el.property("kdenlive:clipname")).map(str::to_string),
            hash: nonempty(el.property("kdenlive:file_hash")).map(str::to_string),
            extra,
            title,
        });
        producer_to_source.insert(mlt_id.to_string(), id);
    }

    // Map each timewarp producer to the bin source it wraps and remember its
    // speed; clips referencing it import with that speed and the underlying
    // source (playlist entry in/out are already in timewarp frames).
    let mut timewarp_speeds: HashMap<String, f64> = HashMap::new();
    for (tw_id, speed, resource, explicit_source, tw_kdenlive_id) in &timewarp_nodes {
        // Prefer the exact wrapped producer recorded by wide.video when present;
        // otherwise match by resource, preferring a source with the same
        // Kdenlive bin id when several sources share a resource string.
        let matched = explicit_source
            .as_deref()
            .and_then(|mlt| producer_to_source.get(mlt).cloned())
            .or_else(|| {
                let candidates: Vec<&Source> = bin
                    .iter()
                    .filter(|s| s.resource == *resource || s.resource.eq_ignore_ascii_case(resource))
                    .collect();
                if let Some(kd) = tw_kdenlive_id {
                    let by_kd = candidates.iter().find(|s| {
                        s.extra
                            .get(WIDEVIDEO_SOURCE_PROPERTY)
                            .and_then(|mlt| {
                                producer_nodes
                                    .iter()
                                    .find(|el| el.attr("id") == Some(mlt.as_str()))
                            })
                            .and_then(|el| el.property("kdenlive:id"))
                            == Some(kd.as_str())
                    });
                    if let Some(source) = by_kd {
                        return Some(source.id.clone());
                    }
                }
                candidates.first().map(|s| s.id.clone())
            })
            .or_else(|| resource_to_source.get(resource).cloned());
        match matched {
            Some(source_id) => {
                producer_to_source.insert(tw_id.clone(), source_id);
                timewarp_speeds.insert(tw_id.clone(), *speed);
            }
            None => warnings.push(format!(
                "timewarp producer '{tw_id}' wraps resource '{resource}' that is not in the project bin; kept opaque"
            )),
        }
    }

    // --- timeline tracks ---
    let mut tracks: Vec<Track> = Vec::new();
    let mut track_mix: BTreeMap<String, TrackMix> = BTreeMap::new();
    let mut track_layouts: Vec<TrackLayout> = Vec::new();
    let mut clip_layouts: HashMap<String, ClipLayout> = HashMap::new();
    let mut used_clip_ids: HashSet<String> = HashSet::new();
    let mut used_effect_ids: HashSet<String> = HashSet::new();
    let mut audio_ordinal = 0usize;
    let mut video_ordinal = 0usize;
    let mut next_kdenlive_id: i64 = 0;

    for tr in sequence.children_named("track") {
        let Some(prod_id) = tr.attr("producer") else { continue };
        let track_tractor = tractors_by_id.get(prod_id).copied();
        if is_black_track(prod_id, track_tractor, tr, &producer_nodes) {
            continue;
        }
        let kind = infer_track_kind(prod_id, track_tractor, tr);
        let ordinal = match kind {
            TrackKind::Audio => {
                audio_ordinal += 1;
                audio_ordinal
            }
            TrackKind::Video => {
                video_ordinal += 1;
                video_ordinal
            }
        };
        let derived_id = format!(
            "{}{}",
            if kind == TrackKind::Audio { "a" } else { "v" },
            ordinal
        );
        let widevideo_track_id = track_tractor
            .and_then(|t| child_property_nonempty(t, WIDEVIDEO_ID_PROPERTY))
            .map(str::to_string);
        let track_id = widevideo_track_id.clone().unwrap_or_else(|| derived_id.clone());
        let default_name = format!(
            "{} {ordinal}",
            if kind == TrackKind::Audio { "Audio" } else { "Video" }
        );
        let name = track_tractor
            .and_then(|t| child_property_nonempty(t, "kdenlive:trackname"))
            .map(str::to_string)
            .unwrap_or(default_name);
        let height = track_tractor
            .and_then(|t| t.property("kdenlive:trackheight"))
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(67);

        let mut playlist_ids = Vec::new();
        collect_playlist_ids(prod_id, &tractors_by_id, &playlists_by_id, &mut playlist_ids, 0);
        let non_empty: Vec<String> = playlist_ids
            .iter()
            .filter(|id| {
                playlists_by_id
                    .get(id.as_str())
                    .is_some_and(|p| p.children_named("entry").next().is_some())
            })
            .cloned()
            .collect();
        if non_empty.len() > 1 {
            warnings.push(format!(
                "track {track_id} has {} playlists with entries; only the first was imported",
                non_empty.len()
            ));
        }
        let primary_playlist = non_empty
            .first()
            .cloned()
            .or_else(|| playlist_ids.first().cloned());
        let Some(primary_playlist) = primary_playlist else {
            warnings.push(format!("track {track_id} has no playlist; skipped"));
            continue;
        };

        let mut clips: Vec<Clip> = Vec::new();
        let mut position = Frame::ZERO;
        let mut entry_index = 0usize;
        if let Some(playlist_el) = playlists_by_id.get(primary_playlist.as_str()) {
            for child in playlist_el.child_elements() {
                match child.name.as_str() {
                    "blank" => {
                        let attr = child.attr("length").unwrap_or("0");
                        let length = parse_length_frames(attr, rate)?;
                        position = position + length;
                    }
                    "entry" => {
                        let producer = child.attr("producer").unwrap_or_default().to_string();
                        let in_frame = match child.attr("in") {
                            Some(c) => parse_frame_attr(c, rate)?,
                            None => Frame::ZERO,
                        };
                        let Some(out_attr) = child.attr("out") else {
                            warnings.push(format!(
                                "track {track_id}: entry for producer {producer} has no out attribute; skipped"
                            ));
                            entry_index += 1;
                            continue;
                        };
                        let out_frame = parse_frame_attr(out_attr, rate)?;
                        let duration = out_frame - in_frame + Frame(1);
                        if duration <= Frame::ZERO {
                            warnings.push(format!(
                                "track {track_id}: entry for producer {producer} has non-positive duration; skipped"
                            ));
                            entry_index += 1;
                            continue;
                        }
                        let kd = child
                            .property("kdenlive:id")
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        if let Some(n) = kd.as_deref().and_then(|k| k.parse::<i64>().ok()) {
                            next_kdenlive_id = next_kdenlive_id.max(n);
                        }
                        let base = match child_property_nonempty(child, WIDEVIDEO_ID_PROPERTY) {
                            Some(id) => id.to_string(),
                            None => match &kd {
                                Some(k) => format!("c{k}"),
                                None => format!("{track_id}-clip{}", entry_index + 1),
                            },
                        };
                        let clip_id = unique_id(&base, &mut used_clip_ids);
                        let source_id = producer_to_source.get(&producer).cloned();
                        if source_id.is_none() {
                            warnings.push(format!(
                                "clip {clip_id} references '{producer}', which is not a media source (nested sequence or generator)"
                            ));
                        }
                        let effects = import_effects(
                            child,
                            rate,
                            in_frame,
                            &mut used_effect_ids,
                            &mut warnings,
                            &format!("clip {clip_id}"),
                        );
                        let speed = timewarp_speeds.get(&producer).copied().unwrap_or(1.0);
                        clips.push(Clip {
                            id: clip_id.clone(),
                            source_id,
                            resource: producer_to_source
                                .contains_key(&producer)
                                .then_some(())
                                .map_or(Some(format!("mlt:{producer}")), |_| None),
                            start: position,
                            duration,
                            source_in: in_frame,
                            speed,
                            effects,
                            label: child_property_nonempty(child, WIDEVIDEO_LABEL_PROPERTY)
                                .map(str::to_string),
                            color: None,
                        });
                        clip_layouts.insert(
                            clip_id.clone(),
                            ClipLayout {
                                track_id: track_id.clone(),
                                clip_id,
                                entry_index,
                            },
                        );
                        position = position + duration;
                        entry_index += 1;
                    }
                    _ => {}
                }
            }
        }

        let state = read_track_state(
            track_tractor,
            &playlist_ids,
            &playlists_by_id,
            kind,
        );
        track_layouts.push(TrackLayout {
            model_id: track_id.clone(),
            mlt_tractor: prod_id.to_string(),
            playlists: playlist_ids,
            primary_playlist,
        });
        let effects = match track_tractor {
            Some(tractor) => import_effects(
                tractor,
                rate,
                Frame::ZERO,
                &mut used_effect_ids,
                &mut warnings,
                &format!("track {track_id}"),
            ),
            None => Vec::new(),
        };
        let mix = import_track_mix(track_tractor);
        if !mix.is_default() {
            track_mix.insert(track_id.clone(), mix);
        }
        tracks.push(Track {
            id: track_id,
            kind,
            name,
            muted: state.0,
            hidden: state.1,
            locked: state.2,
            height,
            clips,
            effects,
        });
    }

    // --- timeline transitions (Kdenlive compositions on the sequence tractor) ---
    let mut transitions: Vec<Transition> = Vec::new();
    let mut used_transition_ids: HashSet<String> = HashSet::new();
    let mut modelled_transitions = 0usize;
    let seq_refs: Vec<&str> = sequence
        .children_named("track")
        .filter_map(|t| t.attr("producer"))
        .collect();
    let ref_to_track: HashMap<&str, &str> = track_layouts
        .iter()
        .map(|tl| (tl.mlt_tractor.as_str(), tl.model_id.as_str()))
        .collect();
    for (index, tr) in sequence.children_named("transition").enumerate() {
        if is_internal_transition(tr) {
            continue;
        }
        let Some(service) = tr
            .property("mlt_service")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            warnings.push(format!(
                "transition {} has no mlt_service; skipped",
                tr.attr("id").unwrap_or("?")
            ));
            continue;
        };
        let ref_track = |attr: &str| -> Option<Option<&str>> {
            let idx = tr
                .property(attr)
                .and_then(|v| v.trim().parse::<usize>().ok())?;
            let producer = seq_refs.get(idx)?;
            Some(ref_to_track.get(producer).copied())
        };
        let Some(from) = ref_track("a_track") else {
            warnings.push(format!(
                "transition {} has an unresolved a_track; skipped",
                tr.attr("id").unwrap_or("?")
            ));
            continue;
        };
        let to = ref_track("b_track").and_then(|t| t);
        let Some(to_track) = to else {
            warnings.push(format!(
                "transition {} does not target a timeline track; skipped",
                tr.attr("id").unwrap_or("?")
            ));
            continue;
        };
        let base = child_property_nonempty(tr, WIDEVIDEO_ID_PROPERTY)
            .map(str::to_string)
            .or_else(|| tr.attr("id").map(str::to_string))
            .unwrap_or_else(|| format!("transition-{}", index + 1));
        let id = unique_id(&base, &mut used_transition_ids);
        let mut params = BTreeMap::new();
        for prop in tr.children_named("property") {
            let Some(name) = prop.attr("name") else { continue };
            if matches!(
                name,
                "a_track" | "b_track" | "mlt_service" | "disable" | "internal_added" | WIDEVIDEO_ID_PROPERTY
            ) {
                continue;
            }
            let text = prop.text();
            // Keep the original text unless it is the canonical spelling of a
            // number, so typed numeric params round-trip byte-for-byte.
            let value = match text.trim().parse::<f64>() {
                Ok(number)
                    if number.is_finite()
                        && canonical_number_text(number) == text =>
                {
                    ParamValue::Number(number)
                }
                _ => ParamValue::Text(text),
            };
            params.insert(name.to_string(), value);
        }
        let disabled = tr
            .property("disable")
            .map(|v| !matches!(v.trim(), "" | "0"))
            .unwrap_or(false);
        transitions.push(Transition {
            id,
            service: service.to_string(),
            from_track: from.map(str::to_string),
            to_track: to_track.to_string(),
            params,
            disabled,
        });
        modelled_transitions += 1;
    }

    // --- timeline markers and their categories (Kdenlive's guide model) ---
    let marker_categories =
        parse_marker_categories(doc_props.get("guidesCategories").map(String::as_str), &mut warnings);
    let markers = parse_timeline_markers(
        seq_props.get("guides").map(String::as_str),
        &marker_categories,
        &mut warnings,
    );

    // --- reference counts for things we preserve but do not model yet ---
    let modelled_effects: usize = tracks
        .iter()
        .map(|t| t.effects.len() + t.clips.iter().map(|c| c.effects.len()).sum::<usize>())
        .sum();
    let ignored_filters = count_descendants(root, "filter").saturating_sub(modelled_effects);
    let ignored_transitions =
        count_user_transitions(root).saturating_sub(modelled_transitions);
    let ignored_markers = root
        .children_named("producer")
        .chain(root.children_named("chain"))
        .chain(root.children_named("tractor"))
        .any(|el| {
            el.property("kdenlive:markers")
                .is_some_and(|v| !is_empty_json_array(v))
        });
    if ignored_filters > 0 {
        warnings.push(format!(
            "{ignored_filters} filter(s) are preserved in the XML but are not part of the typed model"
        ));
    }
    if ignored_transitions > 0 {
        warnings.push(format!(
            "{ignored_transitions} transition(s) could not be mapped to timeline tracks and are preserved in the XML only"
        ));
    }
    if ignored_markers {
        warnings.push(
            "bin-clip markers are preserved in the XML but are not part of the typed model yet".into(),
        );
    }

    let report = ImportReport {
        tracks: tracks.len(),
        clips: tracks.iter().map(|t| t.clips.len()).sum(),
        sources: bin.len(),
        effects: modelled_effects,
        ignored_filters,
        ignored_transitions,
        ignored_markers,
        warnings,
    };
    let project = Project {
        id: project_id,
        name,
        profile,
        revision,
        zone,
        settings: BTreeMap::new(),
        bin,
        sequence: Sequence {
            id: "main".into(),
            tracks,
            transitions,
        },
        markers,
        marker_categories,
        guides: Vec::new(),
        track_mix,
    };
    project.validate()?;

    let layout = Layout {
        wrapper_tractor: wrapper_tractor.and_then(|t| t.attr("id")).map(str::to_string),
        sequence_tractor,
        tracks: track_layouts,
        clips: clip_layouts,
        next_kdenlive_id: next_kdenlive_id + 1,
    };
    Ok(Analysis {
        project,
        report,
        layout,
    })
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

fn child_property_nonempty<'a>(el: &'a XmlElement, name: &str) -> Option<&'a str> {
    nonempty(el.property(name))
}

/// Returns `base`, or `base-2`, `base-3`, ... on collision.
pub(crate) fn unique_id(base: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}-{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

fn is_empty_json_array(text: &str) -> bool {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    compact.is_empty() || compact == "[]" || compact == "{}"
}

/// Parse `kdenlive:docproperties.guidesCategories`. A missing property means
/// Kdenlive's built-in nine categories; a present but unparseable property
/// also falls back to the defaults (with a warning) and is left untouched in
/// the XML unless the model's categories change.
fn parse_marker_categories(raw: Option<&str>, warnings: &mut Vec<String>) -> Vec<MarkerCategory> {
    let Some(raw) = nonempty(raw) else {
        return MarkerCategory::defaults();
    };
    let items = match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Array(items)) => items,
        _ => {
            warnings.push(
                "kdenlive:docproperties.guidesCategories is not a JSON array; using default marker categories".into(),
            );
            return MarkerCategory::defaults();
        }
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
    categories
}

fn marker_category_for_type(categories: &[MarkerCategory], type_index: i64) -> (String, String) {
    if let Some(found) = categories.iter().find(|c| c.index == type_index) {
        return (found.name.clone(), found.color.clone());
    }
    // Kdenlive recovers unknown types by wrapping modulo 9.
    let effective = type_index.rem_euclid(9);
    if let Some(found) = categories.iter().find(|c| c.index == effective) {
        return (found.name.clone(), found.color.clone());
    }
    if let Some(default) = MarkerCategory::default_at(effective) {
        return (default.name, default.color);
    }
    ("Category 1".into(), "#9b59b6".into())
}

/// Parse `kdenlive:sequenceproperties.guides` JSON into timeline markers.
/// Entries without an integer `pos` are skipped with a warning; a `widevideo:id`
/// key written by wide.video keeps model ids stable across saves.
fn parse_timeline_markers(
    raw: Option<&str>,
    categories: &[MarkerCategory],
    warnings: &mut Vec<String>,
) -> Vec<Marker> {
    let Some(raw) = nonempty(raw) else {
        return Vec::new();
    };
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() || compact == "[]" {
        return Vec::new();
    }
    let items = match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Array(items)) => items,
        _ => {
            warnings.push(
                "kdenlive:sequenceproperties.guides is not a JSON array; markers were left as-is in the XML".into(),
            );
            return Vec::new();
        }
    };
    let mut markers = Vec::new();
    let mut used_ids = HashSet::new();
    let mut used_frames = HashSet::new();
    for (i, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            warnings.push(format!("marker entry {i} is not an object; skipped"));
            continue;
        };
        let Some(pos) = obj.get("pos").and_then(|v| v.as_i64()) else {
            warnings.push(format!("marker entry {i} has no integer 'pos'; skipped"));
            continue;
        };
        if pos < 0 {
            warnings.push(format!("marker entry {i} has a negative position; skipped"));
            continue;
        }
        if !used_frames.insert(pos) {
            warnings.push(format!(
                "marker entry {i} duplicates the position {pos}; skipped (Kdenlive keys markers by position)"
            ));
            continue;
        }
        let text = obj
            .get("comment")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let type_index = obj.get("type").and_then(|v| v.as_i64()).unwrap_or(0);
        let duration = obj
            .get("duration")
            .and_then(|v| v.as_i64())
            .filter(|d| *d > 0)
            .map(Frame);
        let (category, color) = marker_category_for_type(categories, type_index);
        let base_id = obj
            .get("widevideo:id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("marker-{pos}"));
        let id = unique_id(&base_id, &mut used_ids);
        markers.push(Marker {
            id,
            frame: Frame(pos),
            text,
            color: Some(color),
            category: Some(category),
            duration,
        });
    }
    markers
}

fn collect_playlist_ids(
    producer: &str,
    tractors: &HashMap<&str, &XmlElement>,
    playlists: &HashMap<&str, &XmlElement>,
    out: &mut Vec<String>,
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    if playlists.contains_key(producer) {
        if !out.iter().any(|id| id == producer) {
            out.push(producer.to_string());
        }
        return;
    }
    if let Some(tractor) = tractors.get(producer) {
        for tr in tractor.children_named("track") {
            if let Some(child) = tr.attr("producer") {
                collect_playlist_ids(child, tractors, playlists, out, depth + 1);
            }
        }
    }
}

fn is_black_track(
    producer: &str,
    tractor: Option<&XmlElement>,
    track_ref: &XmlElement,
    producer_nodes: &[&XmlElement],
) -> bool {
    if tractor.is_some() {
        return false;
    }
    if producer == "black_track" || producer.starts_with("black") {
        return true;
    }
    if track_ref.attr("hide") == Some("both") {
        return true;
    }
    producer_nodes.iter().any(|el| {
        el.attr("id") == Some(producer)
            && (el.property("kdenlive:playlistid") == Some("black_track")
                || (el.property("mlt_service") == Some("color")
                    && el.property("resource").map(str::trim) == Some("black")))
    })
}

fn infer_track_kind(producer: &str, tractor: Option<&XmlElement>, track_ref: &XmlElement) -> TrackKind {
    if let Some(tractor) = tractor {
        if tractor.property("kdenlive:audio_track") == Some("1") {
            return TrackKind::Audio;
        }
        let nested: Vec<&XmlElement> = tractor.children_named("track").collect();
        if !nested.is_empty() && nested.iter().all(|tr| tr.attr("hide") == Some("video")) {
            return TrackKind::Audio;
        }
        return TrackKind::Video;
    }
    let _ = producer;
    if track_ref.attr("hide") == Some("video") {
        TrackKind::Audio
    } else {
        TrackKind::Video
    }
}

/// Read a `timewarp` producer's speed and wrapped resource. Returns `None`
/// when the speed is missing, non-finite or outside MLT's 0.01..=20 range, or
/// when no wrapped resource can be found.
fn read_timewarp_producer(el: &XmlElement) -> Option<(f64, String)> {
    if el.property("mlt_service").map(str::trim) != Some("timewarp") {
        return None;
    }
    let resource = el
        .property_owned("warp_resource")
        .filter(|r| !r.trim().is_empty())
        .or_else(|| {
            el.property("resource")
                .and_then(|r| r.split_once(':').map(|(_, rest)| rest.to_string()))
                .filter(|r| !r.trim().is_empty())
        })?;
    let speed = el
        .property("warp_speed")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .or_else(|| {
            el.property("resource")
                .and_then(|r| r.split_once(':'))
                .and_then(|(speed, _)| speed.trim().parse::<f64>().ok())
        })?;
    if !speed.is_finite() || !(0.01..=20.0).contains(&speed) {
        return None;
    }
    let speed = if (speed - 1.0).abs() < 1e-9 { 1.0 } else { speed };
    Some((speed, resource))
}

fn is_non_media_producer(el: &XmlElement) -> bool {
    let service = el.property("mlt_service").unwrap_or("").trim();
    let resource = el.property("resource").unwrap_or("").trim();
    if service == "color" {
        return true;
    }
    if matches!(resource, "black" | "colour" | "color") {
        return true;
    }
    if let Some(pid) = el.property("kdenlive:playlistid") {
        if pid == "black_track" || pid.starts_with("black") {
            return true;
        }
    }
    // A native title without an editable plain-text title document and no
    // file resource cannot be represented as title source fields; leave it
    // as an opaque generator so clips reference it through `mlt:<id>` with a
    // warning and editing can never flatten it.
    if service == widevideo_core::MLT_TITLE_SERVICE && resource.is_empty() {
        return opaque_native_title_reason(el).is_some();
    }
    false
}

/// Reason an embedded native title (`kdenlivetitle`, no file resource) cannot
/// be represented by the editable `Title` model. `None` when the producer is
/// not such a title or its document is plain single-text-item and editable.
fn opaque_native_title_reason(el: &XmlElement) -> Option<String> {
    if el.property("mlt_service") != Some(widevideo_core::MLT_TITLE_SERVICE) {
        return None;
    }
    if !el.property("resource").unwrap_or("").trim().is_empty() {
        return None;
    }
    let xmldata = el.property_owned("xmldata").unwrap_or_default();
    crate::title::parse_editable_title(&xmldata).err()
}

fn prefixed_properties(el: &XmlElement, prefix: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for prop in el.children_named("property") {
        if let Some(name) = prop.attr("name") {
            if let Some(rest) = name.strip_prefix(prefix) {
                out.insert(rest.to_string(), prop.text());
            }
        }
    }
    out
}

fn main_bin_doc_properties(root: &XmlElement) -> BTreeMap<String, String> {
    let Some(main_bin) = root.children_named("playlist").find(|p| p.attr("id") == Some("main_bin")) else {
        return BTreeMap::new();
    };
    prefixed_properties(main_bin, "kdenlive:docproperties.")
}

fn profile_rate(root: &XmlElement, warnings: &mut Vec<String>) -> Result<FrameRate, ProjectError> {
    let Some(p) = root.child("profile") else {
        return Err(ProjectError::Bridge("project has no <profile>".into()));
    };
    let num = p.attr("frame_rate_num").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let den = p.attr("frame_rate_den").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let rate = FrameRate::new(num, den)
        .map_err(|_| ProjectError::Bridge(format!("profile has invalid frame rate {num}/{den}")))?;
    if p.attr("width").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) == 0
        || p.attr("height").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) == 0
    {
        warnings.push("profile has zero width or height".into());
    }
    Ok(rate)
}

fn build_profile(root: &XmlElement, frame_rate: FrameRate) -> Profile {
    let p = root.child("profile");
    let attr_u32 = |name: &str, default: u32| {
        p.and_then(|el| el.attr(name))
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(default)
    };
    Profile {
        width: attr_u32("width", 0),
        height: attr_u32("height", 0),
        frame_rate,
        progressive: p.and_then(|el| el.attr("progressive")) != Some("0"),
        sample_aspect_num: attr_u32("sample_aspect_num", 1),
        sample_aspect_den: attr_u32("sample_aspect_den", 1),
        display_aspect_num: attr_u32("display_aspect_num", 16),
        display_aspect_den: attr_u32("display_aspect_den", 9),
        colorspace: attr_u32("colorspace", 709),
        description: p
            .and_then(|el| el.attr("description"))
            .map(str::to_string)
            .filter(|s| !s.is_empty()),
    }
}

pub(crate) fn parse_frame_attr(attr: &str, rate: FrameRate) -> Result<Frame, ProjectError> {
    let text = attr.trim();
    if text.contains(':') {
        rate.mlt_clock_to_frame(text)
            .map_err(|e| ProjectError::Bridge(format!("invalid clock value '{text}': {e}")))
    } else {
        text.parse::<i64>()
            .map(Frame)
            .map_err(|_| ProjectError::Bridge(format!("invalid frame value '{text}'")))
    }
}

fn parse_length_frames(attr: &str, rate: FrameRate) -> Result<Frame, ProjectError> {
    parse_frame_attr(attr, rate)
}

fn count_descendants(el: &XmlElement, name: &str) -> usize {
    el.child_elements()
        .map(|child| usize::from(child.name == name) + count_descendants(child, name))
        .sum()
}

/// How a numeric transition/effect param is written back to XML.
pub(crate) fn canonical_number_text(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}

/// Kdenlive marks mix/compositing transitions it added itself with a non-zero
/// `internal_added` property (237 for normal tracks). Those are runtime
/// plumbing, not user compositions, and stay DOM-only.
pub(crate) fn is_internal_transition(el: &XmlElement) -> bool {
    el.property("internal_added")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(0)
        > 0
}

/// Kdenlive imports a `<filter>` as a user effect only when it carries a
/// `kdenlive_id` (filters it inserted itself are marked `internal_added`),
/// and it skips disabled built-in filters.
pub(crate) fn is_user_filter(el: &XmlElement) -> bool {
    if el.name != "filter" {
        return false;
    }
    if el
        .property("internal_added")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(0)
        > 0
    {
        return false;
    }
    if el.property("kdenlive_id").is_none() {
        return false;
    }
    let disabled = el
        .property("disable")
        .map(|v| !matches!(v.trim(), "" | "0"))
        .unwrap_or(false);
    let builtin = el
        .property("kdenlive:builtin")
        .map(|v| v.trim() == "1")
        .unwrap_or(false);
    !(disabled && builtin)
}

/// Properties on a `<filter>` that are structural or Kdenlive UI metadata
/// rather than effect parameters.
pub(crate) fn is_effect_metadata_property(name: &str) -> bool {
    name.starts_with("kdenlive:")
        || matches!(
            name,
            "mlt_service" | "kdenlive_id" | "disable" | "internal_added" | WIDEVIDEO_ID_PROPERTY
        )
}

/// The effect's active range (`in`/`out` attributes, inclusive) in owner-relative
/// frames. `base_frame` is the clip's source in-point for clip effects and 0 for
/// track effects; MLT filter ranges are in the owner's time coordinates.
pub(crate) fn parse_filter_range(
    el: &XmlElement,
    rate: FrameRate,
    base_frame: Frame,
) -> Option<TimeRange> {
    let out_abs = el
        .attr("out")
        .and_then(|s| parse_frame_attr(s, rate).ok())?;
    let in_abs = el
        .attr("in")
        .and_then(|s| parse_frame_attr(s, rate).ok())
        .unwrap_or(Frame::ZERO);
    let start_abs = in_abs.max(base_frame);
    let end_abs = out_abs + Frame(1);
    if end_abs > start_abs {
        Some(TimeRange::new(start_abs - base_frame, end_abs - start_abs))
    } else {
        None
    }
}

/// Import the user effect filters attached to `owner` (a clip `<entry>` or a
/// track `<tractor>`). Keyframe animation strings are decoded with
/// `base_frame` subtracted, so clip effect keyframes are clip-relative.
fn import_effects(
    owner: &XmlElement,
    rate: FrameRate,
    base_frame: Frame,
    used_ids: &mut HashSet<String>,
    warnings: &mut Vec<String>,
    context: &str,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    for filter in owner.children_named("filter") {
        if !is_user_filter(filter) {
            continue;
        }
        let service = child_property_nonempty(filter, "kdenlive_id")
            .or_else(|| child_property_nonempty(filter, "mlt_service"));
        let Some(service) = service else {
            warnings.push(format!(
                "filter {} on {context} has no kdenlive_id or mlt_service; skipped",
                filter.attr("id").unwrap_or("?")
            ));
            continue;
        };
        let base = child_property_nonempty(filter, WIDEVIDEO_ID_PROPERTY)
            .or_else(|| filter.attr("id"))
            .unwrap_or("filter");
        let id = unique_id(base, used_ids);
        let disabled = filter
            .property("disable")
            .map(|v| !matches!(v.trim(), "" | "0"))
            .unwrap_or(false);
        let in_range = parse_filter_range(filter, rate, base_frame);
        let mut params = BTreeMap::new();
        let mut keyframe_param: Option<String> = None;
        let mut keyframes = Vec::new();
        for prop in filter.children_named("property") {
            let Some(name) = prop.attr("name") else { continue };
            if is_effect_metadata_property(name) {
                continue;
            }
            let text = prop.text();
            // A property whose value parses as an MLT animation string is the
            // effect's keyframed parameter. Kdenlive can animate several
            // parameters per effect; this model types the first one and keeps
            // any others verbatim as text params.
            if keyframe_param.is_none() && text.contains('=') {
                if let Ok(parsed) = parse_keyframe_string(&text, rate, base_frame) {
                    if !parsed.is_empty() {
                        keyframe_param = Some(name.to_string());
                        keyframes = parsed;
                        continue;
                    }
                }
            }
            let value = match text.trim().parse::<f64>() {
                Ok(number) if number.is_finite() && canonical_number_text(number) == text => {
                    ParamValue::Number(number)
                }
                _ => ParamValue::Text(text),
            };
            params.insert(name.to_string(), value);
        }
        effects.push(Effect {
            id,
            service: service.to_string(),
            params,
            keyframe_param,
            keyframes,
            disabled,
            in_range,
        });
    }
    effects
}

fn count_user_transitions(el: &XmlElement) -> usize {
    el.child_elements()
        .map(|child| {
            usize::from(child.name == "transition" && !is_internal_transition(child))
                + count_user_transitions(child)
        })
        .sum()
}

fn parse_int_property(value: Option<&str>) -> i64 {
    value
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(0)
}

/// Decode Kdenlive track state.
///
/// Kdenlive keeps a `hide` bitmask on the track tractor and copies it to the
/// track's playlists: 1 hides video, 2 hides audio, 3 hides both. A normal
/// audio track is 1, a normal video track is 2, so any `hide & kind_bit` means
/// the track is disabled (`muted` for audio, `hidden` for video). The lock is
/// `kdenlive:locked_track="1"` (removed when unlocked).
/// Read the audio mixer state from Kdenlive's internal track filters: an
/// enabled `volume` filter carries the fader in dB (`level`) and an enabled
/// `panner` filter carries the balance as `start` in 0..1 (0.5 = centre).
/// Disabled or missing filters mean the default 0 dB / centred state.
fn import_track_mix(tractor: Option<&XmlElement>) -> TrackMix {
    let Some(tractor) = tractor else {
        return TrackMix::default();
    };
    let mut mix = TrackMix::default();
    for filter in tractor.children_named("filter") {
        if filter.property("internal_added") != Some("237") {
            continue;
        }
        let disabled = filter
            .property("disable")
            .map(|v| !matches!(v.trim(), "" | "0"))
            .unwrap_or(false);
        if disabled {
            continue;
        }
        match filter.property("mlt_service") {
            Some("volume") => {
                if let Some(level) = filter
                    .property("level")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                {
                    if level.is_finite() && (-60.0..=24.0).contains(&level) {
                        mix.gain_db = (level * 1000.0).round() / 1000.0;
                    }
                }
            }
            Some("panner") => {
                if let Some(start) = filter
                    .property("start")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                {
                    if start.is_finite() {
                        let pan = ((start - 0.5) * 2.0).clamp(-1.0, 1.0);
                        mix.pan = (pan * 1000.0).round() / 1000.0;
                    }
                }
            }
            _ => {}
        }
    }
    mix
}

fn read_track_state(
    track_tractor: Option<&XmlElement>,
    playlists: &[String],
    playlists_by_id: &HashMap<&str, &XmlElement>,
    kind: TrackKind,
) -> (bool, bool, bool) {
    let mut hide = track_tractor
        .map(|t| parse_int_property(t.property("hide")))
        .unwrap_or(0);
    if hide == 0 {
        for pid in playlists {
            if let Some(pl) = playlists_by_id.get(pid.as_str()) {
                let value = parse_int_property(pl.property("hide"));
                if value != 0 {
                    hide = value;
                    break;
                }
            }
        }
    }
    let kind_bit = match kind {
        TrackKind::Audio => 2,
        TrackKind::Video => 1,
    };
    let disabled = hide > 0 && (hide & kind_bit) != 0;
    let (muted, hidden) = match kind {
        TrackKind::Audio => (disabled, false),
        TrackKind::Video => (false, disabled),
    };
    let mut locked = track_tractor
        .map(|t| parse_int_property(t.property("kdenlive:locked_track")) > 0)
        .unwrap_or(false);
    if !locked {
        locked = playlists.iter().any(|pid| {
            playlists_by_id
                .get(pid.as_str())
                .is_some_and(|pl| parse_int_property(pl.property("kdenlive:locked_track")) > 0)
        });
    }
    (muted, hidden, locked)
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn imports_old_av_project() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let p = &imported.project;
        assert_eq!(p.profile.width, 1920);
        assert_eq!(p.profile.height, 1080);
        assert_eq!(p.profile.frame_rate.num, 25);
        assert_eq!(p.revision, 0);
        assert_eq!(p.sequence.tracks.len(), 4);
        let ids: Vec<&str> = p.sequence.tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "a2", "v1", "v2"]);
        assert_eq!(p.sequence.tracks[0].kind, TrackKind::Audio);
        assert_eq!(p.sequence.tracks[2].kind, TrackKind::Video);
        // a2 and v1 each hold the blipflash clip (500 frames at 25 fps).
        assert_eq!(p.sequence.tracks[1].clips.len(), 1);
        assert_eq!(p.sequence.tracks[1].clips[0].duration, Frame(500));
        assert_eq!(p.sequence.tracks[2].clips.len(), 1);
        assert_eq!(p.sequence.tracks[2].clips[0].duration, Frame(500));
        assert_eq!(p.sequence.tracks[0].clips.len(), 0);
        // 3 media producers: bin producer0, timeline copies producer1/2.
        assert_eq!(p.bin.len(), 3);
        let clip = &p.sequence.tracks[2].clips[0];
        let source = p.bin.iter().find(|s| Some(&s.id) == clip.source_id.as_ref()).unwrap();
        assert_eq!(source.service, "blipflash");
        assert_eq!(source.extra.get(WIDEVIDEO_SOURCE_PROPERTY).map(String::as_str), Some("producer2"));
        assert!(imported.report.ignored_filters > 0);
        // Only Kdenlive's internal mix/compositing transitions are in the
        // fixture; they are DOM-only and not counted as ignored user ones.
        assert_eq!(imported.report.ignored_transitions, 0);
        assert!(p.sequence.transitions.is_empty());
    }

    #[test]
    fn imports_newer_uuid_sequence_with_chains() {
        let xml = fs::read_to_string(corpus("clip-ids.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let p = &imported.project;
        assert_eq!(p.profile.width, 1280);
        assert_eq!(p.sequence.tracks.len(), 4);
        assert_eq!(p.zone, Some(TimeRange::new(Frame(0), Frame(76))));
        // 4 timeline clips on each of tracks a1, v1, v2; first starts at frame 16
        // (one 16-frame blank).
        let a1 = &p.sequence.tracks[0];
        assert_eq!(a1.clips.len(), 4);
        assert_eq!(a1.clips[0].start, Frame(16));
        assert_eq!(a1.clips[0].duration, Frame(5));
        assert_eq!(a1.clips[1].start, Frame(21));
        for track in &p.sequence.tracks {
            for clip in &track.clips {
                assert!(clip.source_id.is_some(), "clip {} should resolve to a source", clip.id);
            }
        }
        // all clip ids are unique across the project
        let mut ids = HashSet::new();
        for t in &p.sequence.tracks {
            for c in &t.clips {
                assert!(ids.insert(c.id.clone()), "duplicate clip id {}", c.id);
            }
        }
        assert_eq!(p.bin.len(), 20);
    }

    #[test]
    fn imports_timeline_markers_from_guides_json() {
        let xml = fs::read_to_string(corpus("test-keyframes.kdenlive")).unwrap();
        let marker = "kdenlive:sequenceproperties.guides\">";
        let start = xml.find(marker).expect("fixture has a guides property") + marker.len();
        let close = xml[start..].find(']').expect("empty guides array") + start;
        let guides = "[{\"pos\": 12, \"comment\": \"Chapter 1\", \"type\": 0, \"duration\": 0}, {\"pos\": 40, \"comment\": \"Range\", \"type\": 12, \"duration\": 8, \"widevideo:id\": \"chapter-one\"}]";
        let patched = format!("{}{}{}", &xml[..start], guides, &xml[close + 1..]);
        let imported = import_kdenlive(&patched).unwrap();
        let p = imported.project;
        assert_eq!(p.marker_categories.len(), 9);
        assert_eq!(p.marker_categories[3].name, "Category 4");
        assert_eq!(p.markers.len(), 2);
        let first = &p.markers[0];
        assert_eq!(first.id, "marker-12");
        assert_eq!(first.frame, Frame(12));
        assert_eq!(first.text, "Chapter 1");
        assert_eq!(first.category.as_deref(), Some("Category 1"));
        assert_eq!(first.color.as_deref(), Some("#9b59b6"));
        assert_eq!(first.duration, None);
        let second = &p.markers[1];
        assert_eq!(second.id, "chapter-one");
        assert_eq!(second.frame, Frame(40));
        assert_eq!(second.duration, Some(Frame(8)));
        // Unknown type 12 recovers modulo 9 -> category index 3.
        assert_eq!(second.category.as_deref(), Some("Category 4"));
        assert_eq!(second.color.as_deref(), Some("#1cdc9a"));
        assert!(!imported.report.ignored_markers);
    }

    #[test]
    fn imports_all_fixtures() {
        for name in [
            "av.kdenlive",
            "clip-ids.kdenlive",
            "missing-proxy.kdenlive",
            "test-keyframes.kdenlive",
            "test-nesting.kdenlive",
        ] {
            let xml = fs::read_to_string(corpus(name)).unwrap();
            let imported = import_kdenlive(&xml).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(imported.project.sequence.tracks.len(), 4, "{name}");
            assert!(imported.report.clips > 0, "{name}");
        }
    }

    #[test]
    fn imports_clip_and_track_effects_from_keyframes_fixture() {
        let xml = fs::read_to_string(corpus("test-keyframes.kdenlive")).unwrap();
        let imported = import_kdenlive(&xml).unwrap();
        let p = &imported.project;
        assert_eq!(imported.report.effects, 2);
        // 10 filters in the fixture, 2 user effects modelled.
        assert_eq!(imported.report.ignored_filters, 8);

        let v1 = p.sequence.track("v1").unwrap();
        assert_eq!(v1.effects.len(), 1);
        let track_effect = &v1.effects[0];
        assert_eq!(track_effect.id, "filter7");
        assert_eq!(track_effect.service, "brightness");
        assert!(!track_effect.disabled);
        assert_eq!(track_effect.keyframe_param.as_deref(), Some("level"));
        let frames: Vec<(i64, f64)> = track_effect
            .keyframes
            .iter()
            .map(|k| (k.frame.get(), k.value))
            .collect();
        assert_eq!(frames, vec![(0, 1.0), (4, 2.51)]);
        // The filter's `out="00:00:00.200"` is frame 5 inclusive -> 6 frames.
        assert_eq!(track_effect.in_range, Some(TimeRange::new(Frame(0), Frame(6))));
        assert_eq!(
            track_effect.params.get("start"),
            Some(&ParamValue::Number(1.0))
        );
        for managed in ["level", "mlt_service", "kdenlive_id", "kdenlive:collapsed"] {
            assert!(!track_effect.params.contains_key(managed), "{managed}");
        }

        let clip = &v1.clips[0];
        assert_eq!(clip.effects.len(), 1);
        let clip_effect = &clip.effects[0];
        assert_eq!(clip_effect.id, "filter6");
        assert_eq!(clip_effect.service, "brightness");
        assert!(!clip_effect.disabled);
        assert_eq!(clip_effect.keyframe_param.as_deref(), Some("level"));
        let frames: Vec<(i64, f64)> = clip_effect
            .keyframes
            .iter()
            .map(|k| (k.frame.get(), k.value))
            .collect();
        assert_eq!(
            frames,
            vec![(0, 1.0), (1, 2.17), (2, 1.48), (4, 0.86)]
        );
        assert_eq!(clip_effect.in_range, None);
        assert_eq!(
            clip_effect.params.get("start"),
            Some(&ParamValue::Number(1.0))
        );
    }

    #[test]
    fn filter_user_effect_criteria_match_kdenlive() {
        let parse = |body: &str| {
            let xml = format!("<mlt><entry producer=\"p\">{body}</entry></mlt>");
            let doc = crate::xml::XmlDocument::parse(&xml).unwrap();
            let entry = doc.root.children_named("entry").next().unwrap().clone();
            let filter = entry.children_named("filter").next().unwrap().clone();
            filter
        };
        assert!(is_user_filter(&parse(
            "<filter id=\"f\"><property name=\"kdenlive_id\">brightness</property></filter>"
        )));
        assert!(!is_user_filter(&parse(
            "<filter id=\"f\"><property name=\"mlt_service\">volume</property><property name=\"internal_added\">237</property><property name=\"kdenlive_id\">volume</property></filter>"
        )));
        assert!(!is_user_filter(&parse(
            "<filter id=\"f\"><property name=\"mlt_service\">volume</property></filter>"
        )));
        assert!(!is_user_filter(&parse(
            "<filter id=\"f\"><property name=\"kdenlive_id\">brightness</property><property name=\"kdenlive:builtin\">1</property><property name=\"disable\">1</property></filter>"
        )));
        assert!(is_user_filter(&parse(
            "<filter id=\"f\"><property name=\"kdenlive_id\">brightness</property><property name=\"kdenlive:builtin\">1</property><property name=\"disable\">0</property></filter>"
        )));
    }

    #[test]
    fn keyframe_strings_are_rebased_to_clip_start() {
        // The same fixture with the entry trimmed to start at frame 10: the
        // animation string is producer-absolute, so model keyframes shift -10.
        let xml = fs::read_to_string(corpus("test-keyframes.kdenlive")).unwrap();
        let patched = xml.replace(
            "<entry producer=\"chain1\" in=\"00:00:00.000\" out=\"00:00:00.160\">",
            "<entry producer=\"chain1\" in=\"00:00:00.400\" out=\"00:00:00.560\">",
        );
        assert_ne!(patched, xml);
        let imported = import_kdenlive(&patched).unwrap();
        let clip = &imported.project.sequence.track("v1").unwrap().clips[0];
        assert_eq!(clip.source_in, Frame(10));
        let effect = &clip.effects[0];
        // Producer frames 0,1,2,4 minus clip in 10 -> relative frames -10..-6.
        // A keyframe before the clip start is still a valid model keyframe.
        let frames: Vec<i64> = effect.keyframes.iter().map(|k| k.frame.get()).collect();
        assert_eq!(frames, vec![-10, -9, -8, -6]);
    }
}
