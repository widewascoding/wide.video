//! Slice 9 end-to-end test: clip speed through the real `widevideo` binary.
//! Sets speed with `edit set-speed`, checks `session status`, the saved
//! Kdenlive timewarp producer, reopening, invalid values and undo/redo.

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

fn clip_on<'a>(status: &'a Value, track: &str) -> &'a Value {
    status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == track)
        .unwrap_or_else(|| panic!("no track {track} in {status}"))["clips"]
        .as_array()
        .unwrap()
        .first()
        .expect("track has a clip")
}

#[test]
fn cli_sets_clip_speed_and_round_trips_timewarp() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-speed-cli-{}-{n}", std::process::id()));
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
    let clip_id = clip_on(&status, "v1")["id"].as_str().unwrap().to_string();
    assert_eq!(clip_on(&status, "v1")["speed"], 1.0);
    assert_eq!(clip_on(&status, "v1")["duration"], 500);

    let doubled = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "set-speed",
            "--track",
            "v1",
            "--clip",
            &clip_id,
            "--speed",
            "2",
        ],
    );
    assert_eq!(doubled["entry"]["inverse_ops"][0]["op"], "replace_clip");
    assert_eq!(doubled["entry"]["inverse_ops"][0]["clip"]["speed"], 1.0);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_on(&status, "v1")["speed"], 2.0, "{status}");
    assert_eq!(clip_on(&status, "v1")["duration"], 250);

    // The saved project carries a per-clip timewarp producer wrapping the
    // original resource, and reopening keeps the speed and duration.
    let saved = root.join("saved.kdenlive");
    let saved_str = saved.to_str().unwrap();
    let save = Command::new(&exe)
        .args(["session", "save", &dir, "--out", saved_str])
        .status()
        .expect("run session save");
    assert!(save.success());
    let saved_xml = std::fs::read_to_string(&saved).unwrap();
    assert!(saved_xml.contains("<property name=\"mlt_service\">timewarp</property>"));
    assert!(saved_xml.contains("<property name=\"warp_speed\">2</property>"));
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
    assert_eq!(clip_on(&status, "v1")["speed"], 2.0, "{status}");
    assert_eq!(clip_on(&status, "v1")["duration"], 250);
    assert_eq!(clip_on(&status, "v1")["source_in"], 0);

    // Invalid changes are refused and leave the speed untouched.
    for bad in ["0", "25", "-2"] {
        let err = run_fail(
            &exe,
            &[
                "edit",
                &dir,
                "set-speed",
                "--track",
                "v1",
                "--clip",
                &clip_id,
                "--speed",
                bad,
            ],
        );
        assert!(err.contains("outside 0.01..=20"), "{bad}: {err}");
    }
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "set-speed",
            "--track",
            "v1",
            "--clip",
            &clip_id,
            "--speed",
            "2",
        ],
    );
    assert!(err.contains("already runs at speed 2"), "{err}");
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "set-speed",
            "--track",
            "v1",
            "--clip",
            "clip-404",
            "--speed",
            "2",
        ],
    );
    assert!(err.contains("clip-404") && err.contains("not found"), "{err}");

    // Slowing to 0.5x quadruples the 2x clip back to source length (500
    // frames) and keeps the content; undo/redo restore both states.
    run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "set-speed",
            "--track",
            "v1",
            "--clip",
            &clip_id,
            "--speed",
            "0.5",
        ],
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_on(&status, "v1")["speed"], 0.5, "{status}");
    assert_eq!(clip_on(&status, "v1")["duration"], 1000);
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_on(&status, "v1")["speed"], 2.0, "{status}");
    assert_eq!(clip_on(&status, "v1")["duration"], 250);
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clip_on(&status, "v1")["speed"], 0.5, "{status}");
    assert_eq!(clip_on(&status, "v1")["duration"], 1000);

    let _ = std::fs::remove_dir_all(&root);
}

fn clips_on<'a>(status: &'a Value, track: &str) -> &'a Vec<Value> {
    status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == track)
        .unwrap_or_else(|| panic!("no track {track} in {status}"))["clips"]
        .as_array()
        .unwrap()
}

#[test]
fn cli_applies_speed_ramp_and_round_trips_timewarp_segments() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root =
        std::env::temp_dir().join(format!("widevideo-speed-ramp-cli-{}-{n}", std::process::id()));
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
    let clip_id = clip_on(&status, "v1")["id"].as_str().unwrap().to_string();
    let source_in_before = clip_on(&status, "v1")["source_in"].as_i64().unwrap();
    assert_eq!(clip_on(&status, "v1")["duration"], 500);

    // 0:0.5,0.5:2 ramps the first half of the source at 0.5x (500 frames) and
    // the second half at 2x (125 frames): two gapless segments, the second
    // with a derived id.
    let ramped = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "set-speed-ramp",
            "--track",
            "v1",
            "--clip",
            &clip_id,
            "--points",
            "0:0.5, 0.5:2",
        ],
    );
    assert_eq!(ramped["entry"]["inverse_ops"][0]["op"], "remove_clip");
    assert_eq!(ramped["entry"]["inverse_ops"][1]["op"], "replace_clip");
    let ramp_id = format!("{clip_id}-ramp2");
    assert_eq!(ramped["entry"]["inverse_ops"][0]["clip_id"], ramp_id);
    assert_eq!(
        ramped["entry"]["operations"][0]["op"],
        "set_clip_speed_ramp"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let clips = clips_on(&status, "v1");
    assert_eq!(clips.len(), 2, "{status}");
    assert_eq!(clips[0]["id"], clip_id);
    assert_eq!(clips[0]["speed"], 0.5);
    assert_eq!(clips[0]["duration"], 500);
    assert_eq!(clips[0]["start"], 0);
    assert_eq!(
        clips[0]["source_in"].as_i64().unwrap(),
        (source_in_before as f64 / 0.5).round() as i64
    );
    assert_eq!(clips[1]["id"], ramp_id);
    assert_eq!(clips[1]["speed"], 2.0);
    assert_eq!(clips[1]["duration"], 125);
    assert_eq!(clips[1]["start"], 500);

    // The saved project carries one timewarp producer per segment, and
    // reopening keeps both speeds and durations.
    let saved = root.join("saved.kdenlive");
    let saved_str = saved.to_str().unwrap();
    let save = Command::new(&exe)
        .args(["session", "save", &dir, "--out", saved_str])
        .status()
        .expect("run session save");
    assert!(save.success());
    let saved_xml = std::fs::read_to_string(&saved).unwrap();
    assert_eq!(
        saved_xml
            .matches("<property name=\"mlt_service\">timewarp</property>")
            .count(),
        2,
        "{saved_xml}"
    );
    assert!(saved_xml.contains("<property name=\"warp_speed\">0.5</property>"));
    assert!(saved_xml.contains("<property name=\"warp_speed\">2</property>"));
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
    let clips = clips_on(&status, "v1");
    assert_eq!(clips.len(), 2, "{status}");
    assert_eq!(clips[0]["speed"], 0.5);
    assert_eq!(clips[0]["duration"], 500);
    assert_eq!(clips[1]["speed"], 2.0);
    assert_eq!(clips[1]["duration"], 125);
    assert_eq!(clips[1]["start"], 500);

    // Invalid ramps are refused and leave the segments untouched.
    for (points, needle) in [
        ("0:0.5", "between 2 and 32"),
        ("0.25:1,0.5:2", "must start at at 0"),
        ("0:0.5,0.5:0", "outside 0.01..=20"),
        ("0:0.5,0.5:2,0.5:1", "strictly increasing"),
        ("nope", "invalid speed ramp point"),
    ] {
        let err = run_fail(
            &exe,
            &[
                "edit",
                &dir,
                "set-speed-ramp",
                "--track",
                "v1",
                "--clip",
                &clip_id,
                "--points",
                points,
            ],
        );
        assert!(err.contains(needle), "{points}: {err}");
    }
    let err = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "set-speed-ramp",
            "--track",
            "v1",
            "--clip",
            "clip-404",
            "--points",
            "0:0.5,0.5:2",
        ],
    );
    assert!(err.contains("clip-404") && err.contains("not found"), "{err}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clips_on(&status, "v1").len(), 2);

    // Undo restores the single clip; redo brings both segments back.
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let clips = clips_on(&status, "v1");
    assert_eq!(clips.len(), 1, "{status}");
    assert_eq!(clips[0]["id"], clip_id);
    assert_eq!(clips[0]["speed"], 1.0);
    assert_eq!(clips[0]["duration"], 500);
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(clips_on(&status, "v1").len(), 2);

    let _ = std::fs::remove_dir_all(&root);
}
