//! Reusable project templates (project presets).
//!
//! A project template captures the setup a new project starts with: profile
//! (resolution and frame rate), track layout (kind, name, height) and the
//! recommended render preset. Built-ins cover common social, cinematic,
//! YouTube and podcast formats; any existing project can be captured into a
//! template and saved as a JSON preset file. Creating a session from a
//! template builds an empty Kdenlive project with those tracks and hands it
//! to the normal session store, so every edit, undo and save works as usual.

use crate::error::HostError;
use crate::jobs;
use crate::session::Session;
use widevideo_core::{FrameRate, Profile, Project, Track, TrackKind};
use widevideo_project::{import_kdenlive, sync_kdenlive, XmlDocument};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectTemplateTrack {
    pub kind: TrackKind,
    pub name: String,
    #[serde(default = "default_track_height")]
    pub height: u32,
}

fn default_track_height() -> u32 {
    67
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectTemplate {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub profile: Profile,
    #[serde(default)]
    pub tracks: Vec<ProjectTemplateTrack>,
    /// Built-in render preset recommended for the project (`jobs::presets`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_preset: Option<String>,
}

fn track(kind: TrackKind, name: &str, height: u32) -> ProjectTemplateTrack {
    ProjectTemplateTrack {
        kind,
        name: name.to_string(),
        height,
    }
}

fn profile(width: u32, height: u32, num: u32, den: u32, aspect: (u32, u32), label: &str) -> Profile {
    Profile {
        width,
        height,
        frame_rate: FrameRate::new(num, den).expect("valid built-in frame rate"),
        progressive: true,
        sample_aspect_num: 1,
        sample_aspect_den: 1,
        display_aspect_num: aspect.0,
        display_aspect_den: aspect.1,
        colorspace: 709,
        description: Some(label.to_string()),
    }
}

const AUDIO_HEIGHT: u32 = 50;

/// Built-in project templates, in display order.
pub fn builtin_project_templates() -> Vec<ProjectTemplate> {
    vec![
        ProjectTemplate {
            id: "vertical-1080p30".into(),
            name: "Vertical Social 1080p 30 fps".into(),
            description: "1080x1920 portrait timeline for Reels, Shorts and TikTok at 30 fps".into(),
            profile: profile(1080, 1920, 30, 1, (9, 16), "Vertical 1080p 30 fps"),
            tracks: vec![
                track(TrackKind::Audio, "Audio 1", AUDIO_HEIGHT),
                track(TrackKind::Audio, "Audio 2", AUDIO_HEIGHT),
                track(TrackKind::Video, "Video 1", 67),
                track(TrackKind::Video, "Overlay", 67),
            ],
            render_preset: Some("mp4_h264_web".into()),
        },
        ProjectTemplate {
            id: "vertical-1080p60".into(),
            name: "Vertical Social 1080p 60 fps".into(),
            description: "1080x1920 portrait timeline at 60 fps with an overlay and music track".into(),
            profile: profile(1080, 1920, 60, 1, (9, 16), "Vertical 1080p 60 fps"),
            tracks: vec![
                track(TrackKind::Audio, "Audio 1", AUDIO_HEIGHT),
                track(TrackKind::Audio, "Music", AUDIO_HEIGHT),
                track(TrackKind::Video, "Video 1", 67),
                track(TrackKind::Video, "Overlay", 67),
            ],
            render_preset: Some("mp4_h264_high".into()),
        },
        ProjectTemplate {
            id: "cinematic-4k24".into(),
            name: "Cinematic 4K 24 fps".into(),
            description: "3840x2160 24 fps timeline with four video layers and three audio tracks".into(),
            profile: profile(3840, 2160, 24, 1, (16, 9), "UHD 2160p 24 fps"),
            tracks: vec![
                track(TrackKind::Audio, "Audio 1", AUDIO_HEIGHT),
                track(TrackKind::Audio, "Audio 2", AUDIO_HEIGHT),
                track(TrackKind::Audio, "Music", AUDIO_HEIGHT),
                track(TrackKind::Video, "Video 1", 67),
                track(TrackKind::Video, "Video 2", 67),
                track(TrackKind::Video, "Overlay", 67),
                track(TrackKind::Video, "Titles", 67),
            ],
            render_preset: Some("mp4_h264_master".into()),
        },
        ProjectTemplate {
            id: "youtube-4k60".into(),
            name: "YouTube 4K 60 fps".into(),
            description: "3840x2160 60 fps timeline with three video layers and two audio tracks".into(),
            profile: profile(3840, 2160, 60, 1, (16, 9), "UHD 2160p 60 fps"),
            tracks: vec![
                track(TrackKind::Audio, "Audio 1", AUDIO_HEIGHT),
                track(TrackKind::Audio, "Music", AUDIO_HEIGHT),
                track(TrackKind::Video, "Video 1", 67),
                track(TrackKind::Video, "Video 2", 67),
                track(TrackKind::Video, "Overlay", 67),
            ],
            render_preset: Some("mp4_h264_high".into()),
        },
        ProjectTemplate {
            id: "podcast-1080p30".into(),
            name: "Podcast 1080p 30 fps".into(),
            description: "1920x1080 30 fps timeline with separate host and guest audio tracks".into(),
            profile: profile(1920, 1080, 30, 1, (16, 9), "HD 1080p 30 fps"),
            tracks: vec![
                track(TrackKind::Audio, "Host", AUDIO_HEIGHT),
                track(TrackKind::Audio, "Guest", AUDIO_HEIGHT),
                track(TrackKind::Video, "Camera", 67),
            ],
            render_preset: Some("mp4_h264_high".into()),
        },
        ProjectTemplate {
            id: "hd-1080p25".into(),
            name: "HD 1080p 25 fps".into(),
            description: "1920x1080 25 fps timeline with two video tracks and two audio tracks".into(),
            profile: Profile::hd_1080p25(),
            tracks: vec![
                track(TrackKind::Audio, "Audio 1", AUDIO_HEIGHT),
                track(TrackKind::Audio, "Audio 2", AUDIO_HEIGHT),
                track(TrackKind::Video, "Video 1", 67),
                track(TrackKind::Video, "Video 2", 67),
            ],
            render_preset: Some("mp4_h264_high".into()),
        },
    ]
}

fn normalize_template_id(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace('_', "-")
}

/// Find a built-in project template by id (case-insensitive, `_` = `-`).
pub fn lookup_project_template(name: &str) -> Result<ProjectTemplate, String> {
    let wanted = normalize_template_id(name);
    builtin_project_templates()
        .into_iter()
        .find(|template| normalize_template_id(&template.id) == wanted)
        .ok_or_else(|| {
            let known: Vec<String> = builtin_project_templates()
                .into_iter()
                .map(|template| template.id)
                .collect();
            format!(
                "unknown project template '{name}'; built-in templates: {}",
                known.join(", ")
            )
        })
}

/// Check a template's fields and the project it would create.
pub fn validate_project_template(template: &ProjectTemplate) -> Result<(), String> {
    let id = template.id.trim();
    if id.is_empty() {
        return Err("project template needs an id".into());
    }
    if id.len() > 64 {
        return Err(format!("project template id '{id}' is longer than 64 characters"));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "project template id '{id}' may contain only ASCII letters, digits, '-' and '_'"
        ));
    }
    if template.name.trim().is_empty() {
        return Err(format!("project template '{id}' needs a name"));
    }
    if template.tracks.is_empty() {
        return Err(format!("project template '{id}' has no tracks"));
    }
    if !template
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Video)
    {
        return Err(format!(
            "project template '{id}' needs at least one video track"
        ));
    }
    for (index, track) in template.tracks.iter().enumerate() {
        if track.name.trim().is_empty() {
            return Err(format!(
                "project template '{id}' track {} needs a name",
                index + 1
            ));
        }
        if !(24..=400).contains(&track.height) {
            return Err(format!(
                "project template '{id}' track '{}' height {} is outside 24..=400",
                track.name, track.height
            ));
        }
    }
    if let Some(preset) = &template.render_preset {
        if jobs::find_preset(preset).is_none() {
            return Err(format!(
                "project template '{id}' names unknown render preset '{preset}'"
            ));
        }
    }
    let project = project_from_template(template, &template.name)?;
    project
        .validate()
        .map_err(|err| format!("project template '{id}' is invalid: {err}"))
}

/// Build the empty project a template describes. Track ids follow the
/// Kdenlive convention: per-kind ordinals in track order (`a1`, `a2`, `v1`, ...).
pub fn project_from_template(template: &ProjectTemplate, name: &str) -> Result<Project, String> {
    validate_project_template_fields(template)?;
    let mut project = Project::empty(name, template.profile.clone());
    project.id = template.id.clone();
    let mut audio = 0usize;
    let mut video = 0usize;
    for track in &template.tracks {
        let id = match track.kind {
            TrackKind::Audio => {
                audio += 1;
                format!("a{audio}")
            }
            TrackKind::Video => {
                video += 1;
                format!("v{video}")
            }
        };
        project.sequence.tracks.push(Track {
            id,
            kind: track.kind,
            name: track.name.clone(),
            muted: false,
            hidden: false,
            locked: false,
            height: track.height,
            clips: Vec::new(),
            effects: Vec::new(),
        });
    }
    Ok(project)
}

/// Field checks without recursing into `project_from_template` (profile and
/// render preset are validated by [`validate_project_template`]).
fn validate_project_template_fields(template: &ProjectTemplate) -> Result<(), String> {
    let id = template.id.trim();
    if id.is_empty() {
        return Err("project template needs an id".into());
    }
    if id.len() > 64 {
        return Err(format!("project template id '{id}' is longer than 64 characters"));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "project template id '{id}' may contain only ASCII letters, digits, '-' and '_'"
        ));
    }
    if template.name.trim().is_empty() {
        return Err(format!("project template '{id}' needs a name"));
    }
    if template.tracks.is_empty() {
        return Err(format!("project template '{id}' has no tracks"));
    }
    if !template
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Video)
    {
        return Err(format!(
            "project template '{id}' needs at least one video track"
        ));
    }
    for (index, track) in template.tracks.iter().enumerate() {
        if track.name.trim().is_empty() {
            return Err(format!(
                "project template '{id}' track {} needs a name",
                index + 1
            ));
        }
        if !(24..=400).contains(&track.height) {
            return Err(format!(
                "project template '{id}' track '{}' height {} is outside 24..=400",
                track.name, track.height
            ));
        }
    }
    Ok(())
}

/// Capture an existing project's setup (profile and track layout) as a
/// reusable template. Clip content, media and markers are not copied.
pub fn project_template_from_project(
    project: &Project,
    id: &str,
    name: &str,
    description: &str,
) -> Result<ProjectTemplate, String> {
    let template = ProjectTemplate {
        id: id.trim().to_string(),
        name: if name.trim().is_empty() {
            id.trim().to_string()
        } else {
            name.trim().to_string()
        },
        description: description.trim().to_string(),
        profile: project.profile.clone(),
        tracks: project
            .sequence
            .tracks
            .iter()
            .map(|track| ProjectTemplateTrack {
                kind: track.kind,
                name: track.name.clone(),
                height: track.height,
            })
            .collect(),
        render_preset: None,
    };
    validate_project_template_fields(&template)?;
    Ok(template)
}

/// Load one template (a JSON object) or a list of templates (a JSON array)
/// from a preset file, validating each.
pub fn load_project_templates(path: &Path) -> Result<Vec<ProjectTemplate>, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("failed to read template file {}: {err}", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    let templates: Vec<ProjectTemplate> = if text.trim_start().starts_with('[') {
        serde_json::from_str(text)
            .map_err(|err| format!("invalid template file {}: {err}", path.display()))?
    } else {
        vec![serde_json::from_str(text)
            .map_err(|err| format!("invalid template file {}: {err}", path.display()))?]
    };
    if templates.is_empty() {
        return Err(format!("template file {} contains no templates", path.display()));
    }
    for template in &templates {
        validate_project_template(template)
            .map_err(|err| format!("{}: {err}", path.display()))?;
    }
    Ok(templates)
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Render the project as a Kdenlive XML document with the template's profile
/// and empty tracks. The document is materialised through the normal sync
/// bridge and re-imported so it is guaranteed to round-trip.
pub fn template_project_xml(
    template: &ProjectTemplate,
    project_name: &str,
) -> Result<(String, Project), String> {
    validate_project_template(template)?;
    let name = project_name.trim();
    if name.is_empty() {
        return Err("project name cannot be empty".into());
    }
    let project = project_from_template(template, name)?;
    let cursor = template.profile.frame_rate;
    let skeleton = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<mlt LC_NUMERIC=\"C\" version=\"7.43.0\" title=\"{title}\" producer=\"main_bin\">\n\
 <profile frame_rate_num=\"{num}\" frame_rate_den=\"{den}\" sample_aspect_num=\"{san}\" sample_aspect_den=\"{sad}\" display_aspect_num=\"{dan}\" display_aspect_den=\"{dad}\" colorspace=\"{cs}\" progressive=\"{prog}\" description=\"{desc}\" width=\"{w}\" height=\"{h}\"/>\n\
 <playlist id=\"main_bin\">\n\
  <property name=\"kdenlive:docproperties.documentid\">{id}</property>\n\
  <property name=\"kdenlive:docproperties.kdenliveversion\">22.07.70</property>\n\
  <property name=\"xml_retain\">1</property>\n\
 </playlist>\n\
 <producer id=\"black_track\" in=\"00:00:00.000\" out=\"00:24:00.280\">\n\
  <property name=\"length\">2147483647</property>\n\
  <property name=\"eof\">continue</property>\n\
  <property name=\"resource\">black</property>\n\
  <property name=\"aspect_ratio\">1</property>\n\
  <property name=\"mlt_service\">color</property>\n\
  <property name=\"mlt_image_format\">rgba</property>\n\
  <property name=\"set.test_audio\">0</property>\n\
 </producer>\n\
 <tractor id=\"tractor0\" in=\"00:00:00.000\">\n\
  <property name=\"kdenlive:clipname\">{title}</property>\n\
  <property name=\"kdenlive:sequenceproperties.tracksCount\">{count}</property>\n\
  <track producer=\"black_track\"/>\n\
 </tractor>\n\
</mlt>\n",
        title = xml_escape(name),
        num = cursor.num,
        den = cursor.den,
        san = template.profile.sample_aspect_num,
        sad = template.profile.sample_aspect_den.max(1),
        dan = template.profile.display_aspect_num,
        dad = template.profile.display_aspect_den.max(1),
        cs = template.profile.colorspace,
        prog = u8::from(template.profile.progressive),
        desc = xml_escape(template.profile.description.as_deref().unwrap_or("")),
        w = template.profile.width,
        h = template.profile.height,
        id = xml_escape(&project.id),
        count = template.tracks.len(),
    );
    let mut doc = XmlDocument::parse(&skeleton)
        .map_err(|err| format!("failed to build template document: {err}"))?;
    sync_kdenlive(&mut doc, &project)
        .map_err(|err| format!("failed to write template tracks: {err}"))?;
    let xml = doc.serialize();
    let imported = import_kdenlive(&xml)
        .map_err(|err| format!("template document did not re-import: {err}"))?;
    if !imported.report.warnings.is_empty() {
        return Err(format!(
            "template document imported with warnings: {}",
            imported.report.warnings.join("; ")
        ));
    }
    let check = &imported.project;
    if check.name != name
        || check.profile != template.profile
        || check.sequence.tracks.len() != project.sequence.tracks.len()
    {
        return Err(format!(
            "template document did not round-trip (name '{}', {} track(s), profile {}x{})",
            check.name,
            check.sequence.tracks.len(),
            check.profile.width,
            check.profile.height
        ));
    }
    for (want, got) in project.sequence.tracks.iter().zip(&check.sequence.tracks) {
        if want.id != got.id
            || want.kind != got.kind
            || want.name != got.name
            || want.height != got.height
        {
            return Err(format!(
                "template track '{}' did not round-trip (got '{}', {:?}, height {})",
                want.name, got.id, got.kind, got.height
            ));
        }
    }
    Ok((xml, project))
}

/// Create a new session directory from a template: an empty project with the
/// template's profile and tracks, ready for importing media.
pub fn create_session_from_template(
    template: &ProjectTemplate,
    project_name: &str,
    dir: &Path,
) -> Result<Session, HostError> {
    let name = if project_name.trim().is_empty() {
        template.name.as_str()
    } else {
        project_name
    };
    let (xml, _project) = template_project_xml(template, name).map_err(HostError::Session)?;
    Session::init_from_xml(&xml, "template.kdenlive", None, dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "widevideo-project-template-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn builtin_templates_are_valid_and_looked_up_case_insensitively() {
        let templates = builtin_project_templates();
        assert!(templates.len() >= 5);
        let mut ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), templates.len(), "template ids must be unique");
        for template in &templates {
            validate_project_template(template).unwrap_or_else(|err| panic!("{}: {err}", template.id));
            let project = project_from_template(template, "My Film").unwrap();
            assert_eq!(project.name, "My Film");
            assert_eq!(project.profile, template.profile);
            assert_eq!(project.sequence.tracks.len(), template.tracks.len());
            for (track, spec) in project.sequence.tracks.iter().zip(&template.tracks) {
                assert_eq!(track.kind, spec.kind);
                assert_eq!(track.name, spec.name);
                assert_eq!(track.height, spec.height);
                assert!(track.clips.is_empty());
            }
        }
        let vertical = lookup_project_template("vertical_1080p30").unwrap();
        assert_eq!(vertical.id, "vertical-1080p30");
        assert_eq!(vertical.profile.width, 1080);
        assert_eq!(vertical.profile.height, 1920);
        assert_eq!(vertical.profile.frame_rate, FrameRate::new(30, 1).unwrap());
        let err = lookup_project_template("nope").unwrap_err();
        assert!(err.contains("unknown project template 'nope'"), "{err}");
        assert!(err.contains("cinematic-4k24"), "{err}");
    }

    #[test]
    fn template_documents_round_trip_and_open_as_clean_sessions() {
        for template in builtin_project_templates() {
            let (xml, project) = template_project_xml(&template, "Episode 1").unwrap();
            assert!(xml.starts_with("<?xml"), "{xml}");
            let imported = import_kdenlive(&xml).unwrap();
            assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
            assert_eq!(imported.project.name, "Episode 1");
            assert_eq!(imported.project.id, project.id);
            assert_eq!(imported.project.profile, template.profile);
            assert_eq!(
                imported.project.sequence.tracks, project.sequence.tracks,
                "{} tracks",
                template.id
            );
            assert!(imported.project.bin.is_empty());
            assert!(imported.project.sequence.transitions.is_empty());

            let dir = temp_dir(&template.id);
            let session = create_session_from_template(&template, "Episode 1", &dir).unwrap();
            let status = session.status().unwrap();
            assert_eq!(status.revision, 0);
            assert_eq!(status.name, "Episode 1");
            assert_eq!(status.profile, template.profile);
            assert_eq!(status.tracks.len(), template.tracks.len());
            assert!(status.sources.is_empty());
            assert!(session.source_dir().is_none());
            let working = fs::read_to_string(session.working_path()).unwrap();
            let reimported = import_kdenlive(&working).unwrap();
            assert!(reimported.report.warnings.is_empty());
            assert_eq!(reimported.project.sequence.tracks, project.sequence.tracks);
            // A second session in the same directory is refused.
            let again = create_session_from_template(&template, "Episode 1", &dir).unwrap_err();
            assert!(again.to_string().contains("a session already exists"), "{again}");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn captures_a_project_layout_and_loads_template_files() {
        let template = lookup_project_template("podcast-1080p30").unwrap();
        let mut project = project_from_template(&template, "Show").unwrap();
        project
            .sequence
            .tracks[0]
            .clips
            .push(widevideo_core::Clip {
                id: "c1".into(),
                source_id: Some("missing".into()),
                start: widevideo_core::Frame::ZERO,
                duration: widevideo_core::Frame(10),
                source_in: widevideo_core::Frame::ZERO,
                speed: 1.0,
                label: Some("ignored".into()),
                color: None,
                resource: None,
                effects: Vec::new(),
            });
        let captured = project_template_from_project(&project, "my-show", "My Show", " From session ")
            .unwrap();
        assert_eq!(captured.id, "my-show");
        assert_eq!(captured.name, "My Show");
        assert_eq!(captured.description, "From session");
        assert_eq!(captured.profile, project.profile);
        assert_eq!(captured.tracks, template.tracks, "clip content is not captured");
        validate_project_template(&captured).unwrap();
        let dir = temp_dir("capture");
        fs::create_dir_all(&dir).unwrap();
        let single = dir.join("single.json");
        fs::write(&single, serde_json::to_vec_pretty(&captured).unwrap()).unwrap();
        assert_eq!(load_project_templates(&single).unwrap(), vec![captured.clone()]);
        let list = dir.join("list.json");
        let two = vec![captured.clone(), lookup_project_template("hd-1080p25").unwrap()];
        fs::write(&list, serde_json::to_vec(&two).unwrap()).unwrap();
        assert_eq!(load_project_templates(&list).unwrap(), two);
        let empty = dir.join("empty.json");
        fs::write(&empty, "[]").unwrap();
        assert!(load_project_templates(&empty).unwrap_err().contains("no templates"));
        let bad = dir.join("bad.json");
        fs::write(&bad, "{not json").unwrap();
        assert!(load_project_templates(&bad).unwrap_err().contains("invalid template file"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_invalid_template_definitions() {
        let base = lookup_project_template("hd-1080p25").unwrap();
        let mut bad = base.clone();
        bad.id = String::new();
        assert!(validate_project_template(&bad).unwrap_err().contains("needs an id"));
        let mut bad = base.clone();
        bad.id = "has space".into();
        assert!(validate_project_template(&bad).unwrap_err().contains("ASCII letters"));
        let mut bad = base.clone();
        bad.name = "  ".into();
        assert!(validate_project_template(&bad).unwrap_err().contains("needs a name"));
        let mut bad = base.clone();
        bad.tracks.retain(|track| track.kind == TrackKind::Audio);
        assert!(validate_project_template(&bad).unwrap_err().contains("at least one video track"));
        let mut bad = base.clone();
        bad.tracks[0].height = 5;
        assert!(validate_project_template(&bad).unwrap_err().contains("outside 24..=400"));
        let mut bad = base.clone();
        bad.tracks[0].name = " ".into();
        assert!(validate_project_template(&bad).unwrap_err().contains("needs a name"));
        let mut bad = base.clone();
        bad.render_preset = Some("mp4_nope".into());
        assert!(validate_project_template(&bad).unwrap_err().contains("unknown render preset 'mp4_nope'"));
        let mut bad = base.clone();
        bad.profile.width = 0;
        assert!(validate_project_template(&bad).unwrap_err().contains("invalid"));
        assert!(template_project_xml(&base, "   ").unwrap_err().contains("cannot be empty"));
    }
}