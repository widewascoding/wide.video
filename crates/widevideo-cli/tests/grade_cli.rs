//! Slice 10 end-to-end test: lift/gamma/gain colour grading through the real
//! `widevideo` binary. Applies a preset and explicit triples, checks the
//! serialised Kdenlive filter, resets to neutral, undoes and rejects bad input.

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
fn cli_grades_a_clip_and_resets_to_neutral() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-grade-cli-{}-{n}", std::process::id()));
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

    // Warm preset on the video clip v1/c2-2.
    let applied = run_json(
        &exe,
        &["edit", &dir, "grade", "--track", "v1", "--clip", "c2-2", "--preset", "warm", "--json"],
    );
    assert_eq!(applied["entry"]["operations"][0]["op"], "set_clip_grade", "{applied}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    let fx = &effects[0];
    assert_eq!(fx["id"], "grade-lgg");
    assert_eq!(fx["service"], "lift_gamma_gain");
    assert_eq!(fx["params"]["lift_r"], 0.02);
    assert_eq!(fx["params"]["lift_g"], 0.01);
    assert_eq!(fx["params"]["lift_b"], 0.0);
    assert_eq!(fx["params"]["gamma_r"], 1.02);
    assert_eq!(fx["params"]["gamma_g"], 1.0);
    assert_eq!(fx["params"]["gamma_b"], 0.97);
    assert_eq!(fx["params"]["gain_r"], 1.08);
    assert_eq!(fx["params"]["gain_g"], 1.03);
    assert_eq!(fx["params"]["gain_b"], 0.94);

    // The bridge wrote the filter into the working Kdenlive XML.
    let working = std::fs::read_to_string(session.join("working.kdenlive")).unwrap();
    assert!(working.contains("kdenlive_id"), "missing effect filter in working XML");
    assert!(working.contains("lift_gamma_gain"), "{working}");
    assert!(working.contains("lift_r"), "{working}");
    assert!(working.contains("gain_b"), "{working}");

    // Explicit triples update the same grade effect in place (a single value
    // repeats across all three channels).
    let applied = run_json(
        &exe,
        &[
            "edit", &dir, "grade", "--track", "v1", "--clip", "c2-2",
            "--lift", "0.1,-0.05,0", "--gamma", "1.2", "--gain", "0.9,1,1.05", "--json",
        ],
    );
    assert_eq!(applied["entry"]["operations"][0]["op"], "set_clip_grade", "{applied}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    let params = &effects[0]["params"];
    assert_eq!(params["lift_r"], 0.1);
    assert_eq!(params["lift_g"], -0.05);
    assert_eq!(params["lift_b"], 0.0);
    assert_eq!(params["gamma_r"], 1.2);
    assert_eq!(params["gamma_g"], 1.2);
    assert_eq!(params["gamma_b"], 1.2);
    assert_eq!(params["gain_r"], 0.9);
    assert_eq!(params["gain_g"], 1.0);
    assert_eq!(params["gain_b"], 1.05);

    // Neutral preset removes the grade effect; undo restores it.
    let applied = run_json(
        &exe,
        &["edit", &dir, "grade", "--track", "v1", "--clip", "c2-2", "--preset", "neutral", "--json"],
    );
    assert_eq!(applied["entry"]["operations"][0]["op"], "set_clip_grade", "{applied}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(clip_effects(&status, "v1", "c2-2").is_empty());
    run_json(&exe, &["edit", &dir, "undo", "--json"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    assert_eq!(effects[0]["params"]["gain_b"], 1.05);
    run_json(&exe, &["edit", &dir, "redo", "--json"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(clip_effects(&status, "v1", "c2-2").is_empty());

    // Rejections: unknown preset, malformed triple, out-of-range values and
    // audio tracks.
    assert!(run_fail(&exe, &["edit", &dir, "grade", "--track", "v1", "--clip", "c2-2", "--preset", "neon"])
        .contains("unknown colour grade preset"));
    assert!(run_fail(&exe, &["edit", &dir, "grade", "--track", "v1", "--clip", "c2-2", "--lift", "1,2"])
        .contains("three comma-separated"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "grade", "--track", "v1", "--clip", "c2-2", "--gamma", "0"]
    )
    .contains("gamma values"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "grade", "--track", "a2", "--clip", "c2", "--preset", "warm"]
    )
    .contains("not a video track"));
    assert!(run_fail(&exe, &["edit", &dir, "grade", "--track", "v1", "--clip", "missing", "--preset", "warm"])
        .contains("not found"));

    let _ = std::fs::remove_dir_all(&root);
}
