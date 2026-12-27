//! Slice 11 end-to-end test: style templates through the real `widevideo`
//! binary (`widevideo template list` and `widevideo template apply`).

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

fn clip_effects<'a>(status: &'a Value, track: &str, clip: &str) -> &'a Vec<Value> {
    status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == track)
        .unwrap_or_else(|| panic!("no track {track}"))["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == clip)
        .unwrap_or_else(|| panic!("no clip {clip} on {track}"))["effects"]
        .as_array()
        .unwrap()
}

#[test]
fn cli_lists_and_applies_style_templates() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-template-cli-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let session = root.join("session");
    let init = Command::new(&exe)
        .args(["session", "init"])
        .arg(fixture("av.kdenlive"))
        .arg(&session)
        .status()
        .expect("run session init");
    assert!(init.success());
    let dir = session.to_str().unwrap().to_string();

    // template list (JSON and text) needs no session.
    let listed = run_json(&exe, &["template", "list", "--json"]);
    let templates = listed["templates"].as_array().unwrap();
    let names: Vec<&str> = templates
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["social-fast", "cinematic-slow", "vlog-warm", "clean"]);
    assert_eq!(templates[0]["label"], "Fast Social Cut");
    assert_eq!(templates[0]["rhythm"], "fast");
    assert!(templates[3].get("grade").is_none(), "{listed}");
    assert!(templates[3].get("motion").is_none(), "{listed}");
    let text = run_text(&exe, &["template", "list"]);
    assert!(text.contains("social-fast"), "{text}");
    assert!(text.contains("Fast Social Cut"), "{text}");
    assert!(text.contains("1.60x at 0.50/0.50"), "{text}");
    assert!(text.contains("clean"), "{text}");
    assert!(text.contains("no look"), "{text}");

    // Dry run reports the operations without editing.
    let dry = run_json(
        &exe,
        &["template", "apply", &dir, "--template", "social-fast", "--dry-run", "--json"],
    );
    assert_eq!(dry["applied"], false, "{dry}");
    assert_eq!(dry["dry_run"], true, "{dry}");
    assert_eq!(dry["operation_count"], 2, "{dry}");
    assert_eq!(dry["operations"][0]["op"], "set_clip_grade");
    assert_eq!(dry["operations"][1]["op"], "set_clip_motion");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["revision"], 0, "{status}");
    assert!(clip_effects(&status, "v1", "c2-2").is_empty());

    // Apply writes both effects onto v1/c2-2.
    let applied = run_json(
        &exe,
        &["template", "apply", &dir, "--template", "social-fast", "--json"],
    );
    assert_eq!(applied["applied"], true, "{applied}");
    assert_eq!(applied["outcome"]["status"], "committed", "{applied}");
    assert_eq!(applied["grades"], 1);
    assert_eq!(applied["motions"], 1);
    assert_eq!(applied["template"]["name"], "social-fast");
    assert_eq!(applied["source"], "template:social-fast");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 2, "{effects:?}");
    let grade = effects
        .iter()
        .find(|fx| fx["id"] == "grade-lgg")
        .expect("grade effect");
    assert_eq!(grade["service"], "lift_gamma_gain");
    assert_eq!(grade["params"]["gain_r"], 1.1, "{grade}");
    let motion = effects
        .iter()
        .find(|fx| fx["id"] == "motion-qtblend")
        .expect("motion effect");
    assert_eq!(motion["service"], "qtblend");
    assert_eq!(
        motion["params"]["rect"],
        "18.750%/18.750%:62.500%x62.500%:100"
    );
    // Audio track untouched.
    let audio = status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "a2")
        .unwrap();
    assert_eq!(audio["clips"][0]["effects"], serde_json::json!([]));

    // Kdenlive XML carries the filters; the serialised form round-trips.
    let working = std::fs::read_to_string(session.join("working.kdenlive")).unwrap();
    assert!(working.contains("lift_gamma_gain"), "{working}");
    assert!(working.contains("qtblend"), "{working}");

    // Applying again is a clean no-op error.
    let err = run_fail(
        &exe,
        &["template", "apply", &dir, "--template", "social-fast", "--json"],
    );
    assert!(err.contains("already matches every video clip"), "{err}");

    // Undo removes both.
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(clip_effects(&status, "v1", "c2-2").is_empty());

    // Text output for a different built-in template.
    let text = run_text(&exe, &["template", "apply", &dir, "--template", "vlog-warm"]);
    assert!(
        text.contains("applied style template 'vlog-warm' (Warm Vlog): 2 operation(s) (1 grade(s), 1 motion(s))"),
        "{text}"
    );
    run_json(&exe, &["edit", &dir, "--json", "undo"]);

    // Derive a template from a saved reference: warm grade + look-left motion.
    run_json(
        &exe,
        &["edit", &dir, "--json", "grade", "--track", "v1", "--clip", "c2-2", "--preset", "warm"],
    );
    run_json(
        &exe,
        &["edit", &dir, "--json", "motion", "--track", "v1", "--clip", "c2-2", "--preset", "left"],
    );
    let saved = root.join("reference.kdenlive");
    let saved_str = saved.to_str().unwrap();
    let save = Command::new(&exe)
        .args(["session", "save", &dir, "--out", saved_str])
        .status()
        .expect("run session save");
    assert!(save.success());
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(clip_effects(&status, "v1", "c2-2").is_empty());

    let from_ref = run_json(
        &exe,
        &["template", "apply", &dir, "--reference", saved_str, "--json"],
    );
    assert_eq!(from_ref["applied"], true, "{from_ref}");
    assert_eq!(from_ref["source"], saved_str, "{from_ref}");
    assert_eq!(from_ref["template"]["name"], "untitled", "{from_ref}");
    assert_eq!(from_ref["template"]["label"], "Untitled");
    assert_eq!(from_ref["template"]["rhythm"], "slow");
    assert_eq!(from_ref["template"]["grade"]["gain"][0], 1.08, "{from_ref}");
    assert!(
        (from_ref["template"]["motion"]["center_x"].as_f64().unwrap() - 0.42).abs() < 1e-3,
        "{from_ref}"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 2, "{effects:?}");
    let grade = effects.iter().find(|fx| fx["id"] == "grade-lgg").unwrap();
    assert_eq!(grade["params"]["gain_r"], 1.08, "{grade}");
    let motion = effects.iter().find(|fx| fx["id"] == "motion-qtblend").unwrap();
    assert!(
        motion["params"]["rect"]
            .as_str()
            .unwrap()
            .starts_with("6.286%/14.286%:71.429%x71.429%:100"),
        "{motion}"
    );

    // Rejections.
    let err = run_fail(
        &exe,
        &["template", "apply", &dir, "--template", "social-fast", "--reference", saved_str],
    );
    assert!(err.contains("not both"), "{err}");
    let err = run_fail(&exe, &["template", "apply", &dir]);
    assert!(err.contains("requires 'template'"), "{err}");
    let err = run_fail(&exe, &["template", "apply", &dir, "--template", "nope"]);
    assert!(err.contains("unknown style template 'nope'"), "{err}");
    let err = run_fail(
        &exe,
        &["template", "apply", &dir, "--template", "vlog-warm", "--track", "a2"],
    );
    assert!(err.contains("not a video track"), "{err}");
    let err = run_fail(
        &exe,
        &["template", "apply", &dir, "--template", "vlog-warm", "--track", "v2"],
    );
    assert!(err.contains("no video clips"), "{err}");
    let err = run_fail(&exe, &["template", "apply", &dir, "--template", "clean"]);
    assert!(err.contains("no grade or motion"), "{err}");
    let err = run_fail(
        &exe,
        &["template", "apply", &dir, "--reference", root.join("nope.kdenlive").to_str().unwrap()],
    );
    assert!(err.contains("cannot read reference project"), "{err}");

    let _ = std::fs::remove_dir_all(&root);
}
