//! Render-only windowing of `.kdenlive` XML.
//!
//! Kdenlive materialises every bin source as a top-level `<chain>` or
//! `<producer>`, even when an export or preview only touches a handful of
//! timeline clips. MLT opens and probes every top-level service it sees, so a
//! large bin adds tens of seconds of fixed startup to every still, preview
//! chunk and export.
//!
//! `render_window_xml` builds a throw-away copy of the project XML restricted
//! to `[start, start + frames)`:
//! - top-level nodes unreachable from the final tractor are dropped, including
//!   `main_bin` and every bin-only chain/producer;
//! - every reachable playlist is trimmed to entries overlapping the window;
//! - timeline positions stay absolute: everything before `start` collapses
//!   into a single leading `<blank>` of `start` frames, and entries crossing
//!   the window edge have their `in`/`out` trimmed.
//!
//! Chains, producers, tractors, filters and transitions keep their original
//! attributes, so keyframes and effect parameters stay aligned with the source
//! frames; the caller still asks melt for `in=start out=end`.

use crate::error::HostError;
use widevideo_project::{XmlDocument, XmlElement, XmlNode};
use std::collections::{HashMap, HashSet, VecDeque};

/// Parse an MLT time attribute (`HH:MM:SS.mmm`) or a plain frame count.
fn parse_frames(value: &str, fps_num: u32, fps_den: u32) -> Option<i64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Some((hours, rest)) = value.split_once(':') {
        let (minutes, rest) = rest.split_once(':')?;
        let (seconds, millis) = match rest.split_once('.') {
            Some((seconds, millis)) => (seconds, millis),
            None => (rest, "0"),
        };
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        let seconds: i64 = seconds.parse().ok()?;
        let mut millis_val: i64 = 0;
        let mut digits = 0;
        for ch in millis.chars() {
            if !ch.is_ascii_digit() || digits >= 3 {
                break;
            }
            millis_val = millis_val * 10 + (ch as i64 - '0' as i64);
            digits += 1;
        }
        while digits < 3 {
            millis_val *= 10;
            digits += 1;
        }
        let total_ms = hours
            .checked_mul(3_600_000)?
            .checked_add(minutes.checked_mul(60_000)?)?
            .checked_add(seconds.checked_mul(1000)?)?
            .checked_add(millis_val)?;
        let num = i128::from(total_ms) * i128::from(fps_num.max(1));
        let den = 1000i128 * i128::from(fps_den.max(1));
        return Some(((num + den / 2) / den) as i64);
    }
    value.parse::<i64>().ok()
}

/// Format a frame count as an MLT timecode (`HH:MM:SS.mmm`).
fn format_frames(frames: i64, fps_num: u32, fps_den: u32) -> String {
    let frames = frames.max(0) as i128;
    let num = i128::from(fps_num.max(1));
    let den = i128::from(fps_den.max(1));
    let total_ms = (frames * 1000 * den + num / 2) / num;
    let millis = (total_ms % 1000) as u32;
    let total_seconds = total_ms / 1000;
    let seconds = (total_seconds % 60) as u32;
    let minutes = ((total_seconds / 60) % 60) as u32;
    let hours = (total_seconds / 3600) as u32;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

struct FrameRate {
    num: u32,
    den: u32,
}

fn profile_rate(doc: &XmlDocument) -> Option<FrameRate> {
    let profile = doc.root.child("profile")?;
    let num = profile.attr("frame_rate_num")?.trim().parse::<u32>().ok()?;
    let den = profile.attr("frame_rate_den")?.trim().parse::<u32>().ok()?;
    if num == 0 || den == 0 {
        return None;
    }
    Some(FrameRate { num, den })
}

fn collect_descendant_producers(el: &XmlElement, out: &mut Vec<String>) {
    for child in el.children.iter().filter_map(|node| match node {
        XmlNode::Element(child) => Some(child),
        _ => None,
    }) {
        if let Some(producer) = child.attr("producer") {
            out.push(producer.to_string());
        }
        collect_descendant_producers(child, out);
    }
}

fn top_level_ids(root: &XmlElement) -> HashMap<String, usize> {
    let mut ids = HashMap::new();
    for (index, node) in root.children.iter().enumerate() {
        if let XmlNode::Element(el) = node {
            if let Some(id) = el.attr("id") {
                ids.entry(id.to_string()).or_insert(index);
            }
        }
    }
    ids
}

fn final_tractor_id(root: &XmlElement) -> Option<String> {
    let tractors: Vec<&XmlElement> = root
        .children
        .iter()
        .filter_map(|node| match node {
            XmlNode::Element(el) if el.name == "tractor" && el.attr("id").is_some() => Some(el),
            _ => None,
        })
        .collect();
    if tractors.is_empty() {
        return None;
    }
    // Kdenlive nests per-track tractors inside the timeline tractor, which
    // comes last. The final tractor is the one no other tractor references.
    let mut referenced: HashSet<String> = HashSet::new();
    for tractor in &tractors {
        let mut producers = Vec::new();
        collect_descendant_producers(tractor, &mut producers);
        for producer in producers {
            if tractors.iter().any(|t| t.attr("id") == Some(producer.as_str())) {
                referenced.insert(producer);
            }
        }
    }
    tractors
        .iter()
        .rev()
        .find(|t| t.attr("id").is_some_and(|id| !referenced.contains(id)))
        .or_else(|| tractors.last())
        .and_then(|t| t.attr("id").map(str::to_string))
}

fn reachable_ids(root: &XmlElement, final_id: &str) -> HashSet<String> {
    let ids = top_level_ids(root);
    let mut reachable = HashSet::new();
    let mut queue = VecDeque::new();
    reachable.insert(final_id.to_string());
    queue.push_back(final_id.to_string());
    while let Some(id) = queue.pop_front() {
        let Some(index) = ids.get(&id) else { continue };
        let Some(XmlNode::Element(el)) = root.children.get(*index) else {
            continue;
        };
        let mut referenced = Vec::new();
        collect_descendant_producers(el, &mut referenced);
        for producer in referenced {
            if ids.contains_key(&producer) && reachable.insert(producer.clone()) {
                queue.push_back(producer);
            }
        }
    }
    reachable
}

fn producer_out_frames(root: &XmlElement, rate: &FrameRate) -> HashMap<String, i64> {
    let mut map = HashMap::new();
    for node in &root.children {
        let XmlNode::Element(el) = node else { continue };
        if el.name != "chain" && el.name != "producer" {
            continue;
        }
        let Some(id) = el.attr("id") else { continue };
        if let Some(out) = el.attr("out").and_then(|v| parse_frames(v, rate.num, rate.den)) {
            map.insert(id.to_string(), out);
        }
    }
    map
}

/// Trim one playlist's timeline items to `[start, end_excl)`, keeping absolute
/// timeline positions via a single leading blank of `start` frames.
fn trim_playlist(
    playlist: &mut XmlElement,
    start: i64,
    end_excl: i64,
    rate: &FrameRate,
    producer_outs: &HashMap<String, i64>,
) {
    let nodes = std::mem::take(&mut playlist.children);
    let mut preserved: Vec<XmlNode> = Vec::new();
    let mut emptied = Vec::new();

    // First pass over timeline items to learn each item's absolute position.
    struct Pending {
        el: XmlElement,
        in_frames: i64,
        out_frames: i64,
        item_start: i64,
        item_end: i64,
    }
    let mut pending: Vec<Pending> = Vec::new();
    let mut cursor = 0i64;
    for node in nodes {
        match node {
            XmlNode::Element(el) if el.name == "entry" => {
                let entry_in = el
                    .attr("in")
                    .and_then(|v| parse_frames(v, rate.num, rate.den))
                    .unwrap_or(0);
                let default_out = el
                    .attr("producer")
                    .and_then(|id| producer_outs.get(id).copied())
                    .unwrap_or(entry_in);
                let entry_out = el
                    .attr("out")
                    .and_then(|v| parse_frames(v, rate.num, rate.den))
                    .unwrap_or(default_out);
                let duration = (entry_out - entry_in + 1).max(0);
                let item_start = cursor;
                let item_end = cursor + duration;
                cursor = item_end;
                pending.push(Pending {
                    el,
                    in_frames: entry_in,
                    out_frames: entry_out,
                    item_start,
                    item_end,
                });
            }
            XmlNode::Element(el) if el.name == "blank" => {
                let length = el
                    .attr("length")
                    .and_then(|v| parse_frames(v, rate.num, rate.den))
                    .unwrap_or(0)
                    .max(0);
                cursor += length;
            }
            XmlNode::Element(el) => preserved.push(XmlNode::Element(el)),
            XmlNode::Text(_) => {}
            other => preserved.push(other),
        }
    }

    // Second pass: keep only overlapping entries, rebuilding gaps as blanks.
    let mut out_cursor = 0i64;
    for item in pending {
        let overlap_start = item.item_start.max(start);
        let overlap_end = item.item_end.min(end_excl);
        if overlap_start >= overlap_end {
            continue;
        }
        if overlap_start > out_cursor {
            let mut blank = XmlElement::new("blank");
            blank.set_attr(
                "length",
                format_frames(overlap_start - out_cursor, rate.num, rate.den),
            );
            emptied.push(XmlNode::Element(blank));
        }
        let mut el = item.el;
        let new_in = item.in_frames + (overlap_start - item.item_start);
        let new_out = item.out_frames - (item.item_end - overlap_end);
        el.set_attr("in", format_frames(new_in, rate.num, rate.den));
        el.set_attr("out", format_frames(new_out, rate.num, rate.den));
        emptied.push(XmlNode::Element(el));
        out_cursor = overlap_end;
    }

    let mut children = preserved;
    children.extend(emptied);
    playlist.children = children;
}

/// Build a render-only copy of `xml` restricted to `[start, start + frames)`.
///
/// Returns an error when the XML cannot be parsed or has no final tractor to
/// anchor reachability; callers may fall back to the full project in that
/// case. The returned XML is semantically complete for melt with
/// `in=start out=start+frames-1`.
pub fn render_window_xml(xml: &str, start: i64, frames: i64) -> Result<String, HostError> {
    if start < 0 {
        return Err(HostError::Render("render window start must be non-negative".into()));
    }
    if frames < 1 {
        return Err(HostError::Render("render window needs at least one frame".into()));
    }
    let mut doc = XmlDocument::parse(xml)?;
    let rate = profile_rate(&doc)
        .ok_or_else(|| HostError::Render("project XML has no frame-rate profile".into()))?;
    let final_id = final_tractor_id(&doc.root)
        .ok_or_else(|| HostError::Render("project XML has no final tractor".into()))?;
    let reachable = reachable_ids(&doc.root, &final_id);
    let producer_outs = producer_out_frames(&doc.root, &rate);
    let end_excl = start.saturating_add(frames);

    // Trim playlists and drop unreachable top-level services (including every
    // bin-only chain and the bin playlist itself).
    let mut kept: Vec<XmlNode> = Vec::with_capacity(doc.root.children.len());
    for node in std::mem::take(&mut doc.root.children) {
        match node {
            XmlNode::Element(mut el) if el.name == "playlist" => {
                let Some(id) = el.attr("id").map(str::to_string) else {
                    kept.push(XmlNode::Element(el));
                    continue;
                };
                if id == "main_bin" || !reachable.contains(&id) {
                    continue;
                }
                trim_playlist(&mut el, start, end_excl, &rate, &producer_outs);
                kept.push(XmlNode::Element(el));
            }
            XmlNode::Element(el) => {
                if let Some(id) = el.attr("id") {
                    if !reachable.contains(id) {
                        continue;
                    }
                }
                kept.push(XmlNode::Element(el));
            }
            other => kept.push(other),
        }
    }
    doc.root.children = kept;
    // Trimming may have removed the last reference to some chains/producers.
    // Compute reachability again on the trimmed playlists so the window only
    // opens the services it actually renders.
    let reachable_after_trim = reachable_ids(&doc.root, &final_id);
    doc.root.children.retain(|node| match node {
        XmlNode::Element(el) => match el.attr("id") {
            Some(id) => reachable_after_trim.contains(id),
            None => true,
        },
        _ => true,
    });
    doc.root.set_attr("producer", final_id);
    Ok(doc.serialize())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<mlt LC_NUMERIC="C" version="7.43.0" producer="main_bin">
 <profile frame_rate_num="25" frame_rate_den="1" width="1920" height="1080" progressive="1" colorspace="709"/>
 <playlist id="main_bin">
  <entry producer="chain_bin" in="00:00:00.000" out="00:00:09.960"/>
  <entry producer="chain1" in="00:00:00.000" out="00:00:09.960"/>
 </playlist>
 <chain id="chain_bin" out="00:00:09.960">
  <property name="resource">unused.mp4</property>
 </chain>
 <chain id="chain1" out="00:00:09.960">
  <property name="resource">used.mp4</property>
 </chain>
 <chain id="chain2" out="00:00:09.960">
  <property name="resource">used2.mp4</property>
 </chain>
 <playlist id="playlist1">
  <property name="kdenlive:audio_track">1</property>
  <entry producer="chain1" in="00:00:00.000" out="00:00:04.960"/>
  <blank length="00:00:05.000"/>
  <entry producer="chain2" in="00:00:00.000" out="00:00:09.960"/>
 </playlist>
 <playlist id="playlist_unused">
  <entry producer="chain_bin" in="00:00:00.000" out="00:00:09.960"/>
 </playlist>
 <tractor id="tractor0" in="00:00:00.000" out="00:00:19.960">
  <track producer="playlist1"/>
 </tractor>
</mlt>
"#;

    #[test]
    fn drops_unreachable_bin_chain_and_main_bin() {
        // Window inside chain1 only: bin-only chains, the unused playlist and
        // chains whose playlist entries were trimmed away are all gone.
        let windowed = render_window_xml(SAMPLE, 0, 10).unwrap();
        assert!(!windowed.contains("main_bin"), "{windowed}");
        assert!(!windowed.contains("chain_bin"), "{windowed}");
        assert!(!windowed.contains("unused.mp4"), "{windowed}");
        assert!(!windowed.contains("playlist_unused"), "{windowed}");
        assert!(windowed.contains("chain1"), "{windowed}");
        assert!(!windowed.contains("chain2"), "{windowed}");
        assert!(windowed.contains("producer=\"tractor0\""), "{windowed}");

        // A window inside chain2 keeps chain2 and drops chain1.
        let later = render_window_xml(SAMPLE, 260, 5).unwrap();
        assert!(later.contains("chain2"), "{later}");
        assert!(!later.contains("chain1"), "{later}");
        assert!(!later.contains("chain_bin"), "{later}");
        assert!(later.contains("used2.mp4"), "{later}");
    }

    #[test]
    fn trims_playlist_entries_to_the_window_keeping_positions() {
        // chain1 covers frames 0..=124 (125 frames), the 5s blank covers
        // 125..=249, and chain2 starts at frame 250. Window frames 275..=284
        // (11.0s..11.4s at 25 fps) is inside the second entry by 25 frames.
        let windowed = render_window_xml(SAMPLE, 275, 10).unwrap();
        let doc = XmlDocument::parse(&windowed).unwrap();
        let playlist = doc.root.child("playlist").expect("playlist kept");
        let children: Vec<&XmlElement> = playlist
            .children
            .iter()
            .filter_map(|node| match node {
                XmlNode::Element(el) => Some(el),
                _ => None,
            })
            .collect();
        assert_eq!(children[0].name, "property");
        assert_eq!(children[1].name, "blank");
        assert_eq!(children[1].attr("length"), Some("00:00:11.000"));
        assert_eq!(children[2].name, "entry");
        assert_eq!(children[2].attr("producer"), Some("chain2"));
        // chain2 entry started at frame 250; frame 275 is 25 frames in.
        assert_eq!(children[2].attr("in"), Some("00:00:01.000"));
        // 10-frame window ends at frame 284, leaving out at 34 frames in.
        assert_eq!(children[2].attr("out"), Some("00:00:01.360"));
        assert_eq!(children.len(), 3, "{windowed}");

        // First entry is trimmed away when the window is past it, and the
        // third entry is gone when the window ends before it.
        let early = render_window_xml(SAMPLE, 0, 5).unwrap();
        assert!(!early.contains("chain2"), "{early}");
        let doc = XmlDocument::parse(&early).unwrap();
        let playlist = doc.root.child("playlist").unwrap();
        let entries: Vec<&XmlElement> = playlist.children_named("entry").collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].attr("in"), Some("00:00:00.000"));
        assert_eq!(entries[0].attr("out"), Some("00:00:00.160"));
    }

    #[test]
    fn picks_the_timeline_tractor_when_track_tractors_are_nested() {
        // Kdenlive wraps each track in its own tractor and references them
        // from the final timeline tractor, which comes last.
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<mlt LC_NUMERIC="C" version="7.43.0" producer="main_bin">
 <profile frame_rate_num="25" frame_rate_den="1" width="1920" height="1080" progressive="1" colorspace="709"/>
 <chain id="chain_bin" out="00:00:00.960"><property name="resource">bin.mp4</property></chain>
 <playlist id="main_bin">
  <entry producer="chain_bin" in="00:00:00.000" out="00:00:00.960"/>
 </playlist>
 <chain id="chain_used" out="00:00:04.960"><property name="resource">used.mp4</property></chain>
 <playlist id="track_pl">
  <entry producer="chain_used" in="00:00:00.000" out="00:00:04.960"/>
 </playlist>
 <tractor id="tractor0" in="00:00:00.000">
  <track producer="track_pl"/>
 </tractor>
 <playlist id="black_pl"><blank length="00:00:04.960"/></playlist>
 <tractor id="tractor1" in="00:00:00.000" out="00:00:04.960">
  <track producer="black_pl"/>
  <track producer="tractor0"/>
 </tractor>
</mlt>
"#;
        let windowed = render_window_xml(xml, 0, 5).unwrap();
        assert!(windowed.contains("<mlt "), "{windowed}");
        assert!(windowed.contains("producer=\"tractor1\""), "{windowed}");
        assert!(windowed.contains("<tractor id=\"tractor0\""), "{windowed}");
        assert!(windowed.contains("chain_used"), "{windowed}");
        assert!(!windowed.contains("chain_bin"), "{windowed}");
        assert!(!windowed.contains("main_bin"), "{windowed}");
        let doc = XmlDocument::parse(&windowed).unwrap();
        assert_eq!(doc.root.attr("producer"), Some("tractor1"));
        let playlist = doc.root.child("playlist").expect("track playlist kept");
        let entries: Vec<&XmlElement> = playlist.children_named("entry").collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].attr("out"), Some("00:00:00.160"));
    }

    #[test]
    fn timecode_roundtrips_at_60fps() {
        for frame in [0i64, 1, 30, 59, 60, 3600, 7199] {
            let text = format_frames(frame, 60, 1);
            assert_eq!(parse_frames(&text, 60, 1), Some(frame), "{text}");
        }
        assert_eq!(format_frames(30, 60, 1), "00:00:00.500");
        assert_eq!(parse_frames("125", 25, 1), Some(125));
        assert_eq!(parse_frames("00:01:59.983", 60, 1), Some(7199));
    }
}
