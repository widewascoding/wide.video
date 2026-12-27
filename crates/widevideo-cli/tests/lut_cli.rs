//! Slice 10 end-to-end test: 3D LUT application through the real `widevideo`
//! binary. Applies real `.cube` files, checks the serialised Kdenlive
//! `avfilter.lut3d` filter, switches LUTs, clears, undoes and rejects bad
//! input.

use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

const IDENTITY_CUBE: &str = "TITLE \"identity\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
const SWAP_CUBE: &str = "TITLE \"swap\"\nLUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("corpus")
        .join("kdenlive-dataset")
        .join(name)
}

fn run_json(exe: &std::path::Path, args: &[&str]) -> Value {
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

fn run_fail(exe: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new(exe).args(args).output().expect("run widevideo");
    assert!(
        !output.status.success(),
        "widevideo {args:?} unexpectedly succeeded:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn clip_effects<'a>(status: &'a Value, track: &str, clip: &str) -> &'a Vec<Value> {
    status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == track)
        .unwrap_or_else(|| panic!("no track {track}"))["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == clip)
        .unwrap_or_else(|| panic!("no clip {clip} on {track}"))["effects"]
        .as_array()
        .unwrap()
}

#[test]
fn cli_applies_switches_and_clears_a_lut() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-lut-cli-{}-{n}", std::process::id()));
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
    let swap = root.join("swap.cube");
    let ident = root.join("identity.CUBE");
    std::fs::write(&swap, SWAP_CUBE).unwrap();
    std::fs::write(&ident, IDENTITY_CUBE).unwrap();
    let swap_str = swap.to_str().unwrap();
    let ident_str = ident.to_str().unwrap();

    // Apply the swap cube; the path is stored absolute.
    let applied = run_json(
        &exe,
        &["edit", &dir, "--json", "lut", "--track", "v1", "--clip", "c2-2", "--file", swap_str],
    );
    assert_eq!(
        applied["entry"]["operations"][0]["op"], "set_clip_lut",
        "{applied}"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    let fx = &effects[0];
    assert_eq!(fx["id"], "grade-lut");
    assert_eq!(fx["service"], "avfilter.lut3d");
    assert_eq!(fx["params"]["av.file"], swap_str);

    // The bridge wrote the FFmpeg LUT filter into the working Kdenlive XML.
    let working = std::fs::read_to_string(session.join("working.kdenlive")).unwrap();
    assert!(working.contains("avfilter.lut3d"), "missing LUT filter: {working}");
    assert!(working.contains("av.file"), "{working}");
    assert!(working.contains("swap.cube"), "{working}");

    // Switching to the upper-case .CUBE replaces the same effect.
    let applied = run_json(
        &exe,
        &["edit", &dir, "--json", "lut", "--track", "v1", "--clip", "c2-2", "--file", ident_str],
    );
    assert_eq!(
        applied["entry"]["operations"][0]["op"], "set_clip_lut",
        "{applied}"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    assert_eq!(effects[0]["params"]["av.file"], ident_str);

    // --clear removes it; undo restores it; redo clears it again.
    let applied = run_json(
        &exe,
        &["edit", &dir, "--json", "lut", "--track", "v1", "--clip", "c2-2", "--clear"],
    );
    assert_eq!(
        applied["entry"]["operations"][0]["op"], "set_clip_lut",
        "{applied}"
    );
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(clip_effects(&status, "v1", "c2-2").is_empty());
    run_json(&exe, &["edit", &dir, "--json", "undo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    let effects = clip_effects(&status, "v1", "c2-2");
    assert_eq!(effects.len(), 1, "{effects:?}");
    assert_eq!(effects[0]["params"]["av.file"], ident_str);
    run_json(&exe, &["edit", &dir, "--json", "redo"]);
    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert!(clip_effects(&status, "v1", "c2-2").is_empty());

    // Rejections: missing file, wrong extension, both flags, neither flag,
    // audio tracks, clearing with no LUT and missing clips.
    assert!(run_fail(
        &exe,
        &["edit", &dir, "lut", "--track", "v1", "--clip", "c2-2", "--file", root.join("nope.cube").to_str().unwrap()]
    )
    .contains("LUT file not found"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "lut", "--track", "v1", "--clip", "c2-2", "--file", fixture("av.kdenlive").to_str().unwrap()]
    )
    .contains(".cube"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "lut", "--track", "v1", "--clip", "c2-2", "--file", swap_str, "--clear"]
    )
    .contains("not both"));
    assert!(run_fail(&exe, &["edit", &dir, "lut", "--track", "v1", "--clip", "c2-2"])
        .contains("--file PATH or --clear"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "lut", "--track", "a2", "--clip", "c2", "--file", swap_str]
    )
    .contains("not a video track"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "lut", "--track", "v1", "--clip", "c2-2", "--clear"]
    )
    .contains("no LUT"));
    assert!(run_fail(
        &exe,
        &["edit", &dir, "lut", "--track", "v1", "--clip", "missing", "--file", swap_str]
    )
    .contains("not found"));

    let _ = std::fs::remove_dir_all(&root);
}
