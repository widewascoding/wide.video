//! Slice 11 end-to-end test: automatic re-cut to a reference/template pacing
//! through the real `widevideo` binary (`widevideo recut`).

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
fn cli_recuts_bin_footage_to_template_and_reference_pacing() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-recut-cli-{}-{n}", std::process::id()));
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

    // Two media sources with known lengths and two empty video tracks.
    let params = r#"{"transaction":{"label":"recut setup","actor":"human","base_revision":0,"operations":[
        {"op":"add_source","source":{"id":"m1","service":"avformat-novalidate","resource":"C:/media/a.mp4","length":60,"caption":"A"}},
        {"op":"add_source","source":{"id":"m2","service":"avformat-novalidate","resource":"C:/media/b.mp4","length":30,"caption":"B"}},
        {"op":"add_track","track":{"id":"v9","kind":"video","name":"Recut"}},
        {"op":"add_track","track":{"id":"v10","kind":"video","name":"Recut 2"}}
    ]}}"#;
    let setup = run_json(&exe, &["rpc", &dir, "edit.apply", "--params", params]);
    assert_eq!(setup["result"]["status"], "committed", "{setup}");

    // Dry run names the shots without touching the session.
    let dry = run_json(
        &exe,
        &["recut", &dir, "--template", "social-fast", "--track", "v9", "--dry-run", "--json"],
    );
    assert_eq!(dry["applied"], false, "{dry}");
    assert_eq!(dry["pattern_frames"], serde_json::json!([20]));
    assert_eq!(dry["shots"], 5, "{dry}");
    assert_eq!(dry["total_frames"], 90);
    assert_eq!(dry["grades"], 5);
    assert_eq!(dry["motions"], 5);
    assert_eq!(dry["operation_count"], 15);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["revision"], 1, "{status}");

    // Text dry run lists the planned clips and the source.
    let text = run_text(
        &exe,
        &["recut", &dir, "--template", "social-fast", "--track", "v9", "--dry-run"],
    );
    assert!(
        text.contains("would re-cut 5 shot(s) on track v9: 90 frame(s) from 2 source(s) (5 grade(s), 5 motion(s), 0 transition(s)) using template:social-fast"),
        "{text}"
    );
    assert!(text.contains("clip recut-001 on v9 at 0..20 from m1 (source in 0)"), "{text}");
    assert!(text.contains("clip recut-005 on v9 at 80..90 from m2 (source in 20)"), "{text}");

    // Apply writes the clips and their look.
    let applied = run_json(
        &exe,
        &["recut", &dir, "--template", "social-fast", "--track", "v9", "--json"],
    );
    assert_eq!(applied["applied"], true, "{applied}");
    assert_eq!(applied["outcome"]["status"], "committed", "{applied}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["revision"], 2, "{status}");
    let v9 = status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "v9")
        .expect("track v9");
    let clips = v9["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 5, "{v9}");
    let ids: Vec<&str> = clips.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        vec!["recut-001", "recut-002", "recut-003", "recut-004", "recut-005"]
    );
    assert_eq!(clips[3]["source_id"], "m2");
    assert_eq!(clips[4]["duration"], 10);
    assert!(clips[0]["effects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|fx| fx["id"].as_str().unwrap().starts_with("grade-lgg")));

    // Pacing only: `--no-look` with the 2 s vlog-warm template gives 50+10+30.
    let plain = run_json(
        &exe,
        &["recut", &dir, "--template", "vlog-warm", "--track", "v10", "--no-look", "--json"],
    );
    assert_eq!(plain["applied"], true, "{plain}");
    assert_eq!(plain["pattern_frames"], serde_json::json!([50]));
    assert_eq!(plain["shots"], 3, "{plain}");
    assert_eq!(plain["total_frames"], 90);
    assert_eq!(plain["grades"], 0);
    assert_eq!(plain["motions"], 0);
    assert_eq!(plain["operation_count"], 3);

    // A reference with a user transition: the re-cut lands on the first empty
    // video track (the fixture's v2) and replicates the transition as a blend
    // from the video track below it (v1 -> v2).
    let reference = root.join("reference");
    let init = Command::new(&exe)
        .args(["session", "init"])
        .arg(fixture("av.kdenlive"))
        .arg(&reference)
        .status()
        .expect("run session init for reference");
    assert!(init.success());
    let ref_dir = reference.to_str().unwrap().to_string();
    let tr = run_json(
        &exe,
        &[
            "edit", &ref_dir, "--json", "add-transition", "--id", "ref-luma", "--service",
            "luma", "--from-track", "v1", "--to-track", "v2",
        ],
    );
    assert_eq!(tr["entry"]["operations"][0]["op"], "add_transition", "{tr}");
    assert_eq!(tr["entry"]["operations"][0]["transition"]["service"], "luma", "{tr}");
    let recut = run_json(&exe, &["recut", &dir, "--reference", &ref_dir, "--json"]);
    assert_eq!(recut["applied"], true, "{recut}");
    assert_eq!(recut["new_track"], false, "{recut}");
    assert_eq!(recut["track_id"], "v2", "{recut}");
    assert_eq!(recut["shots"], 2, "{recut}");
    assert_eq!(recut["transitions"], 1, "{recut}");
    assert_eq!(recut["transition_services"], serde_json::json!(["luma"]));
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let transitions = status["transitions"].as_array().expect("transitions array");
    assert_eq!(transitions.len(), 1, "{status}");
    assert_eq!(transitions[0]["id"], "recut-tr-001");
    assert_eq!(transitions[0]["service"], "luma");
    assert_eq!(transitions[0]["from_track"], "v1");
    assert_eq!(transitions[0]["to_track"], "v2");

    // Refusals: occupied track, missing source, unknown template.
    let err = run_fail(
        &exe,
        &["recut", &dir, "--reference", "base.kdenlive", "--track", "v9"],
    );
    assert!(err.contains("already has clips"), "{err}");
    let err = run_fail(&exe, &["recut", &dir, "--track", "v10"]);
    assert!(
        err.contains("requires 'template' (built-in name) or 'reference'"),
        "{err}"
    );
    let err = run_fail(
        &exe,
        &["recut", &dir, "--template", "nope", "--track", "v10"],
    );
    assert!(err.contains("unknown style template"), "{err}");

    let _ = std::fs::remove_dir_all(&root);
}
