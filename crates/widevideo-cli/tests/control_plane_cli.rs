//! Slice 3 end-to-end test: drives the real `widevideo` binary through the
//! control plane — AI actor classification, suggest-only approvals, provenance,
//! events, scoped tokens, draft renders and contact sheets.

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
fn cli_ai_edits_follow_mode_and_provenance() {
    let (exe, session) = fresh_session("mode");
    let dir = session.to_str().unwrap();

    // No mode flag -> status output (human-readable) is not JSON; use rpc for JSON.
    let status = run_json(&exe, &["rpc", dir, "session.context"]);
    assert_eq!(status["result"]["mode"], "co_edit");
    assert_eq!(status["result"]["origin"], "human");
    assert_eq!(status["result"]["project_lock"]["enforced"], true);
    assert_eq!(status["result"]["project_lock"]["held"], false);

    // co_edit: a non-destructive AI edit commits immediately with AI origin.
    let committed = run_json(&exe, &["edit", dir, "--actor", "agent:cli", "--json", "split", "--track", "v1", "--clip", "c2-2", "--at", "100", "--new-id", "right"]);
    assert_eq!(committed["entry"]["origin"], "ai");
    assert_eq!(committed["entry"]["transaction_id"], "tx-000001");
    assert_eq!(committed["entry"]["applied_revision"], 1);

    // Switch to suggest_only (as the owner).
    let mode = run_json(&exe, &["session", "mode", dir, "--set", "suggest-only", "--json"]);
    assert_eq!(mode["mode"], "suggest_only");
    assert_eq!(mode["previous"], "co_edit");

    // Now an AI edit is queued, not committed.
    let pending = run_json(&exe, &["edit", dir, "--actor", "agent:reviewer", "--json", "remove-clip", "--track", "v1", "--clip", "right", "--label", "drop right half"]);
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["id"], "apr-0001");
    assert!(pending["reason"].as_str().unwrap().contains("suggest-only"));
    assert_eq!(pending["requested_by"], "agent:reviewer");

    let pending_list = run_json(&exe, &["session", "approvals", dir, "--status", "pending", "--json"]);
    assert_eq!(pending_list["pending"], 1);
    assert_eq!(pending_list["approvals"][0]["id"], "apr-0001");

    // The journal is unchanged until a human approves.
    let history = run_json(&exe, &["session", "history", dir, "--json"]);
    assert_eq!(history.as_array().unwrap().len(), 1);

    let approved = run_json(&exe, &["session", "approve", dir, "apr-0001", "--actor", "owner", "--note", "ok", "--json"]);
    assert_eq!(approved["approval"]["status"], "committed");
    assert_eq!(approved["approval"]["decided_by"], "owner");
    assert_eq!(approved["approval"]["note"], "ok");
    assert_eq!(approved["commit"]["entry"]["origin"], "ai");
    assert_eq!(approved["commit"]["entry"]["approval_id"], "apr-0001");
    assert_eq!(approved["commit"]["entry"]["approved_by"], "owner");
    assert_eq!(approved["commit"]["entry"]["applied_revision"], 2);

    // Provenance filters by origin and approval.
    let provenance = run_json(&exe, &["session", "provenance", dir, "--origin", "ai", "--json"]);
    let entries = provenance.as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry["origin"] == "ai"));
    let by_approval = run_json(&exe, &["session", "provenance", dir, "--approval", "apr-0001", "--json"]);
    assert_eq!(by_approval.as_array().unwrap().len(), 1);
    assert_eq!(by_approval[0]["transaction_id"], "tx-000002");

    // Events cover the whole story and support cursor polling.
    let all = run_json(&exe, &["session", "events", dir, "--json"]);
    let kinds: Vec<&str> = all["events"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    for expected in ["project.changed", "session.mode_changed", "approval.requested", "approval.approved"] {
        assert!(kinds.contains(&expected), "missing {expected}: {kinds:?}");
    }
    let first_two = run_json(&exe, &["session", "events", dir, "--since", "0", "--limit", "2", "--json"]);
    assert_eq!(first_two["events"].as_array().unwrap().len(), 2);
    let cursor = first_two["next_since"].as_u64().unwrap();
    let rest = run_json(&exe, &["session", "events", dir, "--since", &cursor.to_string(), "--json"]);
    assert!(rest["events"].as_array().unwrap().iter().all(|e| e["seq"].as_u64().unwrap() > cursor));
    let only_changes = run_json(&exe, &["session", "events", dir, "--kind", "project.changed", "--json"]);
    assert!(only_changes["events"].as_array().unwrap().iter().all(|e| e["kind"] == "project.changed"));
    assert_eq!(only_changes["events"].as_array().unwrap().len(), 2);

    // Scoped tokens: created, listed without secrets, revoked.
    let token = run_json(&exe, &["session", "token-create", dir, "--actor", "agent:viewer", "--scopes", "observe,edit", "--json"]);
    assert_eq!(token["id"], "tok-0001");
    assert_eq!(token["origin"], "ai");
    assert_eq!(token["scopes"], json!(["observe", "edit"]));
    assert_eq!(token["token"].as_str().unwrap().len(), 64);
    let tokens = run_json(&exe, &["session", "tokens", dir, "--json"]);
    assert_eq!(tokens["tokens"].as_array().unwrap().len(), 1);
    assert!(tokens["tokens"][0].get("token").is_none());
    let revoked = run_json(&exe, &["session", "token-revoke", dir, "tok-0001", "--json"]);
    assert_eq!(revoked["revoked"]["id"], "tok-0001");

    // Autonomous mode lets a destructive AI edit commit directly.
    let autonomous = run_json(&exe, &["session", "mode", dir, "--set", "autonomous", "--json"]);
    assert_eq!(autonomous["mode"], "autonomous");
    let direct = run_json(&exe, &["edit", dir, "--actor", "agent:cli", "--json", "remove-clip", "--track", "v1", "--clip", "c2-2"]);
    assert_eq!(direct["entry"]["origin"], "ai");
    assert_eq!(direct["entry"]["applied_revision"], 3);

    let _ = std::fs::remove_dir_all(session.parent().unwrap());
}

#[test]
fn cli_propose_returns_diff_and_rpc_renders_draft_and_contact_sheet() {
    let (exe, session) = fresh_session("media");
    let dir = session.to_str().unwrap();

    let proposal = run_json(&exe, &["rpc", dir, "edit.propose", "--params", &json!({
        "transaction": {
            "label": "split at 100", "actor": "agent:cli", "base_revision": 0,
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
