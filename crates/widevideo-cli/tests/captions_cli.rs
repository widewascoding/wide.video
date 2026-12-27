//! Slice 9 end-to-end test: SRT captions through the real `widevideo` binary.
//! Writes an SRT file inside a fresh session, imports it as title clips with
//! `captions import`, checks the titles on V2, exports them again with
//! `captions export` and verifies the round-tripped SubRip text.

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
    run_json_in(exe, None, args)
}

fn run_json_in(exe: &Path, cwd: Option<&Path>, args: &[&str]) -> Value {
    let mut command = Command::new(exe);
    command.args(args);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = command.output().expect("run widevideo");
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
fn cli_imports_and_exports_srt_captions() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-captions-cli-{}-{n}",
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

    // The SRT lives in the caller's working directory, outside the session.
    let srt_path = root.join("input.srt");
    std::fs::write(
        &srt_path,
        "1\n00:00:00,000 --> 00:00:01,000\nFirst caption\n\n2\n00:00:02,000 --> 00:00:03,000\nSegunda línea\n",
    )
    .unwrap();

    // Relative paths on the command line resolve against the caller's cwd
    // (not the session directory): import `input.srt` from `root`.
    let imported = run_json_in(
        &exe,
        Some(&root),
        &[
            "captions",
            &dir,
            "--json",
            "import",
            "input.srt",
            "--size",
            "64",
            "--color",
            "#ffcc00",
        ],
    );
    assert_eq!(imported["status"], "committed", "{imported}");
    assert_eq!(imported["track_id"], "v2", "{imported}");
    assert_eq!(imported["cues"], 2, "{imported}");

    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let sources = status["sources"].as_array().expect("sources");
    let cap = sources
        .iter()
        .find(|s| s["id"] == "caption-1")
        .unwrap_or_else(|| panic!("caption-1 missing: {status}"));
    assert_eq!(cap["service"], "kdenlivetitle");
    assert_eq!(cap["title"]["text"], "First caption");
    assert_eq!(cap["title"]["font_size"], 64);
    assert_eq!(cap["title"]["color"], "#ffcc00");
    let v2 = status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "v2")
        .unwrap();
    let caption_clips: Vec<&Value> = v2["clips"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["id"].as_str().is_some_and(|id| id.starts_with("caption-clip-")))
        .collect();
    assert_eq!(caption_clips.len(), 2, "{v2}");
    assert_eq!(caption_clips[0]["start"], 0);
    assert_eq!(caption_clips[0]["duration"], 25);
    assert_eq!(caption_clips[1]["start"], 50);

    // `--out out.srt` is written relative to the cwd (`root`), not the
    // session directory.
    let exported = run_json_in(
        &exe,
        Some(&root),
        &["captions", &dir, "--json", "export", "--out", "out.srt"],
    );
    assert_eq!(exported["cues"], 2, "{exported}");
    assert_eq!(
        exported["output"].as_str().unwrap(),
        root.join("out.srt").display().to_string(),
        "{exported}"
    );
    let text = std::fs::read_to_string(root.join("out.srt")).unwrap();
    assert_eq!(
        text,
        "1\n00:00:00,000 --> 00:00:01,000\nFirst caption\n\n2\n00:00:02,000 --> 00:00:03,000\nSegunda línea\n"
    );

    assert!(
        !session.join("out.srt").exists(),
        "relative --out was written inside the session directory"
    );

    // An empty export restricted to a track without captions writes nothing.
    let v1 = run_json_in(
        &exe,
        Some(&root),
        &[
            "captions", &dir, "--json", "export", "--out", "out-v1.srt", "--track", "v1",
        ],
    );
    assert_eq!(v1["cues"], 0, "{v1}");
    assert_eq!(std::fs::read_to_string(root.join("out-v1.srt")).unwrap(), "");

    // A nested relative `--out` creates its parent directory under the cwd.
    let nested = run_json_in(
        &exe,
        Some(&root),
        &["captions", &dir, "--json", "export", "--out", "sub/dir/out.srt"],
    );
    assert_eq!(nested["cues"], 2, "{nested}");
    assert!(root.join("sub").join("dir").join("out.srt").is_file());

    let _ = std::fs::remove_dir_all(&root);
}
