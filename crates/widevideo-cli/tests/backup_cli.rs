//! Main M6 end-to-end test: archived backups and recovered autosaves can be
//! listed from the CLI and reopened as a new session copy.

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

fn fresh_session(tag: &str) -> (PathBuf, PathBuf) {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-backup-e2e-{tag}-{}-{n}",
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
    (exe, session)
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

#[test]
fn cli_lists_and_reopens_archived_backups_and_recovered_autosaves() {
    let (exe, session) = fresh_session("m6");
    let dir = session.to_str().unwrap();
    let initial = run_json(&exe, &["session", "status", dir, "--json"]);
    let initial_v1_clips = v1_clip_count(&initial);

    // Archiving happens only after edits and saves, so nothing is listed yet.
    let empty_text = Command::new(&exe)
        .args(["session", "backups", dir])
        .output()
        .expect("run backups");
    assert!(empty_text.status.success());
    assert!(
        String::from_utf8_lossy(&empty_text.stdout).contains("no archived backups"),
        "{}",
        String::from_utf8_lossy(&empty_text.stdout)
    );

    // Revision 1, first save (no rotating backup yet).
    run_json(
        &exe,
        &[
            "edit", dir, "--json", "split", "--track", "v1", "--clip", "c2-2", "--at", "100",
            "--new-id", "right",
        ],
    );
    let out = session.parent().unwrap().join("cut.kdenlive");
    let out_str = out.to_str().unwrap();
    let first_save = run_json(&exe, &["session", "save", dir, "--out", out_str, "--json"]);
    assert!(first_save.get("backup").is_none(), "{first_save}");

    // Revision 2, save again: the rev 1 bytes rotate into backups/. A save
    // clears the autosave, so write a fresh autosave at revision 2 afterwards.
    run_json(
        &exe,
        &[
            "edit", dir, "--json", "split", "--track", "v1", "--clip", "right", "--at", "200",
            "--new-id", "tail",
        ],
    );
    let second_save = run_json(&exe, &["session", "save", dir, "--out", out_str, "--json"]);
    assert_eq!(second_save["revision"], 2, "{second_save}");
    let rotating = second_save["backup"].as_str().expect("backup path").to_string();
    let rotating_name = Path::new(&rotating)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(Path::new(&rotating).exists(), "{rotating}");
    let auto = run_json(&exe, &["session", "autosave", dir, "--json"]);
    assert_eq!(auto["written"], true, "{auto}");
    assert_eq!(auto["revision"], 2, "{auto}");

    // Crash aftermath: torn journal tail; recovery archives the leftover
    // autosave (revision 2) under backups/ while the journal stays at rev 2.
    let journal = session.join("journal.jsonl");
    let mut bytes = fs::read(&journal).unwrap();
    bytes.extend_from_slice(b"{\"seq\":3,\"kind\":\"apply\",\"label\":\"torn");
    fs::write(&journal, &bytes).unwrap();
    let recovered = run_json(&exe, &["session", "recover", dir, "--json"]);
    assert_eq!(recovered["recovered"], true, "{recovered}");
    assert_eq!(recovered["revision"], 2, "{recovered}");
    assert_eq!(recovered["autosave_revision"], 2, "{recovered}");
    let archived = recovered["autosave_archived"].as_str().unwrap().to_string();
    let archive_name = Path::new(&archived)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(archive_name.starts_with("autosave-rev-2"), "{archive_name}");

    // `session backups` lists both archived files (JSON and plain text).
    let listed = run_json(&exe, &["session", "backups", dir, "--json"]);
    let backups: Vec<String> = listed["backups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    assert!(backups.contains(&archive_name), "{backups:?}");
    assert!(backups.contains(&rotating_name), "{backups:?}");
    assert_eq!(backups, {
        let mut sorted = backups.clone();
        sorted.sort();
        sorted
    });
    let listed_text = Command::new(&exe)
        .args(["session", "backups", dir])
        .output()
        .expect("run backups");
    assert!(listed_text.status.success());
    let listed_text = String::from_utf8_lossy(&listed_text.stdout);
    assert!(listed_text.contains(&archive_name), "{listed_text}");
    assert!(listed_text.contains(&rotating_name), "{listed_text}");

    // Reopen the recovered autosave as a fresh session copy: an empty journal,
    // no undo history, and the project revision recorded in the backup.
    let restored_dir = session.parent().unwrap().join("restored-autosave");
    let restored_dir_str = restored_dir.to_str().unwrap();
    let restored = run_json(
        &exe,
        &[
            "session", "restore-backup", dir, "--name", &archive_name, "--out",
            restored_dir_str, "--json",
        ],
    );
    assert_eq!(restored["session"], restored_dir_str, "{restored}");
    assert_eq!(restored["name"], archive_name.as_str(), "{restored}");
    assert_eq!(restored["status"]["revision"], 2, "{restored}");
    assert_eq!(restored["status"]["journal_entries"], 0, "{restored}");
    assert_eq!(restored["status"]["undo_depth"], 0, "{restored}");
    assert_eq!(
        v1_clip_count(&restored["status"]),
        initial_v1_clips + 2,
        "archived autosave holds the rev 2 timeline: {restored}"
    );
    assert_eq!(restored["status"]["sources"], initial["sources"]);
    assert!(restored_dir.join("journal.jsonl").is_file());
    assert!(!restored_dir.join("backups").exists());

    // The copy is an ordinary, independently editable session: the original
    // stays at revision 2 and the copy continues to revision 3.
    let copy_status = run_json(&exe, &["session", "status", restored_dir_str, "--json"]);
    assert_eq!(copy_status["revision"], 2, "{copy_status}");
    let edited = run_json(
        &exe,
        &[
            "edit", restored_dir_str, "--json", "split", "--track", "v1", "--clip", "right",
            "--at", "150", "--new-id", "copy-right",
        ],
    );
    assert_eq!(edited["entry"]["applied_revision"], 3, "{edited}");
    let original_status = run_json(&exe, &["session", "status", dir, "--json"]);
    assert_eq!(original_status["revision"], 2, "{original_status}");
    assert_eq!(v1_clip_count(&original_status), initial_v1_clips + 2);

    // A rotating save backup reopens the same way (plain-text output too).
    let restored_rotating = session.parent().unwrap().join("restored-rotating");
    let restored_rotating_str = restored_rotating.to_str().unwrap();
    let plain = Command::new(&exe)
        .args([
            "session", "restore-backup", dir, "--name", &rotating_name, "--out",
            restored_rotating_str,
        ])
        .output()
        .expect("run restore-backup");
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    assert!(
        String::from_utf8_lossy(&plain.stdout).contains("reopened backup"),
        "{}",
        String::from_utf8_lossy(&plain.stdout)
    );
    let rotating_status = run_json(&exe, &["session", "status", restored_rotating_str, "--json"]);
    assert_eq!(rotating_status["revision"], 1, "{rotating_status}");
    assert_eq!(rotating_status["journal_entries"], 0, "{rotating_status}");
    assert_eq!(v1_clip_count(&rotating_status), initial_v1_clips + 1);

    // Traversal names and unknown files are refused without creating a copy.
    let rejected_dir = session.parent().unwrap().join("should-not-exist");
    let rejected_dir_str = rejected_dir.to_str().unwrap();
    let (_, stderr) = run_fail(
        &exe,
        &[
            "session", "restore-backup", dir, "--name", "../journal.jsonl", "--out",
            rejected_dir_str,
        ],
    );
    assert!(stderr.contains("invalid backup name"), "{stderr}");
    let (_, stderr) = run_fail(
        &exe,
        &[
            "session", "restore-backup", dir, "--name", "missing.kdenlive", "--out",
            rejected_dir_str,
        ],
    );
    assert!(stderr.contains("not found"), "{stderr}");
    assert!(!rejected_dir.exists());

    let _ = fs::remove_dir_all(session.parent().unwrap());
}
