//! Slice 9 end-to-end test: audio mixer state through the real `widevideo`
//! binary. Sets fader/pan with `edit set-track-mix`, checks `session status`,
//! rejects video-track and out-of-range changes, and verifies undo/redo.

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
fn cli_sets_mixer_gain_and_pan_with_undo() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-mixer-cli-{}-{n}", std::process::id()));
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

    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["track_mix"].as_object().unwrap().len(), 0, "{status}");

    let fader = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "set-track-mix",
            "--track",
            "a1",
            "--gain-db",
            "-6",
        ],
    );
    assert_eq!(fader["entry"]["inverse_ops"][0]["op"], "set_track_mix");
    assert_eq!(fader["entry"]["inverse_ops"][0]["gain_db"], 0.0);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["track_mix"]["a1"]["gain_db"], -6.0, "{status}");
    assert_eq!(status["track_mix"]["a1"]["pan"], 0.0);
    assert!(status["track_mix"].get("v1").is_none());

    let panned = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "set-track-mix",
            "--track",
            "a1",
            "--pan",
            "0.5",
        ],
    );
    assert_eq!(panned["entry"]["inverse_ops"][0]["gain_db"], -6.0);
    assert_eq!(panned["entry"]["inverse_ops"][0]["pan"], 0.0);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["track_mix"]["a1"]["gain_db"], -6.0, "{status}");
    assert_eq!(status["track_mix"]["a1"]["pan"], 0.5);

    // The saved working project carries the mixer state in Kdenlive's internal
    // volume/panner filters, and reopening it reports the same mix.
    let saved = root.join("saved.kdenlive");
    let saved_str = saved.to_str().unwrap();
    let save = Command::new(&exe)
        .args(["session", "save", &dir, "--out", saved_str])
        .status()
        .expect("run session save");
    assert!(save.success());
    let saved_xml = std::fs::read_to_string(&saved).unwrap();
    assert!(saved_xml.contains("<property name=\"level\">-6</property>"));
    assert!(saved_xml.contains("<property name=\"start\">0.75</property>"));
    let reopened_root = root.join("reopened");
    let reopened = Command::new(&exe)
        .args(["session", "init"])
        .arg(&saved)
        .arg(&reopened_root)
        .status()
        .expect("run session init on saved project");
    assert!(reopened.success());
    let reopened_dir = reopened_root.to_str().unwrap().to_string();
    let status = run_json(&exe, &["session", "status", &reopened_dir, "--json"]);
    assert_eq!(status["track_mix"]["a1"]["gain_db"], -6.0, "{status}");
    assert_eq!(status["track_mix"]["a1"]["pan"], 0.5);

    // Invalid changes are refused and leave the mix untouched.
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "set-track-mix",
            "--track",
            "v1",
            "--gain-db",
            "-3",
        ],
    );
    assert!(err.contains("not an audio track"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "set-track-mix",
            "--track",
            "a1",
            "--gain-db",
            "30",
        ],
    );
    assert!(err.contains("outside"), "{err}");
    let err = run_fail(
        &exe,
        &["edit", &dir, "set-track-mix", "--track", "a1", "--pan", "1.5"],
    );
    assert!(err.contains("outside"), "{err}");
    let err = run_fail(&exe, &["edit", &dir, "set-track-mix", "--track", "a1"]);
    assert!(err.contains("needs gain_db, pan, or both"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "set-track-mix",
            "--track",
            "a404",
            "--gain-db",
            "-3",
        ],
    );
    assert!(err.contains("a404") && err.contains("not found"), "{err}");

    // Undo the pan, then the fader; redo brings the fader back.
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["track_mix"]["a1"]["gain_db"], -6.0, "{status}");
    assert_eq!(status["track_mix"]["a1"]["pan"], 0.0);
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["track_mix"].as_object().unwrap().len(), 0, "{status}");
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["track_mix"]["a1"]["gain_db"], -6.0, "{status}");
    assert_eq!(status["track_mix"]["a1"]["pan"], 0.0);

    let _ = std::fs::remove_dir_all(&root);
}
