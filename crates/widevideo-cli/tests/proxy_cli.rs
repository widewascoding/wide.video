//! Slice 8 follow-up end-to-end test: proxy freshness and per-source proxy
//! controls through the real `widevideo` CLI (`media proxies`, `media proxy`,
//! `media proxy-delete`).

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn run(exe: &Path, args: &[&str]) -> std::process::Output {
    Command::new(exe).args(args).output().expect("run widevideo")
}

fn run_json(exe: &Path, args: &[&str]) -> Value {
    let output = run(exe, args);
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
fn cli_reports_stale_proxies_rebuilds_and_deletes_per_source() {
    if ffmpeg().is_none() {
        eprintln!("skipping proxy cli test: no ffmpeg binary found");
        return;
    }
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let root = std::env::temp_dir().join(format!("widevideo-proxy-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let session = root.join("session");
    let init = Command::new(&exe)
        .args(["session", "init"])
        .arg(fixture("av.kdenlive"))
        .arg(&session)
        .output()
        .expect("run session init");
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let dir = session.to_str().unwrap().to_string();

    let blue = fixture("blue.mp4");
    let add = Command::new(&exe)
        .args(["edit", &dir, "add-source", "--id", "s-blue", "--resource"])
        .arg(&blue)
        .args(["--length", "5"])
        .output()
        .expect("run add-source");
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );

    // Before: one missing candidate proxy.
    let before = run_json(&exe, &["media", &dir, "proxies", "--json"]);
    assert_eq!(before["ready"], 0, "{before}");
    assert_eq!(before["stale"], 0, "{before}");
    assert_eq!(before["missing"], 1, "{before}");
    let entry = before["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["source_id"] == "s-blue")
        .cloned()
        .unwrap();
    assert_eq!(entry["candidate"], true, "{entry}");
    assert_eq!(entry["proxy_status"], "missing", "{entry}");

    // Build: fresh 480p proxy recorded with a source fingerprint.
    let built = run_json(&exe, &["media", &dir, "proxy", "--source", "s-blue", "--json"]);
    assert_eq!(built["height"], 480, "{built}");
    assert_eq!(built["reused"], false, "{built}");
    let proxy_path = PathBuf::from(built["proxy"].as_str().unwrap());
    assert!(proxy_path.exists());
    let fresh = run_json(&exe, &["media", &dir, "proxies", "--json"]);
    assert_eq!(fresh["ready"], 1, "{fresh}");
    assert_eq!(fresh["stale"], 0, "{fresh}");

    // Simulate a modified source: bump the recorded original size in the index.
    let index_path = session.join("proxies").join("index.json");
    let mut index: Value =
        serde_json::from_str(&std::fs::read_to_string(&index_path).unwrap()).unwrap();
    let record = &mut index["proxies"][0];
    assert!(record["original_mtime_ns"].is_u64(), "{index}");
    record["original_bytes"] = Value::from(record["original_bytes"].as_u64().unwrap() + 1);
    std::fs::write(&index_path, serde_json::to_string_pretty(&index).unwrap()).unwrap();

    // Text output marks the proxy stale; JSON reports the stale count.
    let stale_text = run(&exe, &["media", &dir, "proxies"]);
    assert!(stale_text.status.success());
    let stale_out = String::from_utf8_lossy(&stale_text.stdout);
    assert!(stale_out.contains("stale"), "{stale_out}");
    assert!(stale_out.contains("1 stale"), "{stale_out}");
    let stale = run_json(&exe, &["media", &dir, "proxies", "--json"]);
    assert_eq!(stale["ready"], 0, "{stale}");
    assert_eq!(stale["stale"], 1, "{stale}");
    assert_eq!(stale["missing"], 0, "{stale}");

    // Rebuilding without --force refreshes the stale proxy in place.
    let refreshed = run_json(&exe, &["media", &dir, "proxy", "--source", "s-blue", "--json"]);
    assert_eq!(refreshed["reused"], false, "{refreshed}");
    assert_eq!(refreshed["replaced"], true, "{refreshed}");
    let fresh_again = run_json(&exe, &["media", &dir, "proxies", "--json"]);
    assert_eq!(fresh_again["ready"], 1, "{fresh_again}");
    assert_eq!(fresh_again["stale"], 0, "{fresh_again}");
    // A second build now reuses the fresh proxy.
    let reused = run_json(&exe, &["media", &dir, "proxy", "--source", "s-blue", "--json"]);
    assert_eq!(reused["reused"], true, "{reused}");

    // Per-source delete removes the proxy file and keeps the original.
    let deleted = run_json(
        &exe,
        &["media", &dir, "proxy-delete", "--source", "s-blue", "--json"],
    );
    assert_eq!(deleted["deleted"], true, "{deleted}");
    assert_eq!(deleted["removed_records"], 1, "{deleted}");
    assert!(deleted["freed_bytes"].as_u64().unwrap() > 0, "{deleted}");
    assert!(!proxy_path.exists(), "proxy file still exists");
    assert!(blue.exists(), "original media was removed");
    let after_delete = run_json(&exe, &["media", &dir, "proxies", "--json"]);
    assert_eq!(after_delete["ready"], 0, "{after_delete}");
    assert_eq!(after_delete["missing"], 1, "{after_delete}");

    // Plain-text delete with nothing left is a quiet success.
    let none = run(&exe, &["media", &dir, "proxy-delete", "--source", "s-blue"]);
    assert!(none.status.success());
    assert!(
        String::from_utf8_lossy(&none.stdout).contains("no proxy to delete for s-blue"),
        "{}",
        String::from_utf8_lossy(&none.stdout)
    );

    // Unknown source is an error.
    let bad = run(&exe, &["media", &dir, "proxy-delete", "--source", "nope"]);
    assert!(!bad.status.success());

    // Batch build: builds every missing/stale candidate in one pass.
    let batch = run_json(&exe, &["media", &dir, "proxies", "--build", "--json"]);
    assert_eq!(batch["requested"], 1, "{batch}");
    assert_eq!(batch["built"], 1, "{batch}");
    assert_eq!(batch["reused"], 0, "{batch}");
    assert_eq!(batch["failed"], 0, "{batch}");
    assert_eq!(batch["results"][0]["source_id"], "s-blue", "{batch}");
    assert_eq!(batch["results"][0]["height"], 480, "{batch}");
    assert_eq!(batch["proxies"]["ready"], 1, "{batch}");
    assert_eq!(batch["proxies"]["missing"], 0, "{batch}");
    let batch_proxy = PathBuf::from(batch["results"][0]["proxy"].as_str().unwrap());
    assert!(batch_proxy.exists());

    // A second batch is a no-op: fresh proxies are skipped.
    let again = run_json(&exe, &["media", &dir, "proxies", "--build", "--json"]);
    assert_eq!(again["requested"], 0, "{again}");
    assert_eq!(again["built"], 0, "{again}");
    assert_eq!(again["reused"], 0, "{again}");
    assert_eq!(again["skipped"], 1, "{again}");

    // --force rebuilds fresh proxies and an explicit --height applies to all.
    let forced = run_json(
        &exe,
        &[
            "media", &dir, "proxies", "--build", "--force", "--height", "240", "--json",
        ],
    );
    assert_eq!(forced["requested"], 1, "{forced}");
    assert_eq!(forced["built"], 1, "{forced}");
    assert_eq!(forced["reused"], 0, "{forced}");
    assert_eq!(forced["results"][0]["height"], 240, "{forced}");
    assert_eq!(forced["proxies"]["ready"], 1, "{forced}");

    // Plain-text batch output reports when there is nothing left to build.
    let fresh_text = run(&exe, &["media", &dir, "proxies", "--build"]);
    assert!(
        fresh_text.status.success(),
        "{}",
        String::from_utf8_lossy(&fresh_text.stderr)
    );
    let fresh_out = String::from_utf8_lossy(&fresh_text.stdout);
    assert!(
        fresh_out.contains("all candidate proxies are already fresh"),
        "{fresh_out}"
    );

    // Delete then rebuild through the batch command in plain-text mode.
    run_json(&exe, &["media", &dir, "proxy-delete", "--source", "s-blue", "--json"]);
    let text = run(&exe, &["media", &dir, "proxies", "--build"]);
    assert!(
        text.status.success(),
        "{}",
        String::from_utf8_lossy(&text.stderr)
    );
    let text_out = String::from_utf8_lossy(&text.stdout);
    assert!(text_out.contains("s-blue: built"), "{text_out}");
    assert!(text_out.contains("proxies: 1 built, 0 reused, 0 skipped, 0 failed"), "{text_out}");
    let rebuilt = run_json(&exe, &["media", &dir, "proxies", "--json"]);
    assert_eq!(rebuilt["ready"], 1, "{rebuilt}");

    let _ = std::fs::remove_dir_all(&root);
}
