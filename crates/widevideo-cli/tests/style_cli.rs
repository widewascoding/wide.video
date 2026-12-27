//! Slice 11 end-to-end test: reference-timeline style analysis through the
//! real `widevideo` binary (`widevideo style <session> [--reference PATH]`).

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
fn cli_analyses_session_and_reference_style() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-style-cli-{}-{n}", std::process::id()));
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

    // Untouched session: one slow shot on v1, nothing graded.
    let profile = run_json(&exe, &["style", &dir, "--json"]);
    assert_eq!(profile["source"], "session", "{profile}");
    assert_eq!(profile["shots"], 1);
    assert_eq!(profile["duration_frames"], 500);
    assert_eq!(profile["rhythm"], "slow");
    assert_eq!(profile["primary_video_track"], "v1");
    assert_eq!(profile["tags"], serde_json::json!(["slow-cut"]));

    // Grade + move the clip, then analyse again.
    run_json(
        &exe,
        &["edit", &dir, "--json", "grade", "--track", "v1", "--clip", "c2-2", "--preset", "teal-orange"],
    );
    run_json(
        &exe,
        &["edit", &dir, "--json", "motion", "--track", "v1", "--clip", "c2-2", "--preset", "zoom-in"],
    );
    let profile = run_json(&exe, &["style", &dir, "--json"]);
    assert_eq!(profile["graded_clips"], 1, "{profile}");
    assert_eq!(profile["motion_clips"], 1, "{profile}");
    assert_eq!(
        profile["tags"],
        serde_json::json!(["slow-cut", "graded", "motion"]),
        "{profile}"
    );

    // Text output prints the summary line, source/rhythm line, tags and effects.
    let text = run_text(&exe, &["style", &dir]);
    assert!(text.contains("1 shot(s)"), "{text}");
    assert!(text.contains("source: session"), "{text}");
    assert!(text.contains("rhythm: slow"), "{text}");
    assert!(text.contains("tags: slow-cut, graded, motion"), "{text}");
    assert!(text.contains("effects: lift_gamma_gain x1"), "{text}");

    // Text analysis: add a title on the empty V2 track and check the measured
    // text section in JSON and the printed text line.
    run_json(
        &exe,
        &[
            "edit", &dir, "--json", "add-title", "--id", "title-1", "--track", "v2",
            "--frame", "10", "--text", "Hello style", "--size", "64", "--color",
            "#FFDC28", "--duration", "25",
        ],
    );
    let styled = run_json(&exe, &["style", &dir, "--json"]);
    assert_eq!(styled["title_clips"], 1, "{styled}");
    assert_eq!(styled["text"]["title_clips"], 1, "{styled}");
    assert_eq!(styled["text"]["caption_clips"], 0, "{styled}");
    assert_eq!(styled["text"]["title_seconds"], 1.0, "{styled}");
    assert_eq!(styled["text"]["first_frame"], 10, "{styled}");
    assert_eq!(styled["text"]["last_frame"], 35, "{styled}");
    assert_eq!(styled["text"]["dominant_color"], "#ffdc28", "{styled}");
    assert_eq!(styled["text"]["colors"], serde_json::json!(["#ffdc28"]), "{styled}");
    assert_eq!(styled["text"]["dominant_font_size"], 64, "{styled}");
    assert_eq!(styled["text"]["font_sizes"], serde_json::json!([64]), "{styled}");
    assert_eq!(styled["text"]["samples"], serde_json::json!(["Hello style"]), "{styled}");
    // The title sits on V2 above the single V1 shot: still one shot, V1 primary.
    assert_eq!(styled["shots"], 1, "{styled}");
    assert_eq!(styled["primary_video_track"], "v1", "{styled}");
    let text = run_text(&exe, &["style", &dir]);
    assert!(
        text.contains(
            "text: 1 title(s) (0 caption(s)), on screen 1.00s, frames 10..35, color #ffdc28, size 64, samples: \"Hello style\""
        ),
        "{text}"
    );
    run_json(&exe, &["edit", &dir, "--json", "undo"]);

    // Save the session and analyse it as a reference project file.
    let saved = root.join("reference.kdenlive");
    let saved_str = saved.to_str().unwrap();
    let save = Command::new(&exe)
        .args(["session", "save", &dir, "--out", saved_str])
        .status()
        .expect("run session save");
    assert!(save.success());
    let reference = run_json(&exe, &["style", &dir, "--reference", saved_str, "--json"]);
    assert_eq!(reference["source"], saved_str, "{reference}");
    assert_eq!(reference["graded_clips"], 1, "{reference}");
    assert_eq!(reference["motion_clips"], 1, "{reference}");

    // The original fixture file is also a valid reference (ungraded); a
    // missing path fails cleanly.
    let fixture_path = fixture("av.kdenlive");
    let fixture_str = fixture_path.to_str().unwrap();
    let plain = run_json(&exe, &["style", &dir, "--reference", fixture_str, "--json"]);
    assert_eq!(plain["source"], fixture_str, "{plain}");
    assert_eq!(plain["graded_clips"], 0, "{plain}");
    assert_eq!(plain["tags"], serde_json::json!(["slow-cut"]));
    let err = run_fail(&exe, &["style", &dir, "--reference", root.join("nope.kdenlive").to_str().unwrap()]);
    assert!(err.contains("cannot read reference project"), "{err}");

    let _ = std::fs::remove_dir_all(&root);
}
