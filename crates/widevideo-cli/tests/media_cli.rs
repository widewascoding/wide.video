//! Slice 5 end-to-end test: drives the real `widevideo` binary to import media
//! into the bin (`edit add-source`), probe it, read waveform peaks, run
//! silence/scene analysis and write a thumbnail, all against a synthetic clip
//! generated with FFmpeg.

use serde_json::Value;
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

fn ffmpeg() -> Option<PathBuf> {
    if let Ok(value) = std::env::var("WIDEVIDEO_FFMPEG") {
        if !value.trim().is_empty() && Path::new(&value).exists() {
            return Some(PathBuf::from(value));
        }
    }
    let installed = PathBuf::from(r"C:\Program Files\Kdenlive\bin\ffmpeg.exe");
    installed.exists().then_some(installed)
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

#[test]
fn cli_imports_probes_and_analyzes_media() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipping media cli test: no ffmpeg binary found");
        return;
    };
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-media-e2e-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let session = root.join("session");
    let init = Command::new(&exe)
        .args(["session", "init"])
        .arg(fixture("av.kdenlive"))
        .arg(&session)
        .status()
        .expect("run session init");
    assert!(init.success());
    let dir = session.to_str().unwrap().to_string();

    // Synthetic 3 s clip: red (audio) -> blue (silent) -> green (audio).
    let clip = session.join("synth.mp4");
    let status = Command::new(&ffmpeg)
        .args(["-y", "-v", "error"])
        .args(["-f", "lavfi", "-i", "color=red:s=160x120:d=1"])
        .args(["-f", "lavfi", "-i", "color=blue:s=160x120:d=1"])
        .args(["-f", "lavfi", "-i", "color=green:s=160x120:d=1"])
        .args([
            "-filter_complex",
            "[0:v][1:v][2:v]concat=n=3:v=1:a=0,format=yuv420p[v];sine=f=440:d=3,volume=enable='between(t,1,2)':volume=0[a]",
        ])
        .args(["-map", "[v]", "-map", "[a]", "-r", "25", "-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&clip)
        .output()
        .expect("run ffmpeg");
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );

    // Probe before import, by path relative to the session dir.
    let probe = run_json(&exe, &["media", &dir, "probe", "--path", "synth.mp4", "--json"]);
    assert_eq!(probe["length_frames"], 75, "{probe}");
    assert_eq!(probe["video"]["width"], 160);
    assert_eq!(probe["audio"]["codec"], "aac");

    // Import into the bin via the CLI edit command (journaled + undoable).
    let added = run_json(
        &exe,
        &[
            "edit", &dir, "--json", "add-source", "--id", "s-synth", "--resource",
            "synth.mp4", "--length", "75", "--caption", "Synth",
        ],
    );
    assert_eq!(added["entry"]["applied_revision"], 1, "{added}");
    assert_eq!(added["entry"]["inverse_ops"][0]["op"], "remove_source");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let sources = status["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 4);
    assert_eq!(sources[3]["id"], "s-synth");
    assert_eq!(sources[3]["caption"], "Synth");

    // Probe by bin source id.
    let probe = run_json(&exe, &["media", &dir, "probe", "--source", "s-synth", "--json"]);
    assert_eq!(probe["length_frames"], 75);

    // Peaks, analysis and thumbnail by source id.
    let peaks = run_json(
        &exe,
        &["media", &dir, "peaks", "--source", "s-synth", "--buckets", "6", "--json"],
    );
    let values: Vec<f64> = peaks["peaks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(values.len(), 6);
    assert!(values[3] < 0.001, "{values:?}");
    assert!(values[0] > 0.05, "{values:?}");

    let analysis = run_json(&exe, &["media", &dir, "analyze", "--source", "s-synth", "--json"]);
    assert_eq!(analysis["silence"]["intervals"].as_array().unwrap().len(), 1);
    assert_eq!(analysis["scenes"]["cuts"].as_array().unwrap().len(), 2);

    let thumb = run_json(
        &exe,
        &["media", &dir, "thumbnail", "--source", "s-synth", "--at-s", "0.5", "--max-width", "64", "--json"],
    );
    let thumb_path = PathBuf::from(thumb["output"].as_str().unwrap());
    assert!(thumb_path.exists());
    assert!(thumb_path.starts_with(session.join("thumbs")));

    // Human-readable output stays concise.
    let text = Command::new(&exe)
        .args(["media", &dir, "analyze", "--source", "s-synth"])
        .output()
        .unwrap();
    assert!(text.status.success());
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("silence: 1 interval(s)"), "{stdout}");
    assert!(stdout.contains("scenes: 2 cut(s)"), "{stdout}");

    // Place a clip from the source, then removing the source is rejected.
    let placed = run_json(
        &exe,
        &[
            "edit", &dir, "--json", "add-clip", "--track", "v2", "--id", "c-synth", "--source",
            "s-synth", "--start", "200", "--duration", "75",
        ],
    );
    assert_eq!(placed["entry"]["applied_revision"], 2, "{placed}");
    let blocked = Command::new(&exe)
        .args(["edit", &dir, "remove-source", "--id", "s-synth"])
        .output()
        .unwrap();
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("in use by clip c-synth"));

    // Save: the materialised XML carries the new chain; re-import sees it.
    let out = root.join("saved.kdenlive");
    let saved = Command::new(&exe)
        .args(["session", "save", &dir, "--out"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(saved.status.success(), "{}", String::from_utf8_lossy(&saved.stderr));
    let xml = std::fs::read_to_string(&out).unwrap();
    assert!(xml.contains("synth.mp4"));
    assert!(xml.contains("avformat-novalidate"));
    let reopened = root.join("reopened");
    let re_init = Command::new(&exe)
        .args(["session", "init"])
        .arg(&out)
        .arg(&reopened)
        .output()
        .unwrap();
    assert!(re_init.status.success(), "{}", String::from_utf8_lossy(&re_init.stderr));
    let status = run_json(&exe, &["session", "status", reopened.to_str().unwrap(), "--json"]);
    let sources = status["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 4, "{status}");
    assert_eq!(sources[3]["id"], "s-synth");
    assert_eq!(sources[3]["caption"], "Synth");
    assert_eq!(sources[3]["length"], 75);
    let tracks = status["tracks"].as_array().unwrap();
    let v2 = tracks.iter().find(|t| t["id"] == "v2").unwrap();
    assert!(v2["clips"].as_array().unwrap().iter().any(|c| c["id"] == "c-synth"));

    let _ = std::fs::remove_dir_all(&root);
}
