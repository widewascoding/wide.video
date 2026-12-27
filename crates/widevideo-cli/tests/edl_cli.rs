//! Slice 12 end-to-end test: CMX3600 EDL export through the real `widevideo`
//! binary. Initialises a session from the av fixture, exports the timeline as
//! an EDL and checks the header, event wording and custom output/title.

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

#[test]
fn cli_exports_cmx3600_edl() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-edl-cli-{}-{n}", std::process::id()));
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

    // Default export: timeline.edl inside the session directory.
    let exported = run_json(&exe, &["edl", &dir, "--json"]);
    assert_eq!(exported["events"], 2, "{exported}");
    assert_eq!(exported["fps"], 25, "{exported}");
    assert_eq!(exported["title"], "Untitled", "{exported}");
    let out_path = PathBuf::from(exported["output"].as_str().unwrap());
    assert_eq!(out_path, session.join("timeline.edl"));
    let text = std::fs::read_to_string(&out_path).expect("read exported EDL");
    assert_eq!(exported["bytes"].as_u64().unwrap() as usize, text.len());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "TITLE: Untitled");
    assert_eq!(lines[1], "FCM: NON-DROP FRAME");
    assert_eq!(lines[2], "");
    assert!(
        lines[3].starts_with("001  ") && lines[3].contains(" V     C        "),
        "{:?}",
        lines[3]
    );
    assert!(
        lines[3].ends_with("00:00:00:00 00:00:20:00 00:00:00:00 00:00:20:00"),
        "{:?}",
        lines[3]
    );
    assert_eq!(text.matches("* FROM CLIP NAME:").count(), 2, "{text}");
    assert!(
        lines.iter().any(|l| l.contains(" A2    C        ")),
        "audio event missing:\n{text}"
    );
    assert!(exported["warnings"].as_array().unwrap().is_empty(), "{exported}");

    // Custom output and title override; relative output resolves in the session.
    let exported = run_json(
        &exe,
        &[
            "edl",
            &dir,
            "--out",
            "exports/cut-v1.edl",
            "--title",
            "My Cut",
            "--json",
        ],
    );
    assert_eq!(exported["title"], "My Cut");
    let custom = PathBuf::from(exported["output"].as_str().unwrap());
    assert_eq!(custom, session.join("exports").join("cut-v1.edl"));
    let custom_text = std::fs::read_to_string(&custom).unwrap();
    assert!(custom_text.starts_with("TITLE: My Cut\nFCM: NON-DROP FRAME\n"));

    // Human-readable output.
    let output = Command::new(&exe)
        .args(["edl", &dir, "--out", "exports/plain.edl"])
        .output()
        .expect("run widevideo edl text");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("exported 2 EDL event(s) at 25 fps"),
        "unexpected text output:\n{stdout}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_imports_cmx3600_edl_and_reports_warnings() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-edl-import-cli-{}-{n}",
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

    // Media next to the EDL is added to the bin; a relative SOURCE FILE
    // resolves against the EDL's directory.
    let media_dir = session.join("media");
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::write(media_dir.join("clip one.mp4"), b"bytes").unwrap();
    let edl_path = session.join("edit.edl");
    std::fs::write(
        &edl_path,
        "TITLE: CLI Import\nFCM: NON-DROP FRAME\n\n001  TAPE1 V2 C 00:00:00:10 00:00:01:10 00:00:40:00 00:00:41:00\n* FROM CLIP NAME: Clip One\n* SOURCE FILE: media/clip one.mp4\n002  AX    V  C 00:00:00:00 00:00:01:00 00:00:42:00 00:00:43:00\n",
    )
    .unwrap();
    let imported = run_json(
        &exe,
        &["edl-import", &dir, "edit.edl", "--label", "import CLI", "--json"],
    );
    assert_eq!(imported["status"], "committed", "{imported}");
    assert_eq!(imported["title"], "CLI Import");
    assert_eq!(imported["fps"], 25);
    assert_eq!(imported["events"], 1);
    assert_eq!(imported["skipped"], 1);
    assert_eq!(imported["sources_created"], 1);
    assert_eq!(PathBuf::from(imported["edl"].as_str().unwrap()), edl_path);
    let warnings = imported["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].as_str().unwrap().contains("reel AX"));

    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["revision"], 1, "{status}");
    let track = status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| {
            t["clips"]
                .as_array()
                .is_some_and(|clips| clips.iter().any(|c| c["id"] == "edl-001"))
        })
        .expect("track with imported clip");
    assert_eq!(track["kind"], "video");
    let clip = track["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "edl-001")
        .unwrap();
    assert_eq!(clip["source_id"], "edl-src-1");
    assert_eq!(clip["start"], 1000);
    assert_eq!(clip["duration"], 25);
    assert_eq!(clip["source_in"], 10);
    assert_eq!(clip["label"], "Clip One");
    let source = status["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "edl-src-1")
        .expect("added bin source");
    assert_eq!(source["service"], "avformat-novalidate");
    assert_eq!(source["caption"], "Clip One");
    assert_eq!(
        PathBuf::from(source["resource"].as_str().unwrap()),
        media_dir.join("clip one.mp4")
    );

    // Human-readable output for a later event; the added source is reused.
    let edl2 = session.join("edit2.edl");
    std::fs::write(
        &edl2,
        "FCM: NON-DROP FRAME\n\n001  TAPE1 V2 C 00:00:00:00 00:00:01:00 00:00:50:00 00:00:51:00\n* SOURCE FILE: media/clip one.mp4\n",
    )
    .unwrap();
    let output = Command::new(&exe)
        .args(["edl-import", &dir, "edit2.edl"])
        .output()
        .expect("run widevideo edl-import text");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("imported 1 EDL event(s) at 25 fps (0 skipped,"),
        "unexpected text output:\n{stdout}"
    );

    // Refusals are reported on stderr with a non-zero exit.
    std::fs::write(session.join("drop.edl"), "FCM: DROP FRAME\n").unwrap();
    let output = Command::new(&exe)
        .args(["edl-import", &dir, "drop.edl"])
        .output()
        .expect("run widevideo edl-import refusal");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("drop-frame"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let _ = std::fs::remove_dir_all(&root);
}