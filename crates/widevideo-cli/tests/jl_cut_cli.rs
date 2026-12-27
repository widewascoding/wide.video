//! Slice 9 end-to-end test: J/L cuts through the real `widevideo` binary.
//! Splits an audio clip at a cut point, rolls the cut earlier (J-cut) and
//! later (L-cut), checks `session status`, save/reopen, rejections and undo.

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

fn clip_by_id<'a>(status: &'a Value, track: &str, clip: &str) -> &'a Value {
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
        .unwrap_or_else(|| panic!("no clip {clip} on {track}"))
}

#[test]
fn cli_rolls_audio_cut_point_as_j_and_l_cuts() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-jl-cli-{}-{n}", std::process::id()));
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

    // Pick the first audio track with a clip and split it in half to create
    // an audio cut point.
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let mut audio_track = String::new();
    let mut left_id = String::new();
    let mut left_duration = 0i64;
    for track in status["tracks"].as_array().unwrap() {
        if track["kind"] == "audio" {
            if let Some(clip) = track["clips"].as_array().unwrap().first() {
                audio_track = track["id"].as_str().unwrap().to_string();
                left_id = clip["id"].as_str().unwrap().to_string();
                left_duration = clip["duration"].as_i64().unwrap();
                break;
            }
        }
    }
    assert!(!audio_track.is_empty(), "{status}");
    assert_eq!(left_duration % 2, 0, "fixture clip has an even duration");
    let half = left_duration / 2;
    let right_id = "jl-right";
    run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "split",
            "--track",
            &audio_track,
            "--clip",
            &left_id,
            "--at",
            &half.to_string(),
            "--new-id",
            right_id,
        ],
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_by_id(&status, &audio_track, &left_id)["duration"], half);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["start"], half);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["source_in"], half);

    // J-cut by 10 frames: the incoming audio starts earlier (and carries 10
    // more frames of source head), the outgoing audio loses 10 tail frames.
    let jcut = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "jl-cut",
            "--track",
            &audio_track,
            "--outgoing",
            &left_id,
            "--incoming",
            right_id,
            "--frames",
            "10",
        ],
    );
    let inverse = jcut["entry"]["inverse_ops"].as_array().unwrap();
    assert_eq!(inverse.len(), 2, "{jcut}");
    assert_eq!(inverse[0]["op"], "replace_clip");
    assert_eq!(inverse[0]["clip"]["id"], right_id);
    assert_eq!(inverse[1]["clip"]["id"], left_id);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_by_id(&status, &audio_track, &left_id)["duration"], half - 10);
    assert_eq!(clip_by_id(&status, &audio_track, &left_id)["start"], 0);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["start"], half - 10);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["duration"], half + 10);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["source_in"], half - 10);

    // Undo restores the plain cut; redo re-applies the J-cut; undo again.
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_by_id(&status, &audio_track, &left_id)["duration"], half);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["start"], half);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["source_in"], half);
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["start"], half - 10);
    run_json(&exe, &["edit", &dir, "--json", "undo"]);

    // L-cut by 15 frames: the outgoing audio trails 15 frames past the cut and
    // the incoming clip starts 15 frames later.
    let lcut = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "jl-cut",
            "--track",
            &audio_track,
            "--outgoing",
            &left_id,
            "--incoming",
            right_id,
            "--frames",
            "-15",
        ],
    );
    let inverse = lcut["entry"]["inverse_ops"].as_array().unwrap();
    assert_eq!(inverse[0]["clip"]["id"], left_id, "{lcut}");
    assert_eq!(inverse[1]["clip"]["id"], right_id);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_by_id(&status, &audio_track, &left_id)["duration"], half + 15);
    assert_eq!(clip_by_id(&status, &audio_track, &left_id)["start"], 0);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["start"], half + 15);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["duration"], half - 15);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["source_in"], half + 15);

    // Save/reopen keeps the rolled cut.
    let saved = root.join("saved.kdenlive");
    let save = Command::new(&exe)
        .args(["session", "save", &dir, "--out", saved.to_str().unwrap()])
        .status()
        .expect("run session save");
    assert!(save.success());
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
    assert_eq!(clip_by_id(&status, &audio_track, &left_id)["duration"], half + 15);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["start"], half + 15);
    assert_eq!(clip_by_id(&status, &audio_track, right_id)["source_in"], half + 15);

    // Invalid cuts are refused and leave the project untouched.
    let before = run_json(&exe, &["session", "status", &dir, "--json"]);
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "jl-cut",
            "--track",
            &audio_track,
            "--outgoing",
            &left_id,
            "--incoming",
            right_id,
            "--frames",
            "0",
        ],
    );
    assert!(err.contains("non-zero"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "jl-cut",
            "--track",
            "v1",
            "--outgoing",
            &left_id,
            "--incoming",
            right_id,
            "--frames",
            "10",
        ],
    );
    assert!(err.contains("not audio"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "jl-cut",
            "--track",
            &audio_track,
            "--outgoing",
            right_id,
            "--incoming",
            &left_id,
            "--frames",
            "10",
        ],
    );
    assert!(err.contains("do not meet"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "jl-cut",
            "--track",
            &audio_track,
            "--outgoing",
            &left_id,
            "--incoming",
            "no-such-clip",
            "--frames",
            "10",
        ],
    );
    assert!(err.contains("no-such-clip") && err.contains("not found"), "{err}");
    let after = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(before["revision"], after["revision"], "{after}");
    assert_eq!(before["tracks"], after["tracks"]);

    let _ = std::fs::remove_dir_all(&root);
}
