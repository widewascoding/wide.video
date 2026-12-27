//! Slice 6 end-to-end test: durability of real `widevideo` sessions driven
//! through the CLI, including a second OS process for the session lock.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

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
        "widevideo-durability-e2e-{tag}-{}-{n}",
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

fn wait_for_file(path: &Path, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what} at {}", path.display());
}

#[test]
fn session_lock_is_enforced_across_processes_and_recovers_after_kill() {
    let (exe, session) = fresh_session("lock");
    let dir = session.to_str().unwrap();

    // Before any server: lock is enforced but not held.
    let lock = run_json(&exe, &["session", "lock", dir, "--json"]);
    assert_eq!(lock["enforced"], true, "{lock}");
    assert_eq!(lock["held"], false, "{lock}");
    assert_eq!(lock["stale"], false, "{lock}");

    // Start a real `widevideo serve` child process.
    let discovery = session.join("server.json");
    let mut server = Command::new(&exe)
        .args(["serve", dir, "--port", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn widevideo serve");
    wait_for_file(&discovery, "server.json");

    // The lock is held by the child's pid with the server role, visible both
    // through `session lock` and through `session.context`'s project_lock.
    let lock = run_json(&exe, &["session", "lock", dir, "--json"]);
    assert_eq!(lock["held"], true, "{lock}");
    assert_eq!(lock["role"], "server", "{lock}");
    assert_eq!(lock["pid"], server.id(), "{lock}");
    let context = run_json(&exe, &["rpc", dir, "session.context"]);
    assert_eq!(context["result"]["project_lock"]["enforced"], true);
    assert_eq!(context["result"]["project_lock"]["held"], true);
    assert_eq!(context["result"]["project_lock"]["pid"], server.id());

    // Another process cannot start a second server for the same session.
    let (_, stderr) = run_fail(&exe, &["serve", dir, "--port", "0"]);
    assert!(stderr.contains("locked by"), "{stderr}");
    assert!(stderr.contains("server"), "{stderr}");

    // Nor can another process write an edit while the server is the authority.
    let (_, stderr) = run_fail(
        &exe,
        &[
            "edit", dir, "--json", "split", "--track", "v1", "--clip", "c2-2", "--at", "100",
            "--new-id", "right",
        ],
    );
    assert!(stderr.contains("locked by"), "{stderr}");
    assert!(
        stderr.contains(&format!("pid {}", server.id())),
        "lock error should name the holder: {stderr}"
    );
    // Read-only inspection is still allowed.
    let status = run_json(&exe, &["session", "status", dir, "--json"]);
    assert_eq!(status["revision"], 0);

    // Requests through the running server (its own process) are re-entrant.
    let ipc = Command::new(&exe)
        .args(["ipc-call", dir, "session.context"])
        .output()
        .expect("run ipc-call");
    assert!(
        ipc.status.success(),
        "{}",
        String::from_utf8_lossy(&ipc.stderr)
    );
    let ipc_value: Value = serde_json::from_slice(&ipc.stdout).unwrap();
    assert_eq!(ipc_value["result"]["project_lock"]["held"], true);

    // Kill the server hard (no cleanup). The OS releases its lock; the lock
    // file and discovery file are left behind as stale but advisory only.
    let _ = server.kill();
    let _ = server.wait();
    let lock = run_json(&exe, &["session", "lock", dir, "--json"]);
    assert_eq!(lock["held"], false, "{lock}");
    assert_eq!(lock["stale"], true, "{lock}");
    assert_eq!(lock["pid"], server.id(), "{lock}");

    // A new process can take over the stale lock and edit normally.
    let committed = run_json(
        &exe,
        &[
            "edit", dir, "--json", "split", "--track", "v1", "--clip", "c2-2", "--at", "100",
            "--new-id", "right",
        ],
    );
    assert_eq!(committed["entry"]["applied_revision"], 1, "{committed}");
    let mut server2 = Command::new(&exe)
        .args(["serve", dir, "--port", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn second widevideo serve");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let lock = run_json(&exe, &["session", "lock", dir, "--json"]);
        if lock["held"] == true && lock["pid"] == server2.id() {
            break;
        }
        assert!(Instant::now() < deadline, "second server never took the lock: {lock}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = server2.kill();
    let _ = server2.wait();
    let _ = fs::remove_dir_all(session.parent().unwrap());
}

#[test]
fn cli_recovers_torn_journal_stale_working_copy_and_autosave() {
    let (exe, session) = fresh_session("recover");
    let dir = session.to_str().unwrap();

    // Revision 1, saved to an output file (first save has no backup).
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
    let first_bytes = fs::read(&out).unwrap();

    // Revision 2 and save again: the pre-save bytes rotate into backups/.
    run_json(
        &exe,
        &[
            "edit", dir, "--json", "split", "--track", "v1", "--clip", "right", "--at", "200",
            "--new-id", "tail",
        ],
    );
    let second_save = run_json(&exe, &["session", "save", dir, "--out", out_str, "--json"]);
    assert_eq!(second_save["revision"], 2, "{second_save}");
    let backup = second_save["backup"].as_str().expect("backup path").to_string();
    assert!(Path::new(&backup).exists(), "{backup}");
    assert!(backup.contains("backups"), "{backup}");
    assert_eq!(fs::read(&backup).unwrap(), first_bytes, "backup keeps pre-save bytes");

    // Simulate a crash mid-append: torn JSON line without a newline.
    let journal = session.join("journal.jsonl");
    let clean_journal = fs::read(&journal).unwrap();
    let torn = b"{\"seq\":3,\"kind\":\"apply\",\"label\":\"torn";
    let mut bytes = clean_journal.clone();
    bytes.extend_from_slice(torn);
    fs::write(&journal, &bytes).unwrap();

    // The session still reads (committed entries only)...
    let status = run_json(&exe, &["session", "status", dir, "--json"]);
    assert_eq!(status["revision"], 2);
    assert_eq!(status["journal_entries"], 2);

    // ...and `session recover` drops only the torn tail.
    let recovered = run_json(&exe, &["session", "recover", dir, "--json"]);
    assert_eq!(recovered["recovered"], true, "{recovered}");
    assert_eq!(recovered["torn_journal_bytes"], torn.len(), "{recovered}");
    assert_eq!(recovered["revision"], 2, "{recovered}");
    assert_eq!(recovered["working_rewritten"], false, "{recovered}");
    assert_eq!(fs::read(&journal).unwrap(), clean_journal);

    // Editing continues with the next sequence number.
    let third = run_json(
        &exe,
        &[
            "edit", dir, "--json", "split", "--track", "v1", "--clip", "tail", "--at", "300",
            "--new-id", "end",
        ],
    );
    assert_eq!(third["entry"]["seq"], 3, "{third}");
    assert_eq!(third["entry"]["applied_revision"], 3);

    // Autosave writes once per revision...
    let auto1 = run_json(&exe, &["session", "autosave", dir, "--json"]);
    assert_eq!(auto1["written"], true, "{auto1}");
    assert_eq!(auto1["revision"], 3, "{auto1}");
    let auto2 = run_json(&exe, &["session", "autosave", dir, "--json"]);
    assert_eq!(auto2["written"], false, "{auto2}");
    assert_eq!(auto2["timestamp"], auto1["timestamp"]);

    // Simulate the crash aftermath: working copy gone, a temp file left over.
    fs::remove_file(session.join("working.kdenlive")).unwrap();
    fs::write(session.join("working.kdenlive.tmp-424242"), b"partial").unwrap();
    let recovered = run_json(&exe, &["session", "recover", dir, "--json"]);
    assert_eq!(recovered["recovered"], true, "{recovered}");
    assert_eq!(recovered["working_rewritten"], true, "{recovered}");
    assert_eq!(recovered["working_was_stale"], true, "{recovered}");
    assert_eq!(recovered["revision"], 3, "journal stays authoritative");
    assert_eq!(recovered["autosave_revision"], 3, "{recovered}");
    let archived = recovered["autosave_archived"].as_str().unwrap_or_default();
    assert!(archived.contains("autosave-rev-3"), "{recovered}");
    assert!(Path::new(archived).exists());
    assert!(!session.join("autosave.kdenlive").exists());
    assert!(!session.join("working.kdenlive.tmp-424242").exists());
    assert!(session.join("working.kdenlive").exists());

    // A second recovery is a no-op and says so.
    let clean = run_json(&exe, &["session", "recover", dir, "--json"]);
    assert_eq!(clean["recovered"], false, "{clean}");
    assert!(
        clean["detail"].as_str().unwrap().contains("already clean"),
        "{clean}"
    );

    // Genuine corruption (a terminated malformed line) is refused, not repaired.
    let mut corrupt = fs::read(&journal).unwrap();
    corrupt.extend_from_slice(b"definitely not json\n");
    fs::write(&journal, &corrupt).unwrap();
    let (_, stderr) = run_fail(&exe, &["session", "recover", dir, "--json"]);
    assert!(stderr.contains("cannot recover"), "{stderr}");
    assert!(stderr.contains("not a valid journal entry"), "{stderr}");

    let _ = fs::remove_dir_all(session.parent().unwrap());
}
