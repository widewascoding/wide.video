//! Batch clip moves through the real `widevideo` binary: `move_clips` moves two
//! adjacent clips together in one atomic transaction (sequential `move_clip`
//! steps would collide transitively), rejects overlapping groups without
//! touching the session, and round-trips through undo/redo.

use serde_json::{json, Value};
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
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn clip_start(status: &Value, track: &str, clip: &str) -> i64 {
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
        .unwrap_or_else(|| panic!("no clip {clip} on {track}"))["start"]
        .as_i64()
        .unwrap()
}

#[test]
fn cli_moves_adjacent_clips_as_one_batch_and_rejects_overlaps() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-move-clips-cli-{}-{n}", std::process::id()));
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

    // Split the single v1 clip at 250 to get two adjacent clips (0..250 and
    // 250..500).
    run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "split",
            "--track",
            "v1",
            "--clip",
            "c2-2",
            "--at",
            "250",
            "--new-id",
            "mc-right",
        ],
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_start(&status, "v1", "c2-2"), 0);
    assert_eq!(clip_start(&status, "v1", "mc-right"), 250);

    // Move both right by 100 in one batch. Moving c2-2 first with a plain
    // move_clip would land on mc-right, so only an atomic group move works.
    let revision = status["revision"].as_u64().unwrap();
    let tx = json!({
        "label": "box move two clips",
        "actor": "cli-test",
        "base_revision": revision,
        "operations": [{
            "op": "move_clips",
            "moves": [
                { "from_track": "v1", "clip_id": "c2-2", "to_track": "v1", "start": 100 },
                { "from_track": "v1", "clip_id": "mc-right", "to_track": "v1", "start": 350 }
            ]
        }]
    });
    let tx_path = root.join("move-clips.json");
    std::fs::write(&tx_path, serde_json::to_vec(&tx).unwrap()).unwrap();
    let applied = run_json(
        &exe,
        &["edit", &dir, "--json", "apply", "--file", tx_path.to_str().unwrap()],
    );
    let inverse = applied["entry"]["inverse_ops"].as_array().unwrap();
    assert_eq!(inverse.len(), 1, "{applied}");
    assert_eq!(inverse[0]["op"], "move_clips");
    assert_eq!(inverse[0]["moves"][0]["start"], 0);
    assert_eq!(inverse[0]["moves"][1]["start"], 250);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_start(&status, "v1", "c2-2"), 100);
    assert_eq!(clip_start(&status, "v1", "mc-right"), 350);

    // A group whose moved clips overlap each other is rejected atomically:
    // the session keeps its revision and both clips stay where they were.
    let rejected_rev = status["revision"].as_u64().unwrap();
    let bad_tx = json!({
        "label": "overlapping group",
        "actor": "cli-test",
        "base_revision": rejected_rev,
        "operations": [{
            "op": "move_clips",
            "moves": [
                { "from_track": "v1", "clip_id": "c2-2", "to_track": "v1", "start": 400 },
                { "from_track": "v1", "clip_id": "mc-right", "to_track": "v1", "start": 400 }
            ]
        }]
    });
    let bad_path = root.join("bad-move-clips.json");
    std::fs::write(&bad_path, serde_json::to_vec(&bad_tx).unwrap()).unwrap();
    let err = run_fail(
        &exe,
        &["edit", &dir, "--json", "apply", "--file", bad_path.to_str().unwrap()],
    );
    assert!(err.to_lowercase().contains("overlap"), "{err}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["revision"].as_u64().unwrap(), rejected_rev);
    assert_eq!(clip_start(&status, "v1", "c2-2"), 100);
    assert_eq!(clip_start(&status, "v1", "mc-right"), 350);

    // Undo/redo round-trips the whole batch as one step.
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_start(&status, "v1", "c2-2"), 0);
    assert_eq!(clip_start(&status, "v1", "mc-right"), 250);
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_start(&status, "v1", "c2-2"), 100);
    assert_eq!(clip_start(&status, "v1", "mc-right"), 350);
}
