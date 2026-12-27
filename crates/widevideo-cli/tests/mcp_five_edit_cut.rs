//! M1 exit-gate test: an MCP client drives the real `widevideo mcp` process over
//! stdio to make a five-edit cut on `av.kdenlive`, renders 25 frames through
//! Kdenlive's melt, and undoes the whole batch.
//!
//! The render half needs a melt binary (installed Kdenlive, `WIDEVIDEO_MELT`, or a
//! `melt.exe` next to `widevideo.exe`). When none is available the test prints a
//! skip note and passes, so the suite still runs on machines without Kdenlive.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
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

fn fresh_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "widevideo-mcp-e2e-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn melt_available(widevideo_exe: &Path) -> bool {
    if let Ok(value) = std::env::var("WIDEVIDEO_MELT") {
        if !value.trim().is_empty() && Path::new(&value).exists() {
            return true;
        }
    }
    if Path::new(r"C:\Program Files\Kdenlive\bin\melt.exe").exists() {
        return true;
    }
    widevideo_exe
        .parent()
        .map(|dir| dir.join("melt.exe").exists())
        .unwrap_or(false)
}

struct McpClient {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpClient {
    fn spawn(widevideo_exe: &Path, session_dir: &Path) -> Self {
        let mut child = Command::new(widevideo_exe)
            .arg("mcp")
            .arg(session_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("failed to spawn widevideo mcp");
        let stdin = child.stdin.take().expect("mcp stdin");
        let stdout = BufReader::new(child.stdout.take().expect("mcp stdout"));
        Self {
            child,
            stdin: Some(stdin),
            stdout,
            next_id: 1,
        }
    }

    fn send_notification(&mut self, method: &str) {
        let message = json!({ "jsonrpc": "2.0", "method": method });
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();

        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("read mcp stdout");
        assert!(read > 0, "widevideo mcp closed stdout before replying to {method} #{id}");
        let response: Value = serde_json::from_str(line.trim())
            .unwrap_or_else(|err| panic!("non-JSON line on stdout ({err}): {line:?}"));
        assert_eq!(response["jsonrpc"], "2.0", "bad envelope: {response}");
        assert_eq!(response["id"], id, "mismatched response id: {response}");
        response
    }

    /// Call an MCP tool and unwrap the tool envelope, asserting success.
    fn tool_ok(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({ "name": name, "arguments": arguments }));
        assert!(response.get("error").is_none(), "{name} protocol error: {response}");
        let result = &response["result"];
        assert_eq!(result["isError"], false, "{name} tool error: {result}");
        assert_eq!(result["structuredContent"].is_object(), true, "{name}: {result}");
        // Keep the text content consistent with structuredContent.
        let text = result["content"][0]["text"].as_str().expect("content text");
        let parsed: Value = serde_json::from_str(text).expect("content text is JSON");
        assert_eq!(&parsed, &result["structuredContent"]);
        result["structuredContent"].clone()
    }

    fn close(mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for widevideo mcp");
        status
    }
}

fn track_clip_counts(status: &Value) -> Vec<(String, usize)> {
    status["tracks"]
        .as_array()
        .expect("tracks array")
        .iter()
        .map(|track| {
            (
                track["id"].as_str().unwrap().to_string(),
                track["clips"].as_array().unwrap().len(),
            )
        })
        .collect()
}

#[test]
fn mcp_agent_makes_five_edit_cut_renders_and_undoes() {
    let widevideo_exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let dir = fresh_dir("cut");
    let session_dir = dir.join("session");
    let status = Command::new(&widevideo_exe)
        .arg("session")
        .arg("init")
        .arg(fixture("av.kdenlive"))
        .arg(&session_dir)
        .stdout(Stdio::null())
        .status()
        .expect("run widevideo session init");
    assert!(status.success(), "session init failed");

    let mut mcp = McpClient::spawn(&widevideo_exe, &session_dir);

    // Handshake + tool discovery.
    let init = mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "five-edit-cut-test", "version": "0" }
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "wide.video");
    mcp.send_notification("notifications/initialized");
    let list = mcp.request("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for expected in [
        "project_inspect",
        "timeline_inspect",
        "edit_propose",
        "edit_apply",
        "edit_undo",
        "render_start",
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}: {names:?}");
    }

    // Inspect before editing.
    let before = mcp.tool_ok("project_inspect", json!({}));
    assert_eq!(before["revision"], 0);
    assert_eq!(before["duration_frames"], 500);
    assert_eq!(
        track_clip_counts(&before),
        vec![
            ("a1".to_string(), 0),
            ("a2".to_string(), 1),
            ("v1".to_string(), 1),
            ("v2".to_string(), 0),
        ]
    );
    assert_eq!(before["sources"][0]["id"], "s2");
    // An agent picks the video clip from the timeline query, not a hard-coded assumption.
    let v1_clip = before["tracks"][2]["clips"][0]["id"].as_str().unwrap().to_string();
    let a2_clip = before["tracks"][1]["clips"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(v1_clip, "c2-2");
    assert_eq!(a2_clip, "c2");

    // Five edits, each preceded by a dry run against the current revision.
    // The agent always proposes first and only commits when the proposal is valid.
    let mut revision: i64 = 0;
    let mut commit = |mcp: &mut McpClient, label: &str, operations: Value| -> Value {
        let tx = json!({
            "label": label,
            "actor": "agent:mcptest",
            "base_revision": revision,
            "operations": operations,
        });
        let proposal = mcp.tool_ok("edit_propose", json!({ "transaction": tx }));
        assert_eq!(proposal["valid"], true, "proposal for {label} invalid: {proposal}");
        assert!(!proposal["inverse_ops"].as_array().unwrap().is_empty());
        let applied = mcp.tool_ok("edit_apply", json!({ "transaction": tx }));
        assert_eq!(applied["entry"]["kind"], "apply");
        assert_eq!(applied["entry"]["label"], label);
        assert_eq!(applied["entry"]["actor"], "agent:mcptest");
        assert_eq!(applied["entry"]["base_revision"], revision);
        assert_eq!(applied["entry"]["applied_revision"], revision + 1);
        revision += 1;
        assert_eq!(applied["undo_depth"], revision);
        assert_eq!(applied["redo_depth"], 0);
        applied
    };

    // Edit 1: split the video clip at frame 100.
    commit(
        &mut mcp,
        "cut 1: split video at 100",
        json!([{ "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }]),
    );
    // Edit 2: split the left half again at frame 50.
    commit(
        &mut mcp,
        "cut 2: split left half at 50",
        json!([{ "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 50, "new_clip_id": "mid" }]),
    );
    // Edit 3: trim the audio clip to frames 5..25 using source frames from 10.
    commit(
        &mut mcp,
        "cut 3: trim audio",
        json!([{ "op": "trim_clip", "track_id": "a2", "clip_id": "c2", "start": 5, "duration": 20, "source_in": 10 }]),
    );
    // Edit 4: move the 400-frame right half to V2 at the start.
    commit(
        &mut mcp,
        "cut 4: move right half to V2",
        json!([{ "op": "move_clip", "from_track": "v1", "clip_id": "right", "to_track": "v2", "start": 0 }]),
    );
    // Edit 5: add a short audio clip on A1 from bin source s2.
    commit(
        &mut mcp,
        "cut 5: add intro tone on A1",
        json!([{ "op": "add_clip", "track_id": "a1", "clip": {
            "id": "intro-tone", "source_id": "s2", "resource": null,
            "start": 0, "duration": 25, "source_in": 0, "speed": 1.0,
            "effects": [], "label": null, "color": null
        }}]),
    );

    // Timeline now has the five-edit cut: 5 clips across the four tracks.
    let cut = mcp.tool_ok("timeline_inspect", json!({}));
    assert_eq!(cut["revision"], 5);
    assert_eq!(cut["undo_depth"], 5);
    assert_eq!(
        track_clip_counts(&cut),
        vec![
            ("a1".to_string(), 1),
            ("a2".to_string(), 1),
            ("v1".to_string(), 2),
            ("v2".to_string(), 1),
        ]
    );
    // Length: v2 holds the 400-frame right half starting at 0.
    assert_eq!(cut["duration_frames"], 400);
    let v1_clips = cut["tracks"][2]["clips"].as_array().unwrap();
    assert_eq!(v1_clips[0]["id"], "c2-2");
    assert_eq!(v1_clips[0]["duration"], 50);
    assert_eq!(v1_clips[1]["id"], "mid");
    assert_eq!(v1_clips[1]["start"], 50);
    assert_eq!(v1_clips[1]["duration"], 50);
    let v2_clips = cut["tracks"][3]["clips"].as_array().unwrap();
    assert_eq!(v2_clips[0]["id"], "right");
    assert_eq!(v2_clips[0]["start"], 0);
    assert_eq!(v2_clips[0]["duration"], 400);
    let a2_clip_obj = &cut["tracks"][1]["clips"][0];
    assert_eq!(a2_clip_obj["start"], 5);
    assert_eq!(a2_clip_obj["duration"], 20);
    assert_eq!(a2_clip_obj["source_in"], 10);
    let a1_clip_obj = &cut["tracks"][0]["clips"][0];
    assert_eq!(a1_clip_obj["id"], "intro-tone");
    assert_eq!(a1_clip_obj["duration"], 25);

    // A stale retry of the last transaction is rejected and changes nothing.
    let stale = mcp.request(
        "tools/call",
        json!({
            "name": "edit_apply",
            "arguments": { "transaction": {
                "label": "stale retry", "actor": "agent:mcptest", "base_revision": 4,
                "operations": [{ "op": "set_zone", "zone": { "start": 0, "duration": 10 } }]
            }}
        }),
    );
    assert_eq!(stale["result"]["isError"], true);
    assert!(stale["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("revision conflict"));
    let still_cut = mcp.tool_ok("timeline_inspect", json!({}));
    assert_eq!(still_cut["revision"], 5);

    // Render the cut (or skip cleanly when no melt is installed).
    if !melt_available(&widevideo_exe) {
        eprintln!("skipping render half of mcp_five_edit_cut: no melt binary found");
    } else {
        let out = session_dir.join("cut-render.mp4");
        let render = mcp.tool_ok(
            "render_start",
            json!({
                "out": out.display().to_string(),
                "start": 0, "frames": 25, "preset": "ultrafast", "crf": 28
            }),
        );
        assert_eq!(render["frames"], 25);
        assert_eq!(render["start"], 0);
        assert_eq!(render["end_inclusive"], 24);
        assert!(render["output_bytes"].as_u64().unwrap() > 0);
        let video = &render["profile_summary"]["video"];
        assert_eq!(video["codec"], "h264");
        assert_eq!(video["width"], 1920);
        assert_eq!(video["height"], 1080);
        assert_eq!(video["nb_frames"], 25);
        assert_eq!(render["profile_summary"]["audio"]["codec"], "aac");
        let bytes = std::fs::metadata(&out).expect("render output exists").len();
        assert_eq!(bytes, render["output_bytes"].as_u64().unwrap());
        // Rendering never alters the project or the journal.
        assert_eq!(mcp.tool_ok("timeline_inspect", json!({}))["revision"], 5);
    }

    // Undo the whole batch, one step at a time.
    for step in 0..5i64 {
        let undone = mcp.tool_ok("edit_undo", json!({ "actor": "human:reviewer" }));
        assert_eq!(undone["entry"]["kind"], "undo");
        assert_eq!(undone["entry"]["applied_revision"], 6 + step);
        assert_eq!(undone["undo_depth"], 4 - step);
        assert_eq!(undone["redo_depth"], step + 1);
    }
    // Nothing left to undo once the batch is unwound.
    let extra = mcp.request("tools/call", json!({ "name": "edit_undo", "arguments": {} }));
    assert_eq!(extra["result"]["isError"], true);
    assert!(extra["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("nothing to undo"));

    let restored = mcp.tool_ok("timeline_inspect", json!({}));
    assert_eq!(restored["revision"], 10);
    assert_eq!(restored["undo_depth"], 0);
    assert_eq!(restored["redo_depth"], 5);
    assert_eq!(restored["duration_frames"], 500);
    assert_eq!(track_clip_counts(&restored), track_clip_counts(&before));
    let v1_restored = &restored["tracks"][2]["clips"][0];
    assert_eq!(v1_restored["id"], "c2-2");
    assert_eq!(v1_restored["start"], 0);
    assert_eq!(v1_restored["duration"], 500);
    let a2_restored = &restored["tracks"][1]["clips"][0];
    assert_eq!(a2_restored["id"], "c2");
    assert_eq!(a2_restored["start"], 0);
    assert_eq!(a2_restored["duration"], 500);
    assert_eq!(a2_restored["source_in"], 0);

    // The working .kdenlive reflects the restored state, not the undone cut.
    let working = std::fs::read_to_string(session_dir.join("working.kdenlive"))
        .expect("working.kdenlive exists");
    assert!(!working.contains("intro-tone"), "undone clip leaked into working.kdenlive");
    let journal = std::fs::read_to_string(session_dir.join("journal.jsonl")).expect("journal exists");
    assert_eq!(journal.lines().count(), 10, "journal must hold 5 edits + 5 undos");

    let exit = mcp.close();
    assert!(exit.success(), "widevideo mcp exited with {exit}");
    let _ = std::fs::remove_dir_all(&dir);
}
