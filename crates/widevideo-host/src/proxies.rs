//! Editing proxies: small FFmpeg transcodes of heavy bin media.
//!
//! Proxies live next to the session (`<session>/proxies/`) with an
//! `index.json` mapping bin sources to proxy files. The project model is never
//! rewritten: preview playback swaps resource paths in a throw-away copy of
//! the materialised `.kdenlive`, so exports, journals and undo stay exact.

use crate::error::HostError;
use crate::media::{probe_media, resolve_sibling_tool, resolve_tool};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const PROXY_DIR: &str = "proxies";
const INDEX_FILE: &str = "index.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProxyRecord {
    pub source_id: String,
    /// Resource string as stored in the project bin (used to locate it in XML).
    pub resource: String,
    pub proxy: String,
    pub target_height: u32,
    pub width: u32,
    pub height: u32,
    pub original_bytes: u64,
    /// Modification time of the original when the proxy was built (nanoseconds
    /// since the Unix epoch). Missing on records written before freshness
    /// tracking existed; those fall back to comparing `original_bytes`.
    #[serde(default)]
    pub original_mtime_ns: Option<u64>,
    pub proxy_bytes: u64,
    pub generated_at: u64,
}

/// Whether an indexed proxy still matches the source media on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyFreshness {
    Fresh,
    Stale,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProxyRemoval {
    pub removed_records: usize,
    pub removed_files: Vec<String>,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ProxyIndex {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    proxies: Vec<ProxyRecord>,
}

pub fn proxy_dir(session_dir: &Path) -> PathBuf {
    session_dir.join(PROXY_DIR)
}

fn index_path(session_dir: &Path) -> PathBuf {
    proxy_dir(session_dir).join(INDEX_FILE)
}

/// Load the proxy index. A missing index is an empty list; a corrupt index is
/// treated as empty too (proxies are a cache, never project data).
pub fn load_index(session_dir: &Path) -> Vec<ProxyRecord> {
    let Ok(text) = fs::read_to_string(index_path(session_dir)) else {
        return Vec::new();
    };
    serde_json::from_str::<ProxyIndex>(&text)
        .map(|index| index.proxies)
        .unwrap_or_default()
}

pub fn save_index(session_dir: &Path, proxies: &[ProxyRecord]) -> Result<(), HostError> {
    let dir = proxy_dir(session_dir);
    fs::create_dir_all(&dir).map_err(|err| HostError::io("failed to create proxy dir", err))?;
    let index = ProxyIndex {
        version: 1,
        proxies: proxies.to_vec(),
    };
    let text = serde_json::to_string_pretty(&index)
        .map_err(|err| HostError::Session(format!("failed to encode proxy index: {err}")))?;
    let tmp = dir.join("index.json.tmp");
    fs::write(&tmp, text).map_err(|err| HostError::io("failed to write proxy index", err))?;
    fs::rename(&tmp, index_path(session_dir))
        .map_err(|err| HostError::io("failed to replace proxy index", err))?;
    Ok(())
}

/// True when a bin resource looks like a decodable media file rather than a
/// generator (`<producer>`, `black`, colour names).
pub fn is_proxy_candidate(resource: &str) -> bool {
    let r = resource.trim();
    if r.is_empty() || r.starts_with('<') || r.contains("://") {
        return false;
    }
    // Audio-only media has no picture to proxy; skip it up front so the UI
    // never offers a proxy that ffmpeg would refuse to make.
    let extension = Path::new(r)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(
        extension.as_str(),
        "wav" | "mp3" | "flac" | "m4a" | "ogg" | "aac" | "opus" | "aiff" | "aif" | "wma"
    ) {
        return false;
    }
    !matches!(
        r.to_ascii_lowercase().as_str(),
        "black" | "white" | "red" | "green" | "blue" | "yellow" | "transparent" | "0"
    )
}

pub fn resolve_source_path(source_dir: &Path, resource: &str) -> PathBuf {
    let path = Path::new(resource);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        source_dir.join(path)
    }
}

/// Modification time of `path` in nanoseconds since the Unix epoch.
pub fn file_modified_ns(path: &Path) -> Option<u64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let duration = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    u64::try_from(duration.as_nanos()).ok()
}

/// Compare an indexed proxy with its source media. A proxy is stale when the
/// original's size changed or its modification time no longer matches the
/// recorded fingerprint. Records without a recorded mtime (older indexes) only
/// check the size. A missing original leaves the proxy usable for preview.
pub fn record_freshness(record: &ProxyRecord, original: &Path) -> ProxyFreshness {
    if record.proxy.is_empty() || !Path::new(&record.proxy).exists() {
        return ProxyFreshness::Missing;
    }
    if !original.exists() {
        return ProxyFreshness::Fresh;
    }
    let current_bytes = fs::metadata(original).map(|m| m.len()).unwrap_or(0);
    if current_bytes != record.original_bytes {
        return ProxyFreshness::Stale;
    }
    if let Some(recorded_ns) = record.original_mtime_ns {
        if file_modified_ns(original) != Some(recorded_ns) {
            return ProxyFreshness::Stale;
        }
    }
    ProxyFreshness::Fresh
}

fn sanitize_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if cleaned.is_empty() {
        "source".into()
    } else {
        cleaned
    }
}

/// Proxy height for a source with `original_height`: an explicit request wins
/// (clamped to 64..=2160 and never above the source), otherwise 540p for
/// 1080p+ media, 480p for anything above 540 lines, and no downscale for small
/// clips.
pub fn target_height(original_height: u32, requested: Option<u32>) -> u32 {
    let even = |h: u32| (h / 2 * 2).max(2);
    let auto = if original_height >= 1080 {
        540
    } else if original_height > 540 {
        480
    } else {
        original_height
    };
    let wanted = requested.map(|h| h.clamp(64, 2160)).unwrap_or(auto);
    if original_height > 0 {
        even(wanted.min(original_height))
    } else {
        even(wanted)
    }
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Rewrite every bin resource that has a proxy to its proxy file. Returns the
/// rewritten XML plus the number of `resource` properties swapped.
pub fn proxy_project_xml(xml: &str, proxies: &[ProxyRecord]) -> (String, usize) {
    let mut out = xml.to_string();
    let mut swapped = 0usize;
    for record in proxies {
        if record.resource.is_empty() || record.proxy.is_empty() {
            continue;
        }
        // The proxy must have been built from this exact resource string and
        // still exist on disk.
        if !Path::new(&record.proxy).exists() {
            continue;
        }
        let escaped_source = xml_escape(&record.resource);
        let escaped_proxy = xml_escape(&record.proxy);
        let needle = format!("<property name=\"resource\">{escaped_source}</property>");
        let replacement = format!("<property name=\"resource\">{escaped_proxy}</property>");
        let hits = out.matches(&needle).count();
        if hits > 0 {
            out = out.replace(&needle, &replacement);
            swapped += hits;
        }
        // Speed-changed clips are stored by Kdenlive as `timewarp` producers
        // whose resource carries a numeric speed prefix (`2:<resource>`) and
        // whose `warp_resource` holds the plain path. Swap both so proxy
        // playback covers them too; each producer counts as one swap.
        let (rewritten, timewarp_hits) =
            swap_timewarp_producers(&out, &escaped_source, &escaped_proxy);
        out = rewritten;
        swapped += timewarp_hits;
    }
    (out, swapped)
}

/// Rewrite timewarp producers that reference `escaped_resource`. Each producer
/// gets its speed-prefixed `resource` and companion `warp_resource` swapped
/// together; returns the rewritten XML and the number of producers swapped.
fn swap_timewarp_producers(xml: &str, escaped_resource: &str, escaped_proxy: &str) -> (String, usize) {
    let mut result = String::with_capacity(xml.len());
    let mut rest = xml;
    let mut hits = 0usize;
    while let Some(open) = rest.find("<producer ") {
        let Some(end_rel) = rest[open..].find("</producer>") else {
            break;
        };
        let end = open + end_rel + "</producer>".len();
        result.push_str(&rest[..open]);
        let mut block = rest[open..end].to_string();
        let block_hits = swap_timewarp_resources(&mut block, escaped_resource, escaped_proxy);
        if block_hits > 0 {
            let warp_needle =
                format!("<property name=\"warp_resource\">{escaped_resource}</property>");
            let warp_replacement =
                format!("<property name=\"warp_resource\">{escaped_proxy}</property>");
            block = block.replace(&warp_needle, &warp_replacement);
            hits += block_hits;
        }
        result.push_str(&block);
        rest = &rest[end..];
    }
    result.push_str(rest);
    (result, hits)
}

/// Rewrite `resource` properties of `timewarp` producers that look like
/// `<speed>:<escaped_resource>`. Returns the number of properties rewritten.
fn swap_timewarp_resources(out: &mut String, escaped_resource: &str, escaped_proxy: &str) -> usize {
    let open = "<property name=\"resource\">";
    let suffix = format!(":{escaped_resource}</property>");
    let mut hits = 0usize;
    let mut search_from = 0usize;
    while let Some(pos) = out[search_from..].find(&suffix) {
        let suffix_start = search_from + pos;
        let suffix_end = suffix_start + suffix.len();
        let Some(open_rel) = out[..suffix_start].rfind(open) else {
            break;
        };
        let speed_start = open_rel + open.len();
        let speed = out[speed_start..suffix_start].to_string();
        if !speed.is_empty() && speed.parse::<f64>().is_ok() {
            let replacement = format!("{open}{speed}:{escaped_proxy}</property>");
            out.replace_range(open_rel..suffix_end, &replacement);
            hits += 1;
            search_from = open_rel + replacement.len();
        } else {
            search_from = suffix_end;
        }
    }
    hits
}

pub fn proxy_file_path(session_dir: &Path, source_id: &str, height: u32) -> PathBuf {
    proxy_dir(session_dir).join(format!("{}-{}p.mp4", sanitize_id(source_id), height))
}

pub struct ProxyBuild {
    pub record: ProxyRecord,
    pub replaced_existing: bool,
}

/// Build (or reuse) a proxy for one bin source. `probe_original` runs FFprobe
/// on the original file to pick the target height and skip audio-only media.
pub fn build_proxy(
    session_dir: &Path,
    source_id: &str,
    resource: &str,
    original: &Path,
    explicit_height: Option<u32>,
    force: bool,
    existing: &[ProxyRecord],
    now_unix: u64,
) -> Result<ProxyBuild, String> {
    if !is_proxy_candidate(resource) {
        return Err("not a file-backed media source".into());
    }
    if !original.exists() {
        return Err(format!("source file not found: {}", original.display()));
    }
    let ffprobe = resolve_tool(None, "WIDEVIDEO_FFPROBE", "ffprobe.exe", "ffprobe.exe");
    let summary = probe_media(&ffprobe, original).map_err(|e| e.to_string())?;
    let Some(video) = &summary.video else {
        return Err("source has no video stream".into());
    };
    let orig_height = video.height.unwrap_or(0);
    let height = target_height(orig_height, explicit_height);
    let proxy_path = proxy_file_path(session_dir, source_id, height);

    let cached = existing.iter().find(|p| {
        p.source_id == source_id
            && p.resource == resource
            && p.target_height == height
            && Path::new(&p.proxy).exists()
    });
    if let Some(record) = cached {
        // A proxy whose source changed since it was generated is rebuilt even
        // without `force`; only fresh proxies are reused.
        if !force && record_freshness(record, original) == ProxyFreshness::Fresh {
            return Ok(ProxyBuild {
                record: record.clone(),
                replaced_existing: false,
            });
        }
    }

    let ffmpeg = resolve_sibling_tool(None, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", &ffprobe);
    if let Some(parent) = proxy_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create proxy dir: {e}"))?;
    }
    let tmp_path = proxy_path.with_extension("tmp.mp4");
    let scale = format!("scale=-2:{height}");
    let output = Command::new(&ffmpeg)
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-y")
        .arg("-i")
        .arg(original)
        .arg("-map")
        .arg("0:v:0")
        .arg("-map")
        .arg("0:a:0?")
        .arg("-vf")
        .arg(&scale)
        .arg("-c:v")
        .arg("libx264")
        .arg("-preset")
        .arg("veryfast")
        .arg("-crf")
        .arg("26")
        .arg("-pix_fmt")
        .arg("yuv420p")
        .arg("-c:a")
        .arg("aac")
        .arg("-b:a")
        .arg("128k")
        .arg("-movflags")
        .arg("+faststart")
        .arg(&tmp_path)
        .output()
        .map_err(|e| format!("failed to launch {}: {e}", ffmpeg.display()))?;
    if !output.status.success() {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "ffmpeg proxy transcode failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    if proxy_path.exists() {
        fs::remove_file(&proxy_path).map_err(|e| format!("failed to replace old proxy: {e}"))?;
    }
    fs::rename(&tmp_path, &proxy_path).map_err(|e| format!("failed to place proxy: {e}"))?;

    let proxy_summary = probe_media(&ffprobe, &proxy_path).ok();
    let (width, out_height) = proxy_summary
        .as_ref()
        .and_then(|s| s.video.as_ref())
        .map(|v| (v.width.unwrap_or(0), v.height.unwrap_or(height)))
        .unwrap_or((0, height));
    let proxy_bytes = fs::metadata(&proxy_path).map(|m| m.len()).unwrap_or(0);
    let record = ProxyRecord {
        source_id: source_id.to_string(),
        resource: resource.to_string(),
        proxy: proxy_path.display().to_string(),
        target_height: height,
        width,
        height: out_height,
        original_bytes: fs::metadata(original).map(|m| m.len()).unwrap_or(0),
        original_mtime_ns: file_modified_ns(original),
        proxy_bytes,
        generated_at: now_unix,
    };
    Ok(ProxyBuild {
        record,
        replaced_existing: cached.is_some(),
    })
}

/// Upsert records by source id (and resource); keeps unrelated entries.
pub fn merge_records(existing: &mut Vec<ProxyRecord>, fresh: &[ProxyRecord]) {
    for record in fresh {
        if let Some(slot) = existing
            .iter_mut()
            .find(|p| p.source_id == record.source_id && p.resource == record.resource)
        {
            *slot = record.clone();
        } else {
            // A re-imported source under the same id with a new resource
            // supersedes stale entries for that id.
            existing.retain(|p| p.source_id != record.source_id);
            existing.push(record.clone());
        }
    }
}

/// Delete the proxy files and index records for one source id. Files in the
/// proxy directory named after the source (including orphans left by earlier
/// heights) are removed too, so a rebuild starts clean. Original media is
/// never touched.
pub fn delete_proxies(
    session_dir: &Path,
    source_id: &str,
    records: &mut Vec<ProxyRecord>,
) -> ProxyRemoval {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut removed_records = 0usize;
    let mut kept = Vec::with_capacity(records.len());
    for record in records.drain(..) {
        if record.source_id == source_id {
            removed_records += 1;
            if !record.proxy.is_empty() {
                candidates.push(PathBuf::from(&record.proxy));
            }
        } else {
            kept.push(record);
        }
    }
    *records = kept;
    let prefix = format!("{}-", sanitize_id(source_id));
    if let Ok(entries) = fs::read_dir(proxy_dir(session_dir)) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(&prefix) && name.ends_with(".mp4") {
                candidates.push(entry.path());
            }
        }
    }
    let mut removed_files = Vec::new();
    let mut freed_bytes = 0u64;
    for path in candidates {
        if removed_files
            .iter()
            .any(|existing| Path::new(existing) == path.as_path())
        {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if fs::remove_file(&path).is_ok() {
            freed_bytes += meta.len();
            removed_files.push(path.display().to_string());
        }
    }
    ProxyRemoval {
        removed_records,
        removed_files,
        freed_bytes,
    }
}

/// JSON view used by `media.proxies` / `media.proxy`.
pub fn proxies_json(proxies: &[ProxyRecord]) -> Value {
    serde_json::to_value(proxies).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, resource: &str, proxy: &str) -> ProxyRecord {
        ProxyRecord {
            source_id: id.into(),
            resource: resource.into(),
            proxy: proxy.into(),
            target_height: 480,
            width: 600,
            height: 480,
            original_bytes: 100,
            original_mtime_ns: None,
            proxy_bytes: 20,
            generated_at: 1,
        }
    }

    #[test]
    fn target_height_auto_and_explicit() {
        assert_eq!(target_height(2160, None), 540);
        assert_eq!(target_height(1080, None), 540);
        assert_eq!(target_height(1080, Some(720)), 720);
        assert_eq!(target_height(576, None), 480);
        assert_eq!(target_height(480, None), 480);
        assert_eq!(target_height(576, Some(2160)), 576);
        assert_eq!(target_height(1080, Some(10)), 64);
        assert_eq!(target_height(0, Some(360)), 360);
    }

    #[test]
    fn proxy_candidates_skip_generators() {
        assert!(is_proxy_candidate("C:\\media\\clip.mp4"));
        assert!(is_proxy_candidate("media/clip.mp4"));
        assert!(!is_proxy_candidate(""));
        assert!(!is_proxy_candidate("<producer>"));
        assert!(!is_proxy_candidate("black"));
        assert!(!is_proxy_candidate("0"));
        assert!(!is_proxy_candidate("https://example.com/a.mp4"));
        // Audio-only media has no picture to proxy.
        assert!(!is_proxy_candidate("C:\\media\\voice.wav"));
        assert!(!is_proxy_candidate("music/theme.MP3"));
    }

    #[test]
    fn project_swap_rewrites_only_proxied_resources() {
        let xml = "<kdenlive>\
<property name=\"resource\">C:\\a &amp; b\\clip.mp4</property>\
<property name=\"resource\">other.mp4</property>\
<property name=\"resource\">C:\\a &amp; b\\clip.mp4</property>\
</kdenlive>";
        let missing = record("s1", "C:\\a & b\\clip.mp4", "C:\\does-not-exist\\proxy.mp4");
        // A record whose proxy file is missing never rewrites anything.
        let (unchanged, swapped) = proxy_project_xml(xml, &[missing]);
        assert_eq!(swapped, 0);
        assert_eq!(unchanged, xml);

        // A record whose proxy file exists rewrites every matching resource.
        let dir = std::env::temp_dir().join(format!("widevideo-proxy-swap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let proxy_file = dir.join("s1-480p.mp4");
        fs::write(&proxy_file, b"x").unwrap();
        let proxy_text = proxy_file.display().to_string();
        let existing = record("s1", "C:\\a & b\\clip.mp4", &proxy_text);
        let (out, swapped) = proxy_project_xml(xml, &[existing]);
        assert_eq!(swapped, 2);
        assert!(out.contains(&format!("<property name=\"resource\">{proxy_text}</property>")));
        assert!(out.contains("<property name=\"resource\">other.mp4</property>"));
        assert!(!out.contains("clip.mp4"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_swap_rewrites_timewarp_producers() {
        let dir = std::env::temp_dir().join(format!(
            "widevideo-proxy-timewarp-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let proxy_file = dir.join("s1-480p.mp4");
        fs::write(&proxy_file, b"x").unwrap();
        let proxy_text = proxy_file.display().to_string();
        let existing = record("s1", "C:\\a & b\\clip.mp4", &proxy_text);
        let xml = "<kdenlive>\
<producer id=\"producer6\">\
<property name=\"resource\">2:C:\\a &amp; b\\clip.mp4</property>\
<property name=\"mlt_service\">timewarp</property>\
<property name=\"warp_resource\">C:\\a &amp; b\\clip.mp4</property>\
</producer>\
<producer id=\"producer7\">\
<property name=\"resource\">fast:C:\\a &amp; b\\clip.mp4</property>\
<property name=\"warp_resource\">C:\\a &amp; b\\clip.mp4</property>\
</producer>\
</kdenlive>";
        let (out, swapped) = proxy_project_xml(xml, std::slice::from_ref(&existing));
        assert_eq!(swapped, 1);
        let escaped_proxy = proxy_text.replace('&', "&amp;");
        assert!(out.contains(&format!(
            "<property name=\"resource\">2:{escaped_proxy}</property>"
        )), "{out}");
        assert_eq!(
            out.matches(&format!(
                "<property name=\"warp_resource\">{escaped_proxy}</property>"
            ))
            .count(),
            1,
            "{out}"
        );
        // A non-numeric prefix is not a timewarp speed and stays untouched,
        // including its warp_resource.
        assert!(out.contains("<property name=\"resource\">fast:C:\\a &amp; b\\clip.mp4</property>"), "{out}");
        assert!(!out.contains("2:C:\\a &amp; b\\clip.mp4"), "{out}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_records_replaces_by_source_and_keeps_others() {
        let mut existing = vec![
            record("s1", "a.mp4", "p/a.mp4"),
            record("s2", "b.mp4", "p/b.mp4"),
        ];
        let mut updated = record("s1", "a.mp4", "p/a2.mp4");
        updated.height = 720;
        merge_records(&mut existing, &[updated.clone()]);
        assert_eq!(existing.len(), 2);
        assert_eq!(existing[0].proxy, "p/a2.mp4");
        assert_eq!(existing[0].height, 720);
        assert_eq!(existing[1].source_id, "s2");

        // A re-imported source under the same id supersedes the stale entry.
        let moved = record("s1", "moved.mp4", "p/moved.mp4");
        merge_records(&mut existing, &[moved]);
        assert_eq!(existing.len(), 2);
        assert!(existing.iter().any(|r| r.source_id == "s1" && r.resource == "moved.mp4"));
        assert!(existing.iter().any(|r| r.source_id == "s2"));
    }

    #[test]
    fn index_roundtrips_and_tolerates_corruption() {
        let dir = std::env::temp_dir().join(format!("widevideo-proxy-index-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(load_index(&dir).is_empty());

        let records = vec![record("s1", "a.mp4", "p/a.mp4")];
        save_index(&dir, &records).unwrap();
        assert_eq!(load_index(&dir), records);

        fs::write(proxy_dir(&dir).join(INDEX_FILE), "{not json").unwrap();
        assert!(load_index(&dir).is_empty(), "corrupt index should read as empty");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn freshness_detects_changed_size_and_mtime() {
        let dir = std::env::temp_dir().join(format!("widevideo-proxy-fresh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let original = dir.join("orig.mp4");
        let proxy_file = dir.join("s1-480p.mp4");
        fs::write(&original, b"abc").unwrap();
        fs::write(&proxy_file, b"p").unwrap();
        let mut rec = record("s1", "orig.mp4", &proxy_file.display().to_string());
        rec.original_bytes = 3;
        rec.original_mtime_ns = file_modified_ns(&original);

        // Matching size and mtime: fresh.
        assert_eq!(record_freshness(&rec, &original), ProxyFreshness::Fresh);

        // A different recorded mtime is stale even when the size matches.
        let mut old_mtime = rec.clone();
        old_mtime.original_mtime_ns = Some(rec.original_mtime_ns.unwrap() + 1);
        assert_eq!(record_freshness(&old_mtime, &original), ProxyFreshness::Stale);

        // A size change is stale.
        let mut wrong_size = rec.clone();
        wrong_size.original_bytes = 4;
        assert_eq!(record_freshness(&wrong_size, &original), ProxyFreshness::Stale);

        // Legacy records without a fingerprint only compare the size.
        let mut legacy = rec.clone();
        legacy.original_mtime_ns = None;
        assert_eq!(record_freshness(&legacy, &original), ProxyFreshness::Fresh);

        // Missing proxy file -> Missing; missing original leaves the proxy usable.
        fs::remove_file(&proxy_file).unwrap();
        assert_eq!(record_freshness(&rec, &original), ProxyFreshness::Missing);
        fs::write(&proxy_file, b"p").unwrap();
        fs::remove_file(&original).unwrap();
        assert_eq!(record_freshness(&rec, &original), ProxyFreshness::Fresh);

        // Rewriting the same-size original after a pause changes its mtime.
        fs::write(&original, b"abc").unwrap();
        rec.original_mtime_ns = file_modified_ns(&original);
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write(&original, b"abc").unwrap();
        assert_eq!(record_freshness(&rec, &original), ProxyFreshness::Stale);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_proxies_removes_records_files_and_orphans() {
        let dir = std::env::temp_dir().join(format!("widevideo-proxy-del-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pdir = proxy_dir(&dir);
        fs::create_dir_all(&pdir).unwrap();
        let s1_480 = pdir.join("s1-480p.mp4");
        let s1_240 = pdir.join("s1-240p.mp4");
        let s2_480 = pdir.join("s2-480p.mp4");
        fs::write(&s1_480, b"aaaa").unwrap();
        fs::write(&s1_240, b"bb").unwrap();
        fs::write(&s2_480, b"cccc").unwrap();
        let mut records = vec![
            record("s1", "a.mp4", &s1_480.display().to_string()),
            record("s2", "b.mp4", &s2_480.display().to_string()),
        ];
        // Also leave an unrelated non-proxy file that must survive.
        fs::write(pdir.join("s1-notes.txt"), b"keep").unwrap();

        let removal = delete_proxies(&dir, "s1", &mut records);
        assert_eq!(removal.removed_records, 1);
        assert_eq!(removal.removed_files.len(), 2);
        assert_eq!(removal.freed_bytes, 6);
        assert!(!s1_480.exists() && !s1_240.exists());
        assert!(s2_480.exists());
        assert!(pdir.join("s1-notes.txt").exists());
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source_id, "s2");

        // Deleting a source with no proxy is a quiet no-op.
        let none = delete_proxies(&dir, "s9", &mut records);
        assert_eq!(none.removed_records, 0);
        assert!(none.removed_files.is_empty());
        assert_eq!(none.freed_bytes, 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
