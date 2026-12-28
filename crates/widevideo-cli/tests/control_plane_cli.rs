//! End-to-end test: drives the real `widevideo` binary through the control
//! plane — journaled edits, the event log, scoped tokens, draft renders and
//! contact sheets.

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

fn fresh_session(tag: &str) -> (PathBuf, PathBuf) {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-control-e2e-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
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

fn melt_available(exe: &Path) -> bool {
    if let Ok(value) = std::env::var("WIDEVIDEO_MELT") {
        if !value.trim().is_empty() && Path::new(&value).exists() {
            return true;
        }
    }
    if Path::new(r"C:\Program Files\Kdenlive\bin\melt.exe").exists() {
        return true;
    }
    exe.parent()
        .map(|dir| dir.join("melt.exe").exists())
        .unwrap_or(false)
}

#[test]
fn cli_edits_events_and_tokens() {
    let (exe, session) = fresh_session("mode");
    let dir = session.to_str().unwrap();

    let status = run_json(&exe, &["rpc", dir, "session.context"]);
    assert_eq!(status["result"]["actor"], "owner");
    assert_eq!(status["result"]["project_lock"]["enforced"], true);
    assert_eq!(status["result"]["project_lock"]["held"], false);

    // Edits commit directly and are journaled with a transaction id.
    let committed = run_json(&exe, &["edit", dir, "--actor", "cli-user", "--json", "split", "--track", "v1", "--clip", "c2-2", "--at", "100", "--new-id", "right"]);
    assert_eq!(committed["entry"]["transaction_id"], "tx-000001");
    assert_eq!(committed["entry"]["applied_revision"], 1);

    let removed = run_json(&exe, &["edit", dir, "--actor", "cli-user", "--json", "remove-clip", "--track", "v1", "--clip", "right", "--label", "drop right half"]);
    assert_eq!(removed["entry"]["transaction_id"], "tx-000002");
    assert_eq!(removed["entry"]["applied_revision"], 2);

    let history = run_json(&exe, &["session", "history", dir, "--json"]);
    assert_eq!(history.as_array().unwrap().len(), 2);

    // Events support cursor polling and kind filtering.
    let all = run_json(&exe, &["session", "events", dir, "--json"]);
    let kinds: Vec<&str> = all["events"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"project.changed"), "missing project.changed: {kinds:?}");
    let first_two = run_json(&exe, &["session", "events", dir, "--since", "0", "--limit", "2", "--json"]);
    assert_eq!(first_two["events"].as_array().unwrap().len(), 2);
    let cursor = first_two["next_since"].as_u64().unwrap();
    let rest = run_json(&exe, &["session", "events", dir, "--since", &cursor.to_string(), "--json"]);
    assert!(rest["events"].as_array().unwrap().iter().all(|e| e["seq"].as_u64().unwrap() > cursor));
    let only_changes = run_json(&exe, &["session", "events", dir, "--kind", "project.changed", "--json"]);
    assert!(only_changes["events"].as_array().unwrap().iter().all(|e| e["kind"] == "project.changed"));
    assert_eq!(only_changes["events"].as_array().unwrap().len(), 2);

    // Scoped tokens: created, listed without secrets, revoked.
    let token = run_json(&exe, &["session", "token-create", dir, "--actor", "viewer", "--scopes", "observe,edit", "--json"]);
    assert_eq!(token["id"], "tok-0001");
    assert_eq!(token["scopes"], json!(["observe", "edit"]));
    assert_eq!(token["token"].as_str().unwrap().len(), 64);
    let tokens = run_json(&exe, &["session", "tokens", dir, "--json"]);
    assert_eq!(tokens["tokens"].as_array().unwrap().len(), 1);
    assert!(tokens["tokens"][0].get("token").is_none());
    let revoked = run_json(&exe, &["session", "token-revoke", dir, "tok-0001", "--json"]);
    assert_eq!(revoked["revoked"]["id"], "tok-0001");

    let _ = std::fs::remove_dir_all(session.parent().unwrap());
}

#[test]
fn cli_propose_returns_diff_and_rpc_renders_draft_and_contact_sheet() {
    let (exe, session) = fresh_session("media");
    let dir = session.to_str().unwrap();

    let proposal = run_json(&exe, &["rpc", dir, "edit.propose", "--params", &json!({
        "transaction": {
            "label": "split at 100", "actor": "cli-test", "base_revision": 0,
            "operations": [{ "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }]
        }
    }).to_string()]);
    assert_eq!(proposal["result"]["valid"], true);
    let diff = &proposal["result"]["diff"];
    assert_eq!(diff["tracks"][0]["track_id"], "v1");
    assert_eq!(diff["tracks"][0]["clips_added"], json!(["right"]));
    assert_eq!(diff["tracks"][0]["clips_changed"][0]["clip_id"], "c2-2");
    assert!(diff["affected_ranges"].as_array().unwrap().len() >= 1);
    assert!(diff["warnings"].as_array().unwrap().is_empty());

    if !melt_available(&exe) {
        eprintln!("skipping render half of control_plane_cli: no melt binary found");
        let _ = std::fs::remove_dir_all(session.parent().unwrap());
        return;
    }

    let draft = run_json(&exe, &["rpc", dir, "render.draft", "--params", &json!({
        "out": "drafts/e2e.mp4", "start": 0, "frames": 4, "width": 320
    }).to_string()]);
    let result = &draft["result"];
    assert_eq!(result["status"], "completed");
    assert_eq!(result["draft"], true);
    assert_eq!(result["width"], 320);
    assert_eq!(result["height"], 180);
    assert_eq!(result["frames"], 4);
    assert_eq!(result["profile_summary"]["video"]["width"], 320);
    assert_eq!(result["profile_summary"]["video"]["height"], 180);
    assert_eq!(result["profile_summary"]["video"]["nb_frames"], 4);
    assert!(Path::new(result["output"].as_str().unwrap()).exists());

    let sheet = run_json(&exe, &["rpc", dir, "preview.contact_sheet", "--params", &json!({
        "frames": [0, 12, 24], "columns": 2, "tile_width": 160, "out": "sheets/e2e.png"
    }).to_string()]);
    let sheet = &sheet["result"];
    assert_eq!(sheet["frames"], json!([0, 12, 24]));
    assert_eq!(sheet["columns"], 2);
    assert_eq!(sheet["rows"], 2);
    assert_eq!(sheet["sheet_width"], 320);
    assert_eq!(sheet["sheet_height"], 180);
    assert!(Path::new(sheet["output"].as_str().unwrap()).exists());

    // Rendering events recorded; project revision unchanged.
    let events = run_json(&exe, &["session", "events", dir, "--kind", "render.finished", "--json"]);
    assert_eq!(events["events"].as_array().unwrap().len(), 1);
    let sheets = run_json(&exe, &["session", "events", dir, "--kind", "render.contact_sheet", "--json"]);
    assert_eq!(sheets["events"].as_array().unwrap().len(), 1);
    assert_eq!(sheets["events"][0]["data"]["sheet_width"], 320);

    let _ = std::fs::remove_dir_all(session.parent().unwrap());
}
