//! Slice 10 motion end-to-end test: zoom/position transforms through the real
//! `widevideo` binary. Applies presets and explicit zoom/centre values, checks
//! the serialised Kdenlive `qtblend` filter, resets to neutral, undoes and
//! rejects bad input.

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
fn cli_moves_a_clip_and_resets_to_neutral() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-motion-cli-{}-{n}", std::process::id()));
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

    // Punch-in preset on the video clip v1/c2-2.
    let applied = run_json(
        &exe,
        &["edit", &dir, "--json", "motion", "--track", "v1", "--clip", "c2-2", "--preset", "punch-in"],
    );
    assert_eq!(
        applied["entry"]["operations"][0]["op"], "set_clip_motion",
        "{applied}"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    let fx = &effects[0];
    assert_eq!(fx["id"], "motion-qtblend");
    assert_eq!(fx["service"], "qtblend");
    assert_eq!(fx["params"]["rect"], "18.750%/18.750%:62.500%x62.500%:100");

    // The bridge wrote the qtblend filter into the working Kdenlive XML.
    let working = std::fs::read_to_string(session.join("working.kdenlive")).unwrap();
    assert!(working.contains("qtblend"), "missing qtblend filter: {working}");
    assert!(working.contains("18.750%/18.750%:62.500%x62.500%:100"), "{working}");

    // Explicit zoom/centre updates the same effect in place.
    let applied = run_json(
        &exe,
        &[
            "edit", &dir, "--json", "motion", "--track", "v1", "--clip", "c2-2",
            "--zoom", "1.4", "--center-x", "0.58", "--center-y", "0.5",
        ],
    );
    assert_eq!(
        applied["entry"]["operations"][0]["op"], "set_clip_motion",
        "{applied}"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    assert_eq!(effects[0]["params"]["rect"], "22.286%/14.286%:71.429%x71.429%:100");

    // A colour grade on the same clip keeps both effects separate.
    run_json(
        &exe,
        &["edit", &dir, "--json", "grade", "--track", "v1", "--clip", "c2-2", "--preset", "warm"],
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 2, "{effects:?}");
    assert!(effects.iter().any(|e| e["id"] == "motion-qtblend"));
    assert!(effects.iter().any(|e| e["id"] == "grade-lgg"));

    // Neutral preset removes only the motion effect; undo restores it.
    let applied = run_json(
        &exe,
        &["edit", &dir, "--json", "motion", "--track", "v1", "--clip", "c2-2", "--preset", "neutral"],
    );
    assert_eq!(
        applied["entry"]["operations"][0]["op"], "set_clip_motion",
        "{applied}"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    assert_eq!(effects[0]["id"], "grade-lgg");
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert!(effects.iter().any(|e| e["id"] == "motion-qtblend"), "{effects:?}");
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(clip_effects(&status, "v1", "c2-2")
        .iter()
        .all(|e| e["id"] != "motion-qtblend"));

    // Rejections: unknown preset, out-of-range values and audio clips.
    assert!(run_fail(
        &exe,
        &["edit", &dir, "motion", "--track", "v1", "--clip", "c2-2", "--preset", "spin"]
    )
    .contains("unknown motion preset"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "motion", "--track", "v1", "--clip", "c2-2", "--zoom", "0"]
    )
    .contains("zoom must be"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "motion", "--track", "v1", "--clip", "c2-2", "--center-x", "1.5"]
    )
    .contains("center_x"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "motion", "--track", "a2", "--clip", "c2", "--preset", "punch-in"]
    )
    .contains("not a video track"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "motion", "--track", "v1", "--clip", "missing", "--preset", "punch-in"]
    )
    .contains("not found"));

    let _ = std::fs::remove_dir_all(&root);
}
