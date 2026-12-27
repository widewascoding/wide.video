//! `widevideo perf`: repeatable host-latency probe for target-hardware checks.
//! Runs without melt by skipping the render probes; checks the measured steps
//! and that the edit probe trims and undoes cleanly (revision restored).

use serde_json::Value;
use std::fs;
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

fn fresh_session(tag: &str) -> (PathBuf, PathBuf) {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-perf-probe-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let session = root.join("session");
    let status = Command::new(&exe)
        .args(["session", "init"])
        .arg(fixture("av.kdenlive"))
        .arg(&session)
        .status()
        .expect("run session init");
    assert!(status.success());
    (exe, session)
}

fn inspect_tracks(exe: &std::path::Path, session: &std::path::Path) -> Value {
    let output = Command::new(exe)
        .args(["rpc"])
        .arg(session)
        .args(["timeline.inspect", "--params", "{\"playhead\":100}"])
        .output()
        .expect("run timeline.inspect");
    assert!(
        output.status.success(),
        "rpc failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("inspect JSON");
    value["tracks"].clone()
}

#[test]
fn perf_probe_measures_host_steps_and_restores_the_revision() {
    let (exe, session) = fresh_session("host");
    let tracks_before = inspect_tracks(&exe, &session);
    let output = Command::new(&exe)
        .args(["perf"])
        .arg(&session)
        .args(["--frame", "100", "--skip-render", "--json"])
        .output()
        .expect("run widevideo perf");
    assert!(
        output.status.success(),
        "perf failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("perf JSON");
    assert_eq!(value["transport"], "inprocess");
    assert_eq!(value["frame"], 100);
    let results = &value["results"];
    for step in ["session.status", "timeline.inspect", "edit.apply.trim", "edit.undo"] {
        let ms = results[step]["ms"].as_f64().unwrap_or_else(|| {
            panic!("missing ms for {step}: {}", results[step]);
        });
        assert!(ms >= 0.0, "negative ms for {step}");
    }
    let revision = results["session.status"]["revision"].as_u64().unwrap();
    assert!(results["timeline.inspect"]["tracks"].as_u64().unwrap() >= 1);
    assert_eq!(results["edit.apply.trim"]["status"], "committed");
    assert_eq!(results["edit.undo"]["status"], "committed");
    assert_eq!(results["preview.frame"]["skipped"], true);
    assert_eq!(results["preview.playback"]["skipped"], true);

    // The trim was undone: the timeline matches the state before the probe
    // (the revision counter itself moves forward on every journal entry).
    let tracks_after = inspect_tracks(&exe, &session);
    assert_eq!(tracks_after, tracks_before);
    let status = Command::new(&exe)
        .args(["session", "status"])
        .arg(&session)
        .arg("--json")
        .output()
        .expect("run session status");
    assert!(status.status.success());
    let after: Value = serde_json::from_slice(&status.stdout).expect("status JSON");
    assert!(after["revision"].as_u64().unwrap() > revision);

    // Plain-text output prints the measured steps too.
    let plain = Command::new(&exe)
        .args(["perf"])
        .arg(&session)
        .args(["--frame", "100", "--skip-render"])
        .output()
        .expect("run widevideo perf text");
    assert!(
        plain.status.success(),
        "perf text failed:\n{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let text = String::from_utf8_lossy(&plain.stdout);
    assert!(text.contains("perf "), "missing header: {text}");
    assert!(text.contains("session.status"), "missing status row: {text}");
    assert!(text.contains("timeline.inspect"), "missing inspect row: {text}");
    assert!(text.contains("edit.apply.trim"), "missing edit row: {text}");
    assert!(text.contains("skipped"), "missing skipped rows: {text}");
}

#[test]
fn perf_probe_uses_the_running_server_when_one_is_present() {
    let (exe, session) = fresh_session("ipc");
    let mut server = Command::new(&exe)
        .args(["serve"])
        .arg(&session)
        .spawn()
        .expect("start widevideo serve");
    let discovery = session.join("server.json");
    let mut ready = false;
    for _ in 0..200 {
        if discovery.exists() {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(ready, "server did not publish server.json");
    let output = Command::new(&exe)
        .args(["perf"])
        .arg(&session)
        .args(["--skip-render", "--json"])
        .output()
        .expect("run widevideo perf via ipc");
    let _ = server.kill();
    let _ = server.wait();
    assert!(
        output.status.success(),
        "perf via server failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("perf JSON");
    assert_eq!(value["transport"], "ipc");
    assert_eq!(value["results"]["edit.apply.trim"]["status"], "committed");
    assert_eq!(value["results"]["edit.undo"]["status"], "committed");
}
