//! Slice 10 end-to-end test: colour scopes through the real `widevideo` binary.
//! Initialises a session from the av fixture, measures scopes on a rendered
//! frame and checks the bin sums, dimensions and parameter validation.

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

#[test]
fn cli_measures_scopes_on_a_rendered_frame() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-scopes-cli-{}-{n}", std::process::id()));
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

    let output = Command::new(&exe)
        .args(["media", &dir, "scopes", "--frame", "0", "--width", "160", "--json"])
        .output()
        .expect("run media scopes");
    assert!(
        output.status.success(),
        "media scopes failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("scopes JSON");
    assert_eq!(report["frame"], 0);
    assert_eq!(report["width"], 160);
    assert_eq!(report["height"], 90, "16:9 project aspect at 160 wide");
    let pixels = 160u64 * 90;
    assert_eq!(report["pixels"], pixels);
    let sum = |values: &Value| -> u64 {
        values
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .sum()
    };
    let hist = &report["histogram"];
    for channel in ["r", "g", "b", "luma"] {
        assert_eq!(hist[channel].as_array().unwrap().len(), 64, "{channel}");
        assert_eq!(sum(&hist[channel]), pixels, "{channel} histogram sum");
    }
    let waveform = &report["waveform"];
    assert_eq!(waveform["columns"], 64);
    assert_eq!(waveform["levels"], 32);
    assert_eq!(waveform["counts"].as_array().unwrap().len(), 64 * 32);
    assert_eq!(sum(&waveform["counts"]), pixels);
    let vectorscope = &report["vectorscope"];
    assert_eq!(vectorscope["grid"], 16);
    assert_eq!(vectorscope["counts"].as_array().unwrap().len(), 256);
    assert_eq!(sum(&vectorscope["counts"]), pixels);
    let mean = report["mean_luma"].as_f64().unwrap();
    let min = report["min_luma"].as_u64().unwrap();
    let max = report["max_luma"].as_u64().unwrap();
    assert!((0.0..=255.0).contains(&mean), "mean luma {mean}");
    assert!(min <= max && max <= 255);
    assert!(PathBuf::from(report["output"].as_str().unwrap()).exists());

    // Human-readable output.
    let text = Command::new(&exe)
        .args(["media", &dir, "scopes", "--frame", "0", "--width", "160"])
        .output()
        .expect("run media scopes text");
    assert!(text.status.success());
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(
        stdout.contains("frame 0 (160x90): mean luma"),
        "unexpected text output:\n{stdout}"
    );

    // Invalid frame and width are refused.
    let bad_frame = Command::new(&exe)
        .args(["media", &dir, "scopes", "--frame", "99999"])
        .output()
        .expect("run media scopes bad frame");
    assert!(!bad_frame.status.success());
    assert!(
        String::from_utf8_lossy(&bad_frame.stderr).contains("outside the project"),
        "{}",
        String::from_utf8_lossy(&bad_frame.stderr)
    );
    let bad_width = Command::new(&exe)
        .args(["media", &dir, "scopes", "--width", "10"])
        .output()
        .expect("run media scopes bad width");
    assert!(!bad_width.status.success());
    assert!(
        String::from_utf8_lossy(&bad_width.stderr).contains("between 64 and 1920"),
        "{}",
        String::from_utf8_lossy(&bad_width.stderr)
    );

    let _ = std::fs::remove_dir_all(&root);
}
