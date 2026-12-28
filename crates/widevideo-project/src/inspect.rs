//! Read-only inspection of Kdenlive project files (M0 oracle / project inspect).

use crate::error::ProjectError;
use crate::xml::{XmlDocument, XmlElement};
use widevideo_core::{FrameRate, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KdenliveInspection {
    pub mlt_version: Option<String>,
    pub root: Option<String>,
    pub producer: Option<String>,
    pub profile: ProfileInfo,
    pub kdenlive: KdenliveProperties,
    /// Project tractor (`kdenlive:projectTractor=1` in newer Kdenlive files).
    pub master_tractor: Option<String>,
    /// Tractor that directly owns timeline tracks/transitions. Usually the
    /// sequence UUID nested inside the project tractor.
    pub sequence_tractor: Option<String>,
    pub timeline: TimelineInfo,
    pub producers: Vec<ProducerInfo>,
    pub playlists: Vec<PlaylistInfo>,
    pub tractors: Vec<TractorInfo>,
    pub missing_media: Vec<String>,
    pub counts: Counts,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileInfo {
    pub width: u32,
    pub height: u32,
    pub frame_rate_num: u32,
    pub frame_rate_den: u32,
    pub fps: f64,
    pub progressive: bool,
    pub sample_aspect_num: u32,
    pub sample_aspect_den: u32,
    pub display_aspect_num: u32,
    pub display_aspect_den: u32,
    pub colorspace: u32,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KdenliveProperties {
    pub kdenlive_version: Option<String>,
    pub profile: Option<String>,
    pub document_id: Option<String>,
    pub position: Option<i64>,
    pub zone_in: Option<i64>,
    pub zone_out: Option<i64>,
    pub active_track: Option<i64>,
    pub video_target: Option<i64>,
    pub audio_target: Option<i64>,
    /// Remaining `kdenlive:docproperties.*` values, unmodified.
    pub other: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TimelineInfo {
    pub duration_frames: Option<i64>,
    pub tracks: Vec<TimelineTrackInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineTrackInfo {
    pub index: usize,
    pub producer: String,
    pub kind: TrackKind,
    pub playlist_ids: Vec<String>,
    pub clip_count: usize,
    pub duration_frames: i64,
    pub clips: Vec<TimelineClipInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineClipInfo {
    pub id: Option<String>,
    pub producer: String,
    pub start: i64,
    pub duration: Option<i64>,
    pub in_frame: Option<i64>,
    pub out_frame: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProducerInfo {
    pub id: String,
    pub tag: String,
    pub service: Option<String>,
    pub resource: Option<String>,
    pub length: Option<i64>,
    pub kdenlive_id: Option<String>,
    pub clip_type: Option<String>,
    pub caption: Option<String>,
    pub in_clock: Option<String>,
    pub out_clock: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistInfo {
    pub id: String,
    pub audio_track: bool,
    pub items: Vec<PlaylistItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlaylistItem {
    Entry {
        producer: String,
        in_frame: Option<i64>,
        out_frame: Option<i64>,
        duration: Option<i64>,
        kdenlive_id: Option<String>,
    },
    Blank {
        length: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackRefInfo {
    pub index: usize,
    pub producer: String,
    pub hide: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub id: Option<String>,
    pub service: Option<String>,
    pub kdenlive_id: Option<String>,
    pub disabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TractorInfo {
    pub id: String,
    pub is_master: bool,
    pub audio_track: bool,
    pub timeline_active: Option<bool>,
    pub in_clock: Option<String>,
    pub out_clock: Option<String>,
    pub properties: BTreeMap<String, String>,
    pub tracks: Vec<TrackRefInfo>,
    pub transitions: Vec<ServiceInfo>,
    pub filters: Vec<ServiceInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Counts {
    pub producers: usize,
    pub chains: usize,
    pub playlists: usize,
    pub tractors: usize,
    pub timeline_tracks: usize,
    pub timeline_clips: usize,
    pub transitions: usize,
    pub filters: usize,
}

pub fn inspect_kdenlive(input: &str) -> Result<KdenliveInspection, ProjectError> {
    let doc = XmlDocument::parse(input)?;
    let root = &doc.root;
    if root.name != "mlt" {
        return Err(ProjectError::UnexpectedRoot(root.name.clone()));
    }
    inspect_doc(&doc)
}

fn inspect_doc(doc: &XmlDocument) -> Result<KdenliveInspection, ProjectError> {
    let root = &doc.root;
    let mut warnings = Vec::new();
    let profile_info = parse_profile(root, &mut warnings);
    let profile = FrameRate::new(profile_info.frame_rate_num, profile_info.frame_rate_den).ok();

    let main_bin = root
        .children_named("playlist")
        .find(|p| p.attr("id") == Some("main_bin"));
    let kdenlive = main_bin.map(parse_kdenlive_properties).unwrap_or_default();

    let producers: Vec<ProducerInfo> = root
        .child_elements()
        .filter(|el| el.name == "producer" || el.name == "chain")
        .map(parse_producer)
        .collect();

    let playlist_nodes: Vec<&XmlElement> = root.children_named("playlist").collect();
    let playlists: Vec<PlaylistInfo> = playlist_nodes
        .iter()
        .map(|p| parse_playlist(p, profile))
        .collect();

    let tractor_nodes: Vec<&XmlElement> = root.children_named("tractor").collect();
    let project_tractor_node = find_master_tractor(&tractor_nodes);
    let master_id = project_tractor_node
        .and_then(|t| t.attr("id"))
        .map(str::to_string);

    let tractors_map: HashMap<&str, &XmlElement> = tractor_nodes
        .iter()
        .filter_map(|t| t.attr("id").map(|id| (id, *t)))
        .collect();
    let playlists_map: HashMap<&str, &XmlElement> = playlist_nodes
        .iter()
        .filter_map(|p| p.attr("id").map(|id| (id, *p)))
        .collect();

    // Newer Kdenlive files wrap the timeline sequence tractor in a project
    // tractor: <track producer="{sequence-uuid}"/>.
    let sequence_node = project_tractor_node.and_then(|project_tractor| {
        let direct_tracks: Vec<&XmlElement> = project_tractor.children_named("track").collect();
        if direct_tracks.len() == 1 {
            let producer = direct_tracks[0].attr("producer")?;
            tractors_map.get(producer).copied()
        } else {
            None
        }
    });
    let timeline_tractor_node = sequence_node.or(project_tractor_node);
    let sequence_id = if sequence_node.is_some() {
        timeline_tractor_node
            .and_then(|t| t.attr("id"))
            .map(str::to_string)
    } else {
        None
    };

    let tractors: Vec<TractorInfo> = tractor_nodes
        .iter()
        .map(|t| parse_tractor(t, master_id.as_deref()))
        .collect();

    let timeline = match timeline_tractor_node {
        Some(master) => build_timeline(
            master,
            &tractors_map,
            &playlists_map,
            &playlists,
            &producers,
            profile,
        ),
        None => {
            warnings.push("no <tractor> elements found; timeline is empty".into());
            TimelineInfo::default()
        }
    };
    if timeline.tracks.is_empty() {
        warnings.push("master tractor has no timeline tracks".into());
    }

    let mut counts = Counts::default();
    counts.producers = root.children_named("producer").count();
    counts.chains = root.children_named("chain").count();
    counts.playlists = playlist_nodes.len();
    counts.tractors = tractor_nodes.len();
    counts.timeline_tracks = timeline.tracks.len();
    counts.timeline_clips = timeline.tracks.iter().map(|t| t.clip_count).sum();
    counts.transitions = count_descendants(root, "transition");
    counts.filters = count_descendants(root, "filter");

    let missing_media = find_missing_media(root, &producers);
    if !missing_media.is_empty() {
        warnings.push(format!(
            "{} referenced media file(s) not found relative to project root",
            missing_media.len()
        ));
    }

    Ok(KdenliveInspection {
        mlt_version: root.attr("version").map(str::to_string),
        root: root.attr("root").map(str::to_string),
        producer: root.attr("producer").map(str::to_string),
        profile: profile_info,
        kdenlive,
        master_tractor: master_id,
        sequence_tractor: sequence_id,
        timeline,
        producers,
        playlists,
        tractors,
        missing_media,
        counts,
        warnings,
    })
}

fn parse_profile(root: &XmlElement, warnings: &mut Vec<String>) -> ProfileInfo {
    let Some(p) = root.child("profile") else {
        warnings.push("project has no <profile>; using zeroed defaults".into());
        return ProfileInfo {
            width: 0,
            height: 0,
            frame_rate_num: 0,
            frame_rate_den: 0,
            fps: 0.0,
            progressive: true,
            sample_aspect_num: 1,
            sample_aspect_den: 1,
            display_aspect_num: 16,
            display_aspect_den: 9,
            colorspace: 709,
            description: None,
        };
    };
    let attr_u32 = |name: &str, default: u32| {
        p.attr(name)
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(default)
    };
    let frame_rate_num = attr_u32("frame_rate_num", 0);
    let frame_rate_den = attr_u32("frame_rate_den", 0);
    let fps = if frame_rate_den > 0 {
        f64::from(frame_rate_num) / f64::from(frame_rate_den)
    } else {
        0.0
    };
    if frame_rate_num == 0 || frame_rate_den == 0 {
        warnings.push("profile has invalid frame rate".into());
    }
    ProfileInfo {
        width: attr_u32("width", 0),
        height: attr_u32("height", 0),
        frame_rate_num,
        frame_rate_den,
        fps,
        progressive: p.attr("progressive") != Some("0"),
        sample_aspect_num: attr_u32("sample_aspect_num", 1),
        sample_aspect_den: attr_u32("sample_aspect_den", 1),
        display_aspect_num: attr_u32("display_aspect_num", 16),
        display_aspect_den: attr_u32("display_aspect_den", 9),
        colorspace: attr_u32("colorspace", 709),
        description: p.attr("description").map(str::to_string),
    }
}

fn parse_kdenlive_properties(main_bin: &XmlElement) -> KdenliveProperties {
    let prefix = "kdenlive:docproperties.";
    let mut props = KdenliveProperties::default();
    for (key, value) in main_bin_properties(main_bin) {
        let Some(name) = key.strip_prefix(prefix) else {
            continue;
        };
        let parsed_i64 = || value.trim().parse::<i64>().ok();
        match name {
            "kdenliveversion" => props.kdenlive_version = Some(value),
            "profile" => props.profile = Some(value),
            "documentid" => props.document_id = Some(value),
            "position" => props.position = parsed_i64(),
            "zonein" => props.zone_in = parsed_i64(),
            "zoneout" => props.zone_out = parsed_i64(),
            "activeTrack" => props.active_track = parsed_i64(),
            "videoTarget" => props.video_target = parsed_i64(),
            "audioTarget" => props.audio_target = parsed_i64(),
            _ => {
                props.other.insert(name.to_string(), value);
            }
        }
    }
    props
}

fn main_bin_properties(main_bin: &XmlElement) -> Vec<(String, String)> {
    main_bin
        .children_named("property")
        .filter_map(|el| {
            let name = el.attr("name")?.to_string();
            Some((name, el.text()))
        })
        .collect()
}

fn parse_producer(el: &XmlElement) -> ProducerInfo {
    ProducerInfo {
        id: el.attr("id").unwrap_or_default().to_string(),
        tag: el.name.clone(),
        service: el.property_owned("mlt_service"),
        resource: el.property_owned("resource"),
        length: el
            .property("length")
            .and_then(|v| v.trim().parse::<i64>().ok()),
        kdenlive_id: el.property_owned("kdenlive:id"),
        clip_type: el.property_owned("kdenlive:clip_type"),
        caption: el.property_owned("kdenlive:clipname"),
        in_clock: el.attr("in").map(str::to_string),
        out_clock: el.attr("out").map(str::to_string),
    }
}

fn parse_playlist(p: &XmlElement, rate: Option<FrameRate>) -> PlaylistInfo {
    let mut items = Vec::new();
    for child in p.child_elements() {
        match child.name.as_str() {
            "blank" => {
                let length = parse_i64_attr(child, "length").unwrap_or(0);
                items.push(PlaylistItem::Blank { length });
            }
            "entry" => {
                let in_frame = child
                    .attr("in")
                    .and_then(|clock| rate.and_then(|r| r.mlt_clock_to_frame(clock).ok()))
                    .map(|f| f.get());
                let out_frame = child
                    .attr("out")
                    .and_then(|clock| rate.and_then(|r| r.mlt_clock_to_frame(clock).ok()))
                    .map(|f| f.get());
                let duration = match (in_frame, out_frame) {
                    (Some(i), Some(o)) if o >= i => Some(o - i + 1),
                    (None, Some(o)) => Some(o + 1),
                    _ => None,
                };
                items.push(PlaylistItem::Entry {
                    producer: child.attr("producer").unwrap_or_default().to_string(),
                    in_frame,
                    out_frame,
                    duration,
                    kdenlive_id: child.property_owned("kdenlive:id"),
                });
            }
            _ => {}
        }
    }
    PlaylistInfo {
        id: p.attr("id").unwrap_or_default().to_string(),
        audio_track: p.property("kdenlive:audio_track") == Some("1"),
        items,
    }
}

fn parse_tractor(t: &XmlElement, master_id: Option<&str>) -> TractorInfo {
    let id = t.attr("id").unwrap_or_default().to_string();
    let mut properties = BTreeMap::new();
    for prop in t.children_named("property") {
        if let Some(name) = prop.attr("name") {
            properties.insert(name.to_string(), prop.text());
        }
    }
    let tracks = t
        .children_named("track")
        .enumerate()
        .map(|(index, tr)| TrackRefInfo {
            index,
            producer: tr.attr("producer").unwrap_or_default().to_string(),
            hide: tr.attr("hide").map(str::to_string),
        })
        .collect();
    TractorInfo {
        is_master: master_id == Some(id.as_str()),
        audio_track: properties.get("kdenlive:audio_track").map(String::as_str) == Some("1"),
        timeline_active: properties
            .get("kdenlive:timeline_active")
            .map(|v| v == "1"),
        in_clock: t.attr("in").map(str::to_string),
        out_clock: t.attr("out").map(str::to_string),
        properties,
        id,
        tracks,
        transitions: t
            .children_named("transition")
            .map(parse_service)
            .collect(),
        filters: t.children_named("filter").map(parse_service).collect(),
    }
}

fn parse_service(el: &XmlElement) -> ServiceInfo {
    ServiceInfo {
        id: el.attr("id").map(str::to_string),
        service: el.property_owned("mlt_service"),
        kdenlive_id: el.property_owned("kdenlive_id"),
        disabled: el.property("disable") == Some("1"),
    }
}

fn find_master_tractor<'a>(tractors: &[&'a XmlElement]) -> Option<&'a XmlElement> {
    let referenced: HashSet<&str> = tractors
        .iter()
        .flat_map(|t| t.children_named("track"))
        .filter_map(|tr| tr.attr("producer"))
        .collect();
    let candidates: Vec<&XmlElement> = tractors
        .iter()
        .copied()
        .filter(|t| {
            t.attr("id")
                .map(|id| !referenced.contains(id))
                .unwrap_or(false)
        })
        .collect();
    // Kdenlive >= 23 marks the top-level container with projectTractor=1.
    if let Some(project) = tractors
        .iter()
        .rev()
        .find(|t| t.property("kdenlive:projectTractor") == Some("1"))
    {
        return Some(*project);
    }
    // Otherwise prefer an unreferenced sequence tractor, then the last one.
    candidates
        .iter()
        .rev()
        .find(|t| {
            t.property("kdenlive:sequenceproperties.tracksCount").is_some()
                || t.property("kdenlive:sequenceproperties.activeTrack").is_some()
        })
        .copied()
        .or_else(|| candidates.last().copied())
        .or_else(|| tractors.last().copied())
}

fn build_timeline(
    master: &XmlElement,
    tractors: &HashMap<&str, &XmlElement>,
    playlist_nodes: &HashMap<&str, &XmlElement>,
    playlists: &[PlaylistInfo],
    producers: &[ProducerInfo],
    rate: Option<FrameRate>,
) -> TimelineInfo {
    let duration_frames = tractor_duration(master, rate);
    let mut tracks = Vec::new();

    for tr in master.children_named("track") {
        let producer = tr.attr("producer").unwrap_or_default().to_string();
        let hide = tr.attr("hide");
        if is_black_track(&producer, tractors, playlist_nodes, playlists, producers) {
            continue;
        }

        let mut playlist_ids = Vec::new();
        collect_playlists(&producer, tractors, playlist_nodes, &mut playlist_ids, 0);

        let playlist_infos: Vec<&PlaylistInfo> = playlist_ids
            .iter()
            .filter_map(|id| playlists.iter().find(|p| &p.id == id))
            .collect();
        let primary = playlist_infos
            .iter()
            .copied()
            .find(|p| !p.items.is_empty())
            .or_else(|| playlist_infos.first().copied());

        let mut clips = Vec::new();
        let mut position: i64 = 0;
        let mut track_duration: i64 = 0;
        if let Some(primary) = primary {
            for item in &primary.items {
                match item {
                    PlaylistItem::Blank { length } => {
                        position = position.saturating_add(*length);
                    }
                    PlaylistItem::Entry {
                        producer,
                        in_frame,
                        out_frame,
                        duration,
                        kdenlive_id,
                    } => {
                        let d = duration.unwrap_or(0);
                        clips.push(TimelineClipInfo {
                            id: kdenlive_id.clone(),
                            producer: producer.clone(),
                            start: position,
                            duration: *duration,
                            in_frame: *in_frame,
                            out_frame: *out_frame,
                        });
                        position = position.saturating_add(d);
                        track_duration = track_duration.max(position);
                    }
                }
            }
        }

        let kind = infer_track_kind(&producer, hide, tractors, playlist_nodes);
        tracks.push(TimelineTrackInfo {
            index: tracks.len(),
            producer,
            kind,
            playlist_ids,
            clip_count: clips.len(),
            duration_frames: track_duration,
            clips,
        });
    }

    TimelineInfo {
        duration_frames,
        tracks,
    }
}

fn collect_playlists(
    producer: &str,
    tractors: &HashMap<&str, &XmlElement>,
    playlist_nodes: &HashMap<&str, &XmlElement>,
    out: &mut Vec<String>,
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    if playlist_nodes.contains_key(producer) {
        if !out.iter().any(|id| id == producer) {
            out.push(producer.to_string());
        }
        return;
    }
    if let Some(tractor) = tractors.get(producer) {
        for tr in tractor.children_named("track") {
            if let Some(child_producer) = tr.attr("producer") {
                collect_playlists(child_producer, tractors, playlist_nodes, out, depth + 1);
            }
        }
    }
}

fn is_black_track(
    producer: &str,
    tractors: &HashMap<&str, &XmlElement>,
    playlist_nodes: &HashMap<&str, &XmlElement>,
    playlists: &[PlaylistInfo],
    producers: &[ProducerInfo],
) -> bool {
    if tractors.contains_key(producer) {
        return false;
    }
    if let Some(info) = producers.iter().find(|p| p.id == producer) {
        if info.resource.as_deref().map(str::trim) == Some("black")
            || info.service.as_deref() == Some("color") && info.resource.as_deref().map(str::trim) == Some("black")
        {
            return true;
        }
    }
    let mut ids = Vec::new();
    collect_playlists(producer, tractors, playlist_nodes, &mut ids, 0);
    let _ = playlists;
    ids.is_empty() && (producer == "black_track" || producer.starts_with("black"))
}

fn infer_track_kind(
    producer: &str,
    hide: Option<&str>,
    tractors: &HashMap<&str, &XmlElement>,
    playlist_nodes: &HashMap<&str, &XmlElement>,
) -> TrackKind {
    if let Some(tractor) = tractors.get(producer) {
        if tractor.property("kdenlive:audio_track") == Some("1") {
            return TrackKind::Audio;
        }
        let nested: Vec<_> = tractor.children_named("track").collect();
        if !nested.is_empty() && nested.iter().all(|tr| tr.attr("hide") == Some("video")) {
            return TrackKind::Audio;
        }
        if nested.iter().any(|tr| tr.attr("hide") == Some("audio")) {
            return TrackKind::Video;
        }
    }
    if hide == Some("video") {
        return TrackKind::Audio;
    }
    if let Some(p) = playlist_nodes.get(producer) {
        if p.property("kdenlive:audio_track") == Some("1") {
            return TrackKind::Audio;
        }
    }
    TrackKind::Video
}

fn tractor_duration(tractor: &XmlElement, rate: Option<FrameRate>) -> Option<i64> {
    let rate = rate?;
    let in_frame = tractor
        .attr("in")
        .and_then(|c| rate.mlt_clock_to_frame(c).ok())
        .map(|f| f.get())
        .unwrap_or(0);
    let out_frame = tractor
        .attr("out")
        .and_then(|c| rate.mlt_clock_to_frame(c).ok())
        .map(|f| f.get())?;
    if out_frame >= in_frame {
        Some(out_frame - in_frame + 1)
    } else {
        None
    }
}

fn parse_i64_attr(el: &XmlElement, name: &str) -> Option<i64> {
    el.attr(name)?.trim().parse::<i64>().ok()
}

fn count_descendants(el: &XmlElement, name: &str) -> usize {
    el.child_elements()
        .map(|child| usize::from(child.name == name) + count_descendants(child, name))
        .sum()
}

fn find_missing_media(root: &XmlElement, producers: &[ProducerInfo]) -> Vec<String> {
    let project_root = root.attr("root").unwrap_or("");
    let mut seen = HashSet::new();
    let mut missing = Vec::new();

    for producer in producers {
        let Some(resource) = &producer.resource else {
            continue;
        };
        let resource = resource.trim();
        if resource.is_empty()
            || resource == "black"
            || resource == "colour"
            || resource == "color"
            || resource.starts_with("0x")
            || resource.starts_with('<')
            || resource.contains("://")
            || producer.service.as_deref() == Some("color")
            || producer.service.as_deref() == Some("blipflash")
            || producer.service.as_deref() == Some("tone")
            || producer.service.as_deref() == Some("count")
        {
            continue;
        }

        // Kdenlive can store multiple resources separated by ';' (tracks).
        for part in resource.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let path = Path::new(part);
            let resolved = if path.is_absolute() {
                path.to_path_buf()
            } else {
                Path::new(project_root).join(path)
            };
            if !resolved.exists() && seen.insert(resolved.to_string_lossy().to_string()) {
                missing.push(resolved.to_string_lossy().to_string());
            }
        }
    }
    missing.sort();
    missing.truncate(100);
    missing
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
    fn inspects_old_kdenlive_project() {
        let xml = fs::read_to_string(corpus("av.kdenlive")).unwrap();
        let info = inspect_kdenlive(&xml).unwrap();
        assert_eq!(info.mlt_version.as_deref(), Some("7.7.0"));
        assert_eq!(info.kdenlive.kdenlive_version.as_deref(), Some("22.07.70"));
        assert_eq!(info.profile.width, 1920);
        assert_eq!(info.profile.height, 1080);
        assert_eq!(info.profile.frame_rate_num, 25);
        assert_eq!(info.master_tractor.as_deref(), Some("tractor4"));
        assert_eq!(info.timeline.tracks.len(), 4);
        assert_eq!(info.timeline.tracks.iter().filter(|t| t.kind == TrackKind::Video).count(), 2);
        assert_eq!(info.timeline.tracks.iter().filter(|t| t.kind == TrackKind::Audio).count(), 2);
        assert_eq!(info.counts.timeline_clips, 2);
        assert_eq!(info.sequence_tractor, None);
        assert_eq!(info.timeline.duration_frames, Some(500));
    }

    #[test]
    fn inspects_newer_clip_ids_project() {
        let xml = fs::read_to_string(corpus("clip-ids.kdenlive")).unwrap();
        let info = inspect_kdenlive(&xml).unwrap();
        assert_eq!(info.profile.width, 1280);
        assert_eq!(info.profile.height, 720);
        assert_eq!(info.master_tractor.as_deref(), Some("tractor4"));
        assert_eq!(
            info.sequence_tractor.as_deref(),
            Some("{03fe6261-269f-416d-a412-5957996ec65b}")
        );
        assert!(info
            .sequence_tractor
            .as_deref()
            .is_some_and(|id| id.starts_with('{') && id.ends_with('}')));
        assert_eq!(
            info.kdenlive.other.get("opensequences").map(String::as_str),
            Some("{03fe6261-269f-416d-a412-5957996ec65b}")
        );
        assert!(info.counts.chains > 0);
        assert!(info.timeline.tracks.len() >= 3);
        assert!(info.warnings.iter().any(|w| w.contains("not found")), "{:?}", info.warnings);
    }

    #[test]
    fn rejects_non_mlt_root() {
        let err = inspect_kdenlive("<project/>").unwrap_err();
        assert!(matches!(err, ProjectError::UnexpectedRoot(_)));
    }
}
