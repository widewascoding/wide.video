//! Slice 9 end-to-end test: native title clips through the real `widevideo`
//! binary. Adds a title on V2 at the playhead via `edit add-title`, checks the
//! bin source and clip, edits text/size/colour with `edit update-title`,
//! undoes/redoes, verifies a locked track refuses add and edit, and saves the
//! project so the embedded `kdenlivetitle` producer can be re-imported in a
//! fresh session with its Unicode text, size and colour intact.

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

fn run_fail(exe: &Path, args: &[&str]) -> String {
    let output = Command::new(exe).args(args).output().expect("run widevideo");
    assert!(
        !output.status.success(),
        "widevideo {args:?} unexpectedly succeeded:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn source_by_id<'a>(status: &'a Value, id: &str) -> &'a Value {
    status["sources"]
        .as_array()
        .expect("sources array")
        .iter()
        .find(|s| s["id"] == id)
        .unwrap_or_else(|| panic!("source {id} missing: {status}"))
}

fn v2_clips(status: &Value) -> Vec<Value> {
    status["tracks"]
        .as_array()
        .expect("tracks array")
        .iter()
        .find(|t| t["id"] == "v2")
        .and_then(|t| t["clips"].as_array())
        .cloned()
        .unwrap_or_default()
}

#[test]
fn cli_adds_edits_and_saves_a_native_title() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-title-cli-{}-{n}",
        std::process::id()
    ));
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

    // Add a title at frame 0 on the empty V2 track: one journal entry carries
    // the bin source (empty resource, embedded title data) and the clip.
    let added = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "add-title",
            "--id",
            "title-1",
            "--track",
            "v2",
            "--frame",
            "0",
            "--text",
            "Héllo Ω 世界",
            "--size",
            "72",
            "--color",
            "#FFDC28",
            "--duration",
            "50",
        ],
    );
    assert_eq!(added["entry"]["applied_revision"], 1, "{added}");
    assert_eq!(added["entry"]["inverse_ops"][0]["op"], "remove_clip");
    assert_eq!(added["entry"]["inverse_ops"][1]["op"], "remove_source");

    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let source = source_by_id(&status, "title-1");
    assert_eq!(source["service"], "kdenlivetitle");
    assert_eq!(source["resource"], "");
    assert_eq!(source["length"], 50);
    assert_eq!(source["title"]["text"], "Héllo Ω 世界");
    assert_eq!(source["title"]["font_size"], 72);
    // The colour is canonicalised to lowercase by the core model.
    assert_eq!(source["title"]["color"], "#ffdc28");
    let clips = v2_clips(&status);
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0]["id"], "title-1-clip");
    assert_eq!(clips[0]["source_id"], "title-1");
    assert_eq!(clips[0]["start"], 0);
    assert_eq!(clips[0]["duration"], 50);

    // Invalid title fields are refused without mutating the project.
    let bad = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "add-title",
            "--id",
            "title-bad",
            "--track",
            "v2",
            "--frame",
            "100",
            "--text",
            "   ",
            "--size",
            "48",
            "--color",
            "#ffffff",
            "--duration",
            "25",
        ],
    );
    assert!(bad.contains("title text must not be empty"), "{bad}");
    let bad_color = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "add-title",
            "--id",
            "title-bad",
            "--track",
            "v2",
            "--frame",
            "100",
            "--text",
            "Bad colour",
            "--size",
            "48",
            "--color",
            "yellow",
            "--duration",
            "25",
        ],
    );
    assert!(bad_color.contains("#rrggbb"), "{bad_color}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(status["sources"].as_array().unwrap().iter().all(|s| s["id"] != "title-bad"));
    assert_eq!(v2_clips(&status).len(), 1);

    // Edit the title (omitted flags keep existing values): text, size, colour.
    let updated = run_json(
        &exe,
        &[
            "edit",
            &dir,
            "--json",
            "update-title",
            "--id",
            "title-1",
            "--text",
            "Nuevo título Ω",
            "--size",
            "96",
            "--color",
            "#00FF88",
        ],
    );
    assert_eq!(updated["entry"]["applied_revision"], 2, "{updated}");
    assert_eq!(updated["entry"]["inverse_ops"][0]["op"], "update_title");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let source = source_by_id(&status, "title-1");
    assert_eq!(source["title"]["text"], "Nuevo título Ω");
    assert_eq!(source["title"]["font_size"], 96);
    assert_eq!(source["title"]["color"], "#00ff88");
    // Editing only the size keeps the text and colour.
    let resized = run_json(
        &exe,
        &["edit", &dir, "--json", "update-title", "--id", "title-1", "--size", "64"],
    );
    assert_eq!(resized["entry"]["applied_revision"], 3, "{resized}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let source = source_by_id(&status, "title-1");
    assert_eq!(source["title"]["text"], "Nuevo título Ω");
    assert_eq!(source["title"]["font_size"], 64);
    assert_eq!(source["title"]["color"], "#00ff88");

    // Updating a non-title source is refused.
    let not_title = run_fail(
        &exe,
        &["edit", &dir, "update-title", "--id", "s2", "--text", "Nope"],
    );
    assert!(not_title.contains("not a title"), "{not_title}");

    // Undo twice returns the original title; redo restores the edits.
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(source_by_id(&status, "title-1")["title"]["font_size"], 96);
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let source = source_by_id(&status, "title-1");
    assert_eq!(source["title"]["text"], "Héllo Ω 世界");
    assert_eq!(source["title"]["font_size"], 72);
    assert_eq!(source["title"]["color"], "#ffdc28");
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    run_json(&exe, &["edit", &dir, "--json", "redo"]);

    // Locked tracks refuse both editing the placed title and adding a new one.
    run_json(&exe, &["edit", &dir, "--json", "set-track-state", "--track", "v2", "--locked"]);
    let locked_edit = run_fail(
        &exe,
        &["edit", &dir, "update-title", "--id", "title-1", "--text", "Blocked"],
    );
    assert!(locked_edit.contains("locked"), "{locked_edit}");
    let locked_add = run_fail(
        &exe,
        &[
            "edit",
            &dir,
            "add-title",
            "--id",
            "title-2",
            "--track",
            "v2",
            "--frame",
            "100",
            "--text",
            "Blocked",
            "--size",
            "48",
            "--color",
            "#ffffff",
            "--duration",
            "25",
        ],
    );
    assert!(locked_add.contains("locked"), "{locked_add}");
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(source_by_id(&status, "title-1")["title"]["text"], "Nuevo título Ω");
    assert!(status["sources"].as_array().unwrap().iter().all(|s| s["id"] != "title-2"));
    assert_eq!(v2_clips(&status).len(), 1);
    run_json(&exe, &["edit", &dir, "--json", "set-track-state", "--track", "v2", "--locked=false"]);

    // Save: the materialised XML holds a kdenlivetitle producer with empty
    // resource and the title document embedded in xmldata.
    let out = root.join("saved-titles.kdenlive");
    let saved = Command::new(&exe)
        .args(["session", "save", &dir, "--out"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stderr)
    );
    let xml = std::fs::read_to_string(&out).unwrap();
    assert!(xml.contains("<property name=\"mlt_service\">kdenlivetitle</property>"));
    assert!(xml.contains("<property name=\"resource\"/>"));
    assert!(xml.contains("<property name=\"kdenlive:clip_type\">2</property>"));
    assert!(xml.contains("<property name=\"xmldata\">"));
    assert!(xml.contains("Nuevo título Ω"));
    assert!(xml.contains("font-pixel-size=\"64\""));
    assert!(xml.contains("font-color=\"0,255,136,255\""));

    // Reopen the saved project in a fresh session: the title source (empty
    // resource, embedded title data) and its clip link come back intact.
    let reopened = root.join("reopened");
    let init = Command::new(&exe)
        .args(["session", "init"])
        .arg(&out)
        .arg(&reopened)
        .status()
        .expect("run session init on saved project");
    assert!(init.success());
    let reopened_dir = reopened.to_str().unwrap().to_string();
    let status = run_json(&exe, &["session", "status", &reopened_dir, "--json"]);
    let source = source_by_id(&status, "title-1");
    assert_eq!(source["service"], "kdenlivetitle");
    assert_eq!(source["resource"], "");
    assert_eq!(source["title"]["text"], "Nuevo título Ω");
    assert_eq!(source["title"]["font_size"], 64);
    assert_eq!(source["title"]["color"], "#00ff88");
    let clips = v2_clips(&status);
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0]["id"], "title-1-clip");
    assert_eq!(clips[0]["source_id"], "title-1");
    assert_eq!(clips[0]["start"], 0);
    assert_eq!(clips[0]["duration"], 50);

    let _ = std::fs::remove_dir_all(&root);
}
