//! FCP-style Library metadata stored on bin sources.
//!
//! Favorite flags and keywords live in the existing `Source.extra` map so the
//! `Source` wire shape (and every existing constructor) stays compatible. The
//! keys are canonical and Kdenlive properties use the same names, which lets
//! the bridge round-trip them without a schema change.

use crate::model::Source;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Extra/property key holding a favorite flag (`"1"` when set; absent when not).
pub const WIDEVIDEO_FAVORITE_PROPERTY: &str = "widevideo:favorite";
/// Extra/property key holding comma-separated keywords (absent when empty).
pub const WIDEVIDEO_KEYWORDS_PROPERTY: &str = "widevideo:keywords";
/// Extra/property key holding the UTC import timestamp (ISO 8601, optional).
pub const WIDEVIDEO_ADDED_PROPERTY: &str = "widevideo:added";
/// Maximum number of distinct keywords on one source.
pub const MAX_KEYWORDS: usize = 32;
/// Maximum characters in one keyword (after trimming).
pub const MAX_KEYWORD_CHARS: usize = 40;

/// Typed view of a bin source's favorite flag and keywords.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceMetadata {
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// Read a source's favorite flag and keywords. Reading is deliberately lenient:
/// older or hand-edited files with `"true"` or extra spacing still load.
pub fn source_metadata(source: &Source) -> SourceMetadata {
    metadata_from_extra(&source.extra)
}

/// Lenient read from `Source.extra`.
pub fn metadata_from_extra(extra: &BTreeMap<String, String>) -> SourceMetadata {
    let favorite = extra
        .get(WIDEVIDEO_FAVORITE_PROPERTY)
        .map(|raw| {
            let value = raw.trim();
            value == "1" || value.eq_ignore_ascii_case("true")
        })
        .unwrap_or(false);
    let keywords = extra
        .get(WIDEVIDEO_KEYWORDS_PROPERTY)
        .map(|raw| parse_keywords(raw))
        .unwrap_or_default();
    SourceMetadata { favorite, keywords }
}

/// Parse comma-separated keywords leniently: trim entries, drop empties and
/// remove case-insensitive duplicates while keeping the first spelling/order.
pub fn parse_keywords(raw: &str) -> Vec<String> {
    let mut keywords = Vec::new();
    for part in raw.split(',') {
        let keyword = part.trim();
        if keyword.is_empty() {
            continue;
        }
        if !keywords
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(keyword))
        {
            keywords.push(keyword.to_string());
        }
    }
    keywords
}

/// Encode already-normalized keywords into the canonical extra value.
pub fn encode_keywords(keywords: &[String]) -> String {
    keywords.join(", ")
}

/// Validate and canonicalize client-supplied keywords: 1..=40 characters each,
/// no commas or control characters, case-insensitively de-duplicated, at most
/// 32 entries (empty input clears keywords).
pub fn normalize_keywords(input: &[String]) -> Result<Vec<String>, String> {
    let mut keywords: Vec<String> = Vec::new();
    for raw in input {
        let keyword = raw.trim();
        if keyword.is_empty() {
            return Err("keywords must not be empty".into());
        }
        if keyword.contains(',') {
            return Err(format!("keyword '{keyword}' must not contain a comma"));
        }
        if keyword.chars().any(char::is_control) {
            return Err(format!("keyword '{keyword}' contains control characters"));
        }
        let length = keyword.chars().count();
        if length > MAX_KEYWORD_CHARS {
            return Err(format!(
                "keyword '{keyword}' is {length} characters (maximum {MAX_KEYWORD_CHARS})"
            ));
        }
        if !keywords
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(keyword))
        {
            keywords.push(keyword.to_string());
        }
        if keywords.len() > MAX_KEYWORDS {
            return Err(format!("a source can have at most {MAX_KEYWORDS} keywords"));
        }
    }
    Ok(keywords)
}

/// Write canonical metadata keys into `extra`, removing keys whose value is
/// empty/cleared. Every other extra key (such as `widevideo:producer`) is kept.
pub fn write_metadata(extra: &mut BTreeMap<String, String>, metadata: &SourceMetadata) {
    if metadata.favorite {
        extra.insert(WIDEVIDEO_FAVORITE_PROPERTY.to_string(), "1".to_string());
    } else {
        extra.remove(WIDEVIDEO_FAVORITE_PROPERTY);
    }
    if metadata.keywords.is_empty() {
        extra.remove(WIDEVIDEO_KEYWORDS_PROPERTY);
    } else {
        extra.insert(
            WIDEVIDEO_KEYWORDS_PROPERTY.to_string(),
            encode_keywords(&metadata.keywords),
        );
    }
}

/// Apply metadata to a source in place.
pub fn set_source_metadata(source: &mut Source, metadata: &SourceMetadata) {
    write_metadata(&mut source.extra, metadata);
}

/// Canonicalize metadata keys already present on an `AddSource` payload. Absent
/// keys stay absent; an empty keyword value drops the key.
pub fn normalize_source_extra(extra: &mut BTreeMap<String, String>) -> Result<(), String> {
    let has_favorite = extra.contains_key(WIDEVIDEO_FAVORITE_PROPERTY);
    let has_keywords = extra.contains_key(WIDEVIDEO_KEYWORDS_PROPERTY);
    if !has_favorite && !has_keywords {
        return Ok(());
    }
    let metadata = metadata_from_extra(extra);
    let keywords = normalize_keywords(&metadata.keywords)?;
    let normalized = SourceMetadata {
        favorite: metadata.favorite,
        keywords,
    };
    write_metadata(extra, &normalized);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, EngineError};
    use crate::model::{Clip, Profile, Project, Track, TrackKind};
    use crate::operation::{Operation, Transaction};
    use crate::time::Frame;

    fn source_with_extra() -> Source {
        let mut extra = BTreeMap::new();
        extra.insert("widevideo:producer".into(), "chain7".into());
        extra.insert(WIDEVIDEO_FAVORITE_PROPERTY.into(), "true".into());
        extra.insert(WIDEVIDEO_KEYWORDS_PROPERTY.into(), " Interview, interview ,B-Roll".into());
        Source {
            id: "src-1".into(),
            service: "avformat-novalidate".into(),
            resource: "clip.mp4".into(),
            length: Some(Frame(500)),
            caption: None,
            hash: None,
            extra,
            title: None,
        }
    }

    fn engine_with_source(source: Source) -> Engine {
        let mut project = Project::empty("Library", Profile::hd_1080p25());
        project.bin.push(source);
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
                label: None,
                color: None,
            }],
            effects: Vec::new(),
        });
        Engine::new(project).unwrap()
    }

    #[test]
    fn metadata_helpers_normalize_read_and_reject() {
        let source = source_with_extra();
        let metadata = source_metadata(&source);
        assert!(metadata.favorite);
        assert_eq!(metadata.keywords, vec!["Interview", "B-Roll"]);

        assert_eq!(
            normalize_keywords(&["  Interview ".into(), "interview".into(), "B-Roll".into()]),
            Ok(vec!["Interview".to_string(), "B-Roll".to_string()])
        );
        assert!(normalize_keywords(&["".into()]).is_err());
        assert!(normalize_keywords(&["two, words".into()]).is_err());
        assert!(normalize_keywords(&["line\nbreak".into()]).is_err());
        assert!(normalize_keywords(&["x".repeat(MAX_KEYWORD_CHARS + 1)]).is_err());
        let too_many: Vec<String> = (0..=MAX_KEYWORDS).map(|n| format!("tag-{n}")).collect();
        assert!(normalize_keywords(&too_many).is_err());

        let mut extra = BTreeMap::new();
        extra.insert(WIDEVIDEO_FAVORITE_PROPERTY.into(), "0".into());
        extra.insert(WIDEVIDEO_KEYWORDS_PROPERTY.into(), "  a , , A , b ".into());
        let parsed = metadata_from_extra(&extra);
        assert!(!parsed.favorite);
        assert_eq!(parsed.keywords, vec!["a", "b"]);
        assert_eq!(encode_keywords(&parsed.keywords), "a, b");
    }

    #[test]
    fn set_source_metadata_is_atomic_undoable_and_preserves_other_extra() {
        let engine = engine_with_source(source_with_extra());
        let before = engine.project().bin[0].extra.clone();

        let mut engine = engine;
        let tx = Transaction::new(
            "favorite and tag",
            "human",
            vec![Operation::SetSourceMetadata {
                source_id: "src-1".into(),
                favorite: true,
                keywords: vec!["  Hero ".into(), "hero".into(), "Night".into()],
            }],
        );
        engine.apply(tx).unwrap();
        let stored = &engine.project().bin[0];
        assert_eq!(stored.extra.get("widevideo:producer").map(String::as_str), Some("chain7"));
        assert_eq!(stored.extra.get(WIDEVIDEO_FAVORITE_PROPERTY).map(String::as_str), Some("1"));
        assert_eq!(stored.extra.get(WIDEVIDEO_KEYWORDS_PROPERTY).map(String::as_str), Some("Hero, Night"));

        let err = engine
            .apply(Transaction::new(
                "no-op",
                "human",
                vec![Operation::SetSourceMetadata {
                    source_id: "src-1".into(),
                    favorite: true,
                    keywords: vec!["hero".into(), "night".into()],
                }],
            ))
            .unwrap_err();
        assert!(matches!(err, EngineError::InvalidOperation(_)));
        assert!(err.to_string().contains("unchanged"));

        for (label, op) in [
            (
                "unknown source",
                Operation::SetSourceMetadata {
                    source_id: "missing".into(),
                    favorite: true,
                    keywords: Vec::new(),
                },
            ),
            (
                "bad keyword",
                Operation::SetSourceMetadata {
                    source_id: "src-1".into(),
                    favorite: false,
                    keywords: vec!["bad, keyword".into()],
                },
            ),
        ] {
            assert!(engine
                .apply(Transaction::new(label, "human", vec![op]))
                .is_err());
        }
        // Rejections leave the committed metadata untouched.
        assert_eq!(engine.project().bin[0].extra, {
            let mut expected = before.clone();
            expected.insert(WIDEVIDEO_FAVORITE_PROPERTY.into(), "1".into());
            expected.insert(WIDEVIDEO_KEYWORDS_PROPERTY.into(), "Hero, Night".into());
            expected
        });

        // Undo restores the previous typed metadata (canonicalized) and keeps
        // every other extra key intact.
        engine.undo("human").unwrap();
        let mut expected_previous = BTreeMap::new();
        expected_previous.insert("widevideo:producer".into(), "chain7".into());
        expected_previous.insert(WIDEVIDEO_FAVORITE_PROPERTY.into(), "1".into());
        expected_previous.insert(WIDEVIDEO_KEYWORDS_PROPERTY.into(), "Interview, B-Roll".into());
        assert_eq!(engine.project().bin[0].extra, expected_previous);
        engine.redo("human").unwrap();
        assert_eq!(engine.project().bin[0].extra.get(WIDEVIDEO_KEYWORDS_PROPERTY).map(String::as_str), Some("Hero, Night"));

        // Clearing both keys removes them and undo restores them exactly.
        engine
            .apply(Transaction::new(
                "clear metadata",
                "human",
                vec![Operation::SetSourceMetadata {
                    source_id: "src-1".into(),
                    favorite: false,
                    keywords: Vec::new(),
                }],
            ))
            .unwrap();
        assert!(!engine.project().bin[0].extra.contains_key(WIDEVIDEO_FAVORITE_PROPERTY));
        assert!(!engine.project().bin[0].extra.contains_key(WIDEVIDEO_KEYWORDS_PROPERTY));
        engine.undo("human").unwrap();
        let restored = &engine.project().bin[0].extra;
        assert_eq!(restored.get(WIDEVIDEO_FAVORITE_PROPERTY).map(String::as_str), Some("1"));
        assert_eq!(restored.get(WIDEVIDEO_KEYWORDS_PROPERTY).map(String::as_str), Some("Hero, Night"));
    }

    #[test]
    fn add_source_canonicalizes_library_metadata() {
        let mut engine = engine_with_source(source_with_extra());
        let mut source = source_with_extra();
        source.id = "src-2".into();
        source.extra.insert(WIDEVIDEO_FAVORITE_PROPERTY.into(), "yes".into());
        source.extra.insert(WIDEVIDEO_KEYWORDS_PROPERTY.into(), " A , a ,b ".into());
        engine
            .apply(Transaction::new(
                "add tagged source",
                "human",
                vec![Operation::AddSource { source }],
            ))
            .unwrap();
        let added = engine.project().bin.iter().find(|s| s.id == "src-2").unwrap();
        assert!(!added.extra.contains_key(WIDEVIDEO_FAVORITE_PROPERTY));
        assert_eq!(added.extra.get(WIDEVIDEO_KEYWORDS_PROPERTY).map(String::as_str), Some("A, b"));
    }
}
