//! Slice 12 end-to-end test: AAF (Advanced Authoring Format) export and import
//! through the real `widevideo` binary. Exports a session timeline as a genuine
//! compound file, checks the refusal of unsupported timeline features, and
//! imports the exported file back into another session.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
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

fn run_json(exe: &Path, args: &[&str]) -> Value {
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

fn init_session(exe: &Path, project: &str, session: &Path) {
    let init = Command::new(exe)
        .args(["session", "init"])
        .arg(fixture(project))
        .arg(session)
        .status()
        .expect("run session init");
    assert!(init.success(), "session init failed for {project}");
}

fn rpc(exe: &Path, dir: &str, method: &str, params: Value) -> Value {
    let response = run_json(exe, &["rpc", dir, method, "--params", &params.to_string()]);
    assert!(response.get("error").is_none(), "rpc {method} failed: {response}");
    response["result"].clone()
}

/// Remove every clip from the session's tracks as one committed transaction.
fn clear_clips(exe: &Path, dir: &str) -> Value {
    let status = rpc(exe, dir, "timeline.inspect", json!({}));
    let mut operations = Vec::new();
    for track in status["tracks"].as_array().unwrap() {
        if let Some(clips) = track["clips"].as_array() {
            for clip in clips {
                operations.push(json!({
                    "op": "remove_clip",
                    "track_id": track["id"],
                    "clip_id": clip["id"],
                }));
            }
        }
    }
    let revision = rpc(exe, dir, "project.inspect", json!({}))["revision"].clone();
    rpc(
        exe,
        dir,
        "edit.apply",
        json!({
            "transaction": {
                "label": "clear clips",
                "actor": "human",
                "base_revision": revision,
                "operations": operations,
            }
        }),
    )
}

#[test]
fn cli_exports_aaf_and_refuses_unsupported_features() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-aaf-cli-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // Missing-proxy fixture: four media clips on picture and sound tracks.
    let session = root.join("session");
    init_session(&exe, "missing-proxy.kdenlive", &session);
    let dir = session.to_str().unwrap().to_string();

    let exported = run_json(&exe, &["aaf", &dir, "--json"]);
    assert_eq!(exported["title"], "Sequence 1", "{exported}");
    assert_eq!(exported["frame_rate"], json!({ "num": 25, "den": 1 }), "{exported}");
    assert_eq!(exported["duration_frames"], 11, "{exported}");
    assert_eq!(exported["clips"], 4, "{exported}");
    assert_eq!(exported["compositions"], 1, "{exported}");
    let out_path = PathBuf::from(exported["output"].as_str().unwrap());
    assert_eq!(out_path, session.join("timeline.aaf"));
    let bytes = std::fs::read(&out_path).expect("read exported AAF");
    assert_eq!(exported["bytes"].as_u64().unwrap() as usize, bytes.len());
    assert_eq!(&bytes[..4], &[0xd0, 0xcf, 0x11, 0xe0], "not a compound file");

    // Custom output path and title override.
    let exported = run_json(
        &exe,
        &["aaf", &dir, "--out", "exports/cut-v1.aaf", "--title", "My Cut", "--json"],
    );
    assert_eq!(exported["title"], "My Cut");
    let custom = PathBuf::from(exported["output"].as_str().unwrap());
    assert_eq!(custom, session.join("exports").join("cut-v1.aaf"));
    assert_eq!(
        &std::fs::read(&custom).unwrap()[..4],
        &[0xd0, 0xcf, 0x11, 0xe0]
    );

    // Human-readable output.
    let output = Command::new(&exe)
        .args(["aaf", &dir, "--out", "exports/plain.aaf"])
        .output()
        .expect("run widevideo aaf text");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("exported AAF with 4 clip(s), 2 track(s) and 2 master(s)")
            && stdout.contains("(11 frames, 25/1 fps) to ")
            && stdout.contains("plain.aaf"),
        "unexpected text output:\n{stdout}"
    );

    // Generator-only fixture: title/generator clips cannot be carried and the
    // export is refused with an explicit error.
    let generators = root.join("generators");
    init_session(&exe, "av.kdenlive", &generators);
    let gen_dir = generators.to_str().unwrap().to_string();
    let output = Command::new(&exe)
        .args(["aaf", &gen_dir])
        .output()
        .expect("run widevideo aaf generators");
    assert!(!output.status.success(), "generator export should fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("does not support title/generator clip"),
        "unexpected error:\n{stderr}"
    );
    assert!(!generators.join("timeline.aaf").exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_imports_aaf_and_reports_round_trip() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-aaf-import-cli-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // Source session: clear the generator clips, then place one real media
    // clip whose file exists at an absolute path.
    let source_session = root.join("source");
    init_session(&exe, "av.kdenlive", &source_session);
    let source_dir = source_session.to_str().unwrap().to_string();
    let media_dir = source_session.join("media");
    std::fs::create_dir_all(&media_dir).unwrap();
    let media_file = media_dir.join("shot one.mp4");
    std::fs::write(&media_file, b"bytes").unwrap();
    clear_clips(&exe, &source_dir);
    let status = rpc(&exe, &source_dir, "timeline.inspect", json!({}));
    let video_track = status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["kind"] == "video")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = rpc(&exe, &source_dir, "project.inspect", json!({}))["revision"].clone();
    let applied = rpc(
        &exe,
        &source_dir,
        "edit.apply",
        json!({
            "transaction": {
                "label": "place real clip",
                "actor": "human",
                "base_revision": revision,
                "operations": [
                    {
                        "op": "add_source",
                        "source": {
                            "id": "real-1",
                            "service": "avformat-novalidate",
                            "resource": media_file.display().to_string(),
                            "length": 500,
                            "caption": "Shot One",
                            "hash": null,
                            "extra": {}
                        }
                    },
                    {
                        "op": "add_clip",
                        "track_id": video_track,
                        "clip": {
                            "id": "real-clip-1",
                            "source_id": "real-1",
                            "resource": null,
                            "start": 10,
                            "duration": 20,
                            "source_in": 5,
                            "speed": 1.0,
                            "effects": [],
                            "label": "Real Clip",
                            "color": null
                        }
                    }
                ]
            }
        }),
    );
    assert_eq!(applied["status"], "committed", "{applied}");
    let exported = run_json(&exe, &["aaf", &source_dir, "--out", "cut.aaf", "--json"]);
    assert_eq!(exported["clips"], 1, "{exported}");
    assert_eq!(exported["duration_frames"], 30, "{exported}");
    let title = exported["title"].as_str().unwrap().to_string();
    let aaf_bytes = std::fs::read(source_session.join("cut.aaf")).unwrap();

    // Target session: clear its generator clips, copy the AAF in and import.
    let session = root.join("session");
    init_session(&exe, "av.kdenlive", &session);
    let dir = session.to_str().unwrap().to_string();
    clear_clips(&exe, &dir);
    std::fs::write(session.join("cut.aaf"), &aaf_bytes).unwrap();

    let imported = run_json(&exe, &["aaf-import", &dir, "cut.aaf", "--json"]);
    assert_eq!(imported["status"], "committed", "{imported}");
    assert_eq!(imported["title"], title, "{imported}");
    assert_eq!(imported["fps"], 25);
    assert_eq!(imported["clips"], 1, "{imported}");
    assert_eq!(imported["skipped"], 0, "{imported}");
    assert_eq!(imported["sources_created"], 1, "{imported}");
    assert_eq!(
        PathBuf::from(imported["aaf"].as_str().unwrap()),
        session.join("cut.aaf")
    );
    let status = rpc(&exe, &dir, "timeline.inspect", json!({}));
    let clip = status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|track| track["clips"].as_array().unwrap())
        .find(|clip| clip["id"] == "aaf-001")
        .unwrap_or_else(|| panic!("missing imported clip: {status}"));
    assert_eq!(clip["start"], 10, "{clip}");
    assert_eq!(clip["duration"], 20, "{clip}");
    assert_eq!(clip["source_in"], 5, "{clip}");
    assert_eq!(clip["label"], "Shot One", "{clip}");
    assert_eq!(clip["source_id"], "aaf-src-1", "{clip}");
    let source = status["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "aaf-src-1")
        .expect("added source");
    assert_eq!(source["caption"], "Shot One");
    assert_eq!(
        PathBuf::from(source["resource"].as_str().unwrap()),
        media_file
    );

    // Importing the same AAF again overlaps the placed clip and is refused.
    let output = Command::new(&exe)
        .args(["aaf-import", &dir, "cut.aaf"])
        .output()
        .expect("run widevideo aaf-import overlap");
    assert!(!output.status.success(), "overlap import should fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("overlaps existing clip 'aaf-001'"),
        "unexpected error:\n{stderr}"
    );

    // Human-readable output on a fresh session.
    let plain = root.join("plain");
    init_session(&exe, "av.kdenlive", &plain);
    let plain_dir = plain.to_str().unwrap().to_string();
    clear_clips(&exe, &plain_dir);
    std::fs::write(plain.join("cut.aaf"), &aaf_bytes).unwrap();
    let output = Command::new(&exe)
        .args(["aaf-import", &plain_dir, "cut.aaf"])
        .output()
        .expect("run widevideo aaf-import text");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("imported 1 AAF clip(s) at 25 fps (0 skipped,")
            && stdout.contains("source(s) added) from "),
        "unexpected text output:\n{stdout}"
    );

    let _ = std::fs::remove_dir_all(&root);
}
