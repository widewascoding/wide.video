//! Slice 9 end-to-end test: user transitions through the real `widevideo`
//! binary. Adds a transition, checks it in `session status`, updates its
//! service, tracks, typed params and disabled flag with `update-transition`,
//! verifies undo/redo, and rejects bad update input without touching the
//! project.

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
fn cli_adds_updates_and_undoes_a_transition() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-transitions-cli-{}-{n}",
        std::process::id()
    ));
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

    run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "add-transition",
            "--id",
            "tr-1",
            "--service",
            "luma",
            "--from-track",
            "v1",
            "--to-track",
            "v2",
            "--param",
            "kdenlive_id=dissolve",
            "--param",
            "softness=0.25",
        ],
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let transitions = status["transitions"].as_array().expect("transitions array");
    assert_eq!(transitions.len(), 1, "{status}");
    assert_eq!(transitions[0]["id"], "tr-1");
    assert_eq!(transitions[0]["service"], "luma");
    assert_eq!(transitions[0]["from_track"], "v1");
    assert_eq!(transitions[0]["to_track"], "v2");
    assert_eq!(transitions[0]["params"]["kdenlive_id"], "dissolve");
    assert_eq!(transitions[0]["params"]["softness"], 0.25);
    assert_eq!(transitions[0]["disabled"], false);

    // Update service, tracks, params and disabled in one step.
    let updated = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "update-transition",
            "--id",
            "tr-1",
            "--service",
            "mix",
            "--from-track",
            "none",
            "--to-track",
            "v1",
            "--param",
            "always_active=1",
            "--param",
            "sum=1",
            "--disabled=true",
        ],
    );
    assert_eq!(updated["entry"]["inverse_ops"][0]["op"], "update_transition");
    assert_eq!(
        updated["entry"]["inverse_ops"][0]["transition"]["service"],
        "luma"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let transitions = status["transitions"].as_array().expect("transitions array");
    assert_eq!(transitions.len(), 1);
    assert_eq!(transitions[0]["service"], "mix");
    assert!(transitions[0]["from_track"].is_null(), "{status}");
    assert_eq!(transitions[0]["to_track"], "v1");
    assert_eq!(transitions[0]["params"]["always_active"], 1.0);
    assert_eq!(transitions[0]["params"]["sum"], 1.0);
    assert!(transitions[0]["params"].get("softness").is_none());
    assert_eq!(transitions[0]["disabled"], true);

    // Partial update keeps the untouched fields, and clear-params empties the map.
    run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "update-transition",
            "--id",
            "tr-1",
            "--disabled=false",
            "--clear-params",
        ],
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let transitions = status["transitions"].as_array().expect("transitions array");
    assert_eq!(transitions[0]["service"], "mix");
    assert_eq!(transitions[0]["disabled"], false);
    assert_eq!(transitions[0]["params"].as_object().unwrap().len(), 0);

    // Invalid updates fail cleanly and leave the project untouched.
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "update-transition",
            "--id",
            "tr-1",
            "--clear-params",
            "--param",
            "sum=1",
        ],
    );
    assert!(err.contains("--clear-params"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "update-transition",
            "--id",
            "tr-1",
            "--to-track",
            "v9",
        ],
    );
    assert!(err.contains("unknown track"), "{err}");
    let err = run_fail(&exe, &["edit", &dir, "update-transition", "--id", "tr-404"]);
    assert!(err.contains("not found"), "{err}");

    // Undo steps back through the updates to the original luma transition.
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let transitions = status["transitions"].as_array().expect("transitions array");
    assert_eq!(transitions[0]["service"], "luma");
    assert_eq!(transitions[0]["from_track"], "v1");
    assert_eq!(transitions[0]["to_track"], "v2");
    assert_eq!(transitions[0]["params"]["softness"], 0.25);
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["transitions"][0]["service"], "mix");

    let _ = std::fs::remove_dir_all(&root);
}
