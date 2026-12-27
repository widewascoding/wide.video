//! Slice 11 end-to-end test: reusable project templates (presets) through the
//! real `widevideo` binary (`project-template list|save`, `session new`).

use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("corpus")
        .join("kdenlive-dataset")
        .join(name)
}

fn run_json(exe: &std::path::Path, args: &[&str]) -> Value {
    let output = Command::new(exe).args(args).output().expect("run widevideo");
    assert!(
        output.status.success(),
        "widevideo {args:?} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "expected JSON from widevideo {args:?} ({err}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn run_text(exe: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new(exe).args(args).output().expect("run widevideo");
    assert!(
        output.status.success(),
        "widevideo {args:?} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn run_fail(exe: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new(exe).args(args).output().expect("run widevideo");
    assert!(
        !output.status.success(),
        "widevideo {args:?} unexpectedly succeeded:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn cli_creates_sessions_from_project_templates_and_saves_presets() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-project-template-cli-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let root_str = root.to_str().unwrap().to_string();

    // --- list built-in templates (JSON and text) ---
    let listed = run_json(&exe, &["project-template", "list", "--json"]);
    let templates = listed["templates"].as_array().expect("templates array");
    let ids: Vec<&str> = templates.iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"vertical-1080p30"), "{ids:?}");
    assert!(ids.contains(&"cinematic-4k24"), "{ids:?}");
    assert!(ids.contains(&"podcast-1080p30"), "{ids:?}");
    let vertical = templates
        .iter()
        .find(|t| t["id"] == "vertical-1080p30")
        .unwrap();
    assert_eq!(vertical["profile"]["width"], 1080);
    assert_eq!(vertical["profile"]["height"], 1920);
    assert_eq!(vertical["profile"]["frame_rate"]["num"], 30);
    assert_eq!(vertical["profile"]["display_aspect_num"], 9);
    assert_eq!(vertical["profile"]["display_aspect_den"], 16);
    assert_eq!(vertical["tracks"].as_array().unwrap().len(), 4);
    assert_eq!(vertical["tracks"][2]["kind"], "video");
    assert_eq!(vertical["tracks"][3]["name"], "Overlay");
    assert_eq!(vertical["render_preset"], "mp4_h264_web");
    let text = run_text(&exe, &["project-template", "list"]);
    assert!(text.contains("vertical-1080p30"), "{text}");
    assert!(text.contains("1080x1920 @ 30/1 fps"), "{text}");
    assert!(text.contains("a1 Audio 1"), "{text}");
    assert!(text.contains("v2 Overlay"), "{text}");
    assert!(text.contains("[mp4_h264_web]"), "{text}");

    // --- create a session from a built-in template ---
    let social = root.join("social");
    let social_str = social.to_str().unwrap().to_string();
    let created = run_json(
        &exe,
        &[
            "session", "new", &social_str, "--template", "vertical_1080p30", "--name",
            "Reel 1", "--json",
        ],
    );
    assert_eq!(created["template"], "vertical-1080p30", "{created}");
    assert_eq!(created["name"], "Reel 1", "{created}");
    assert_eq!(created["revision"], 0, "{created}");
    assert_eq!(created["profile"]["width"], 1080, "{created}");
    assert_eq!(created["profile"]["height"], 1920, "{created}");
    assert_eq!(created["profile"]["frame_rate"]["num"], 30, "{created}");
    let tracks = created["tracks"].as_array().unwrap();
    let layout: Vec<(&str, &str)> = tracks
        .iter()
        .map(|t| (t["id"].as_str().unwrap(), t["name"].as_str().unwrap()))
        .collect();
    assert_eq!(
        layout,
        vec![
            ("a1", "Audio 1"),
            ("a2", "Audio 2"),
            ("v1", "Video 1"),
            ("v2", "Overlay")
        ],
        "{created}"
    );
    for track in tracks {
        assert!(track["clips"].as_array().unwrap().is_empty(), "{created}");
    }
    assert!(created["sources"].as_array().unwrap().is_empty(), "{created}");
    assert_eq!(created["duration_frames"], 0, "{created}");
    let working = std::fs::read_to_string(social.join("working.kdenlive")).unwrap();
    assert!(working.contains("name=\"kdenlive:trackname\">Overlay</property>"), "{working}");
    assert!(working.contains("name=\"kdenlive:clipname\">Reel 1</property>"), "{working}");
    assert!(working.contains("width=\"1080\""), "{working}");
    assert!(working.contains("height=\"1920\""), "{working}");
    assert!(working.contains("frame_rate_num=\"30\""), "{working}");
    // The new session is editable like any other: add a track and undo.
    let params = r#"{"transaction":{"label":"template setup","actor":"human","base_revision":0,"operations":[
        {"op":"add_track","track":{"id":"v9","kind":"video","name":"Extra"}}
    ]}}"#;
    let added = run_json(&exe, &["rpc", &social_str, "edit.apply", "--params", params]);
    assert_eq!(added["result"]["status"], "committed", "{added}");
    let status = run_json(&exe, &["session", "status", &social_str, "--json"]);
    assert_eq!(status["tracks"].as_array().unwrap().len(), 5, "{status}");
    let text = run_text(
        &exe,
        &["session", "new", &root.join("text-session").to_string_lossy(), "--template", "podcast-1080p30", "--name", "Show 1"],
    );
    assert!(text.contains("from template podcast-1080p30"), "{text}");
    assert!(text.contains("tracks: a1 Host (audio), a2 Guest (audio), v1 Camera (video)"), "{text}");
    // Refusals: missing choice, unknown name, existing session directory.
    let err = run_fail(&exe, &["session", "new", &root.join("none").to_string_lossy()]);
    assert!(err.contains("--template NAME or --template-file FILE"), "{err}");
    let err = run_fail(
        &exe,
        &["session", "new", &root.join("none").to_string_lossy(), "--template", "nope"],
    );
    assert!(err.contains("unknown project template 'nope'"), "{err}");
    let err = run_fail(&exe, &["session", "new", &social_str, "--template", "hd-1080p25"]);
    assert!(err.contains("a session already exists"), "{err}");

    // --- capture the av fixture's layout and save it as a preset file ---
    let source = root.join("source");
    let source_str = source.to_str().unwrap().to_string();
    let init = Command::new(&exe)
        .args(["session", "init"])
        .arg(fixture("av.kdenlive"))
        .arg(&source)
        .status()
        .expect("run session init");
    assert!(init.success());
    let preset = root.join("presets").join("my-cut.json");
    let preset_str = preset.to_str().unwrap().to_string();
    let saved = run_json(
        &exe,
        &[
            "project-template", "save", &source_str, "--id", "my-cut", "--name", "My Cut",
            "--description", "from the av fixture", "--out", &preset_str, "--json",
        ],
    );
    assert_eq!(saved["out"], preset_str, "{saved}");
    assert_eq!(saved["template"]["id"], "my-cut", "{saved}");
    assert_eq!(saved["template"]["profile"]["width"], 1920, "{saved}");
    assert_eq!(saved["template"]["profile"]["frame_rate"]["num"], 25, "{saved}");
    let preset_text = std::fs::read_to_string(&preset).unwrap();
    let preset_json: Value = serde_json::from_str(&preset_text).unwrap();
    assert_eq!(preset_json["id"], "my-cut");
    let captured_tracks: Vec<&str> = preset_json["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(captured_tracks, vec!["Audio 1", "Audio 2", "Video 1", "Video 2"]);
    // Clips from the fixture are not part of the template.
    assert!(!preset_text.contains("c2-2"), "{preset_text}");

    // --- start a session from the saved preset file ---
    let custom = root.join("custom");
    let custom_str = custom.to_str().unwrap().to_string();
    let created = run_json(
        &exe,
        &[
            "session", "new", &custom_str, "--template-file", &preset_str, "--name",
            "My Cut Ep 1", "--json",
        ],
    );
    assert_eq!(created["template"], "my-cut", "{created}");
    assert_eq!(created["name"], "My Cut Ep 1", "{created}");
    assert_eq!(created["profile"]["width"], 1920, "{created}");
    assert_eq!(created["profile"]["height"], 1080, "{created}");
    assert_eq!(created["tracks"].as_array().unwrap().len(), 4, "{created}");
    assert_eq!(created["tracks"][3]["name"], "Video 2", "{created}");
    assert!(created["tracks"][0]["clips"].as_array().unwrap().is_empty(), "{created}");
    // Text output names the resolved template id.
    let preset2 = root.join("two.json");
    let mut a = preset_json.clone();
    a["id"] = json_str("first");
    a["name"] = json_str("First Preset");
    let mut b = preset_json.clone();
    b["id"] = json_str("second");
    b["name"] = json_str("Second Preset");
    b["render_preset"] = json_str("mp4_h264_draft");
    std::fs::write(&preset2, serde_json::to_vec_pretty(&Value::Array(vec![a, b])).unwrap()).unwrap();
    let picked = run_json(
        &exe,
        &[
            "session", "new", &root.join("picked").to_string_lossy(), "--template-file",
            &preset2.to_string_lossy(), "--template", "second", "--json",
        ],
    );
    assert_eq!(picked["template"], "second", "{picked}");
    // A single-template file also accepts no --template (first one wins).
    let first = run_json(
        &exe,
        &[
            "session", "new", &root.join("first").to_string_lossy(), "--template-file",
            &preset2.to_string_lossy(), "--json",
        ],
    );
    assert_eq!(first["template"], "first", "{first}");
    assert_eq!(first["name"], "First Preset", "{first}");

    // --- preset file refusals ---
    let err = run_fail(
        &exe,
        &[
            "session", "new", &root.join("bad-pick").to_string_lossy(), "--template-file",
            &preset2.to_string_lossy(), "--template", "third",
        ],
    );
    assert!(err.contains("has no template 'third'"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "session", "new", &root.join("missing-file").to_string_lossy(), "--template-file",
            &root.join("missing.json").to_string_lossy(),
        ],
    );
    assert!(err.contains("failed to read template file"), "{err}");
    let bad_preset = root.join("bad-preset.json");
    let mut bad = preset_json.clone();
    bad["tracks"] = Value::Array(vec![preset_json["tracks"][0].clone()]);
    std::fs::write(&bad_preset, serde_json::to_vec(&bad).unwrap()).unwrap();
    let err = run_fail(
        &exe,
        &[
            "session", "new", &root.join("bad-preset").to_string_lossy(), "--template-file",
            &bad_preset.to_string_lossy(),
        ],
    );
    assert!(err.contains("needs at least one video track"), "{err}");
    let err = run_fail(
        &exe,
        &["project-template", "save", &source_str, "--id", "has space"],
    );
    assert!(err.contains("ASCII letters"), "{err}");

    // Default output path for `project-template save` is inside the session.
    let saved_default = run_json(&exe, &["project-template", "save", &source_str, "--id", "av-setup", "--json"]);
    let default_out = source.join("project-template-av-setup.json");
    assert_eq!(saved_default["out"], default_out.to_str().unwrap(), "{saved_default}");
    assert!(default_out.exists());
    let text = run_text(&exe, &["project-template", "save", &source_str, "--id", "text-setup", "--name", "Text Setup"]);
    assert!(text.contains("saved project template 'text-setup'"), "{text}");
    assert!(text.contains("--template-file"), "{text}");

    let _ = std::fs::remove_dir_all(&root);
}

fn json_str(value: &str) -> Value {
    Value::String(value.to_string())
}
