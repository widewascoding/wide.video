//! Main M7 end-to-end test: a session and its media are collected into one
//! portable `.widearchive` and restored as a self-contained, editable session.

use serde_json::Value;
use std::fs;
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

fn fresh_work(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-archive-e2e-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let session = root.join("session");
    fs::create_dir_all(&root).unwrap();
    let status = Command::new(&exe)
        .args(["session", "init"])
        .arg(fixture("av.kdenlive"))
        .arg(&session)
        .status()
        .expect("run session init");
    assert!(status.success());
    (exe, root, session)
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

fn run_fail(exe: &Path, args: &[&str]) -> (String, String) {
    let output = Command::new(exe).args(args).output().expect("run widevideo");
    assert!(
        !output.status.success(),
        "widevideo {args:?} unexpectedly succeeded:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn v1_clip_count(status: &Value) -> usize {
    status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|track| track["id"] == "v1")
        .expect("v1 track")["clips"]
        .as_array()
        .unwrap()
        .len()
}

fn source_resource<'a>(status: &'a Value, id: &str) -> &'a str {
    status["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| source["id"] == id)
        .unwrap_or_else(|| panic!("source {id} missing from {status}"))["resource"]
        .as_str()
        .unwrap()
}

#[test]
fn cli_archives_and_restores_a_portable_session_with_media() {
    let (exe, root, session) = fresh_work("m7");
    let dir = session.to_str().unwrap();

    // Copy a media file outside the session so the archive must bundle it.
    let media_src = root.join("media-src");
    fs::create_dir_all(&media_src).unwrap();
    let blue = media_src.join("blue clip.mp4");
    fs::copy(fixture("blue.mp4"), &blue).unwrap();
    let blue_text = blue.display().to_string();

    run_json(
        &exe,
        &[
            "edit", dir, "--json", "add-source", "--id", "s-blue", "--resource", &blue_text,
            "--length", "5",
        ],
    );
    run_json(
        &exe,
        &[
            "edit", dir, "--json", "add-clip", "--track", "v1", "--id", "c-blue", "--source",
            "s-blue", "--start", "1300", "--duration", "5",
        ],
    );
    let before = run_json(&exe, &["session", "status", dir, "--json"]);
    let rev_before = before["revision"].as_u64().unwrap();
    assert!(rev_before >= 2, "{before}");

    // Archive into a file inside the work folder via the CLI.
    let archive = root.join("bundle.widearchive");
    let archive_text = archive.display().to_string();
    let archived = run_json(
        &exe,
        &["session", "archive", dir, "--out", &archive_text, "--json"],
    );
    assert_eq!(archived["format"], "widevideo-archive/1", "{archived}");
    assert_eq!(archived["revision"], rev_before, "{archived}");
    assert_eq!(archived["media"], 1, "{archived}");
    assert_eq!(archived["missing_media"], serde_json::json!([]), "{archived}");
    assert!(archived["bytes"].as_u64().unwrap() > 0, "{archived}");
    assert!(archive.is_file());

    // Human-readable output works too, and a bad input fails cleanly.
    let text = Command::new(&exe)
        .args(["session", "archive", dir, "--out", &archive_text])
        .output()
        .expect("run archive text");
    assert!(
        text.status.success(),
        "{}",
        String::from_utf8_lossy(&text.stderr)
    );
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("archived"),
        "{}",
        String::from_utf8_lossy(&text.stdout)
    );
    let (_, err) = run_fail(&exe, &["session", "archive", dir]);
    assert!(!err.is_empty());

    // The original media (and even its folder) can disappear; the archive
    // carries its own copy.
    fs::remove_dir_all(&media_src).unwrap();

    let restored_dir = root.join("restored");
    let restored_text = restored_dir.display().to_string();
    let restored = run_json(
        &exe,
        &[
            "session",
            "restore-archive",
            &archive_text,
            "--out",
            &restored_text,
            "--json",
        ],
    );
    assert_eq!(restored["session"], restored_text, "{restored}");
    assert_eq!(restored["revision"], rev_before, "{restored}");
    assert_eq!(restored["media"], 1, "{restored}");
    assert_eq!(restored["status"]["revision"], rev_before, "{restored}");
    assert!(
        restored_dir.join("media").join("blue clip.mp4").is_file()
            || restored_dir.join("media").join("blue_clip.mp4").is_file(),
        "bundled media missing in {}",
        restored_dir.display()
    );
    assert_eq!(
        source_resource(&restored["status"], "s-blue"),
        "media/blue_clip.mp4"
    );

    // The restored session is a real, independently editable session.
    let status = run_json(&exe, &["session", "status", &restored_text, "--json"]);
    assert_eq!(status["revision"], rev_before, "{status}");
    assert_eq!(source_resource(&status, "s-blue"), "media/blue_clip.mp4");
    let clips_before = v1_clip_count(&status);
    run_json(
        &exe,
        &[
            "edit", &restored_text, "--json", "add-clip", "--track", "v1", "--id",
            "c-restored", "--source", "s-blue", "--start", "1400", "--duration", "5",
        ],
    );
    let edited = run_json(&exe, &["session", "status", &restored_text, "--json"]);
    assert_eq!(edited["revision"], rev_before + 1, "{edited}");
    assert_eq!(v1_clip_count(&edited), clips_before + 1);

    // Re-archiving the restored session stays portable with no missing media.
    let second = root.join("second.widearchive");
    let second_text = second.display().to_string();
    let rearchived = run_json(
        &exe,
        &[
            "session",
            "archive",
            &restored_text,
            "--out",
            &second_text,
            "--json",
        ],
    );
    assert_eq!(rearchived["media"], 1, "{rearchived}");
    assert_eq!(rearchived["missing_media"], serde_json::json!([]), "{rearchived}");

    // Restoring into a non-empty destination is refused and leaves it intact.
    let (_, err) = run_fail(
        &exe,
        &[
            "session",
            "restore-archive",
            &archive_text,
            "--out",
            &restored_text,
        ],
    );
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(
        run_json(&exe, &["session", "status", &restored_text, "--json"])["revision"],
        rev_before + 1
    );

    // A missing source is reported on archive (and does not fail the archive).
    let gone = root.join("gone").join("lost.mp4").display().to_string();
    run_json(
        &exe,
        &[
            "edit", &restored_text, "--json", "add-source", "--id", "s-missing", "--resource",
            &gone, "--length", "5",
        ],
    );
    let third = root.join("third.widearchive");
    let third_text = third.display().to_string();
    let with_missing = run_json(
        &exe,
        &[
            "session",
            "archive",
            &restored_text,
            "--out",
            &third_text,
            "--json",
        ],
    );
    assert_eq!(
        with_missing["missing_media"],
        serde_json::json!([gone]),
        "{with_missing}"
    );
    let text = Command::new(&exe)
        .args(["session", "restore-archive", &third_text, "--out"])
        .arg(root.join("restored-missing"))
        .output()
        .expect("run restore-archive text");
    assert!(
        text.status.success(),
        "{}",
        String::from_utf8_lossy(&text.stderr)
    );
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("missing media"),
        "{}",
        String::from_utf8_lossy(&text.stdout)
    );

    let _ = fs::remove_dir_all(&root);
}
