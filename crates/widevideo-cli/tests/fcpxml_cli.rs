//! Slice 12 end-to-end test: Final Cut Pro XML (FCPXML 1.10) export through
//! the real `widevideo` binary. Initialises sessions from the corpus fixtures,
//! exports the timeline and checks the spine/lane layout, escaped title
//! override, generator warnings and human-readable output.

use serde_json::Value;
use std::path::PathBuf;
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

fn init_session(exe: &std::path::Path, project: &str, session: &std::path::Path) {
    let init = Command::new(exe)
        .args(["session", "init"])
        .arg(fixture(project))
        .arg(session)
        .status()
        .expect("run session init");
    assert!(init.success(), "session init failed for {project}");
}

#[test]
fn cli_exports_fcpxml_library() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("widevideo-fcpxml-cli-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // Missing-proxy fixture: a video track with two clips and an audio track
    // using the same media, so the export has a spine plus connected audio.
    let session = root.join("session");
    init_session(&exe, "missing-proxy.kdenlive", &session);
    let dir = session.to_str().unwrap().to_string();

    let exported = run_json(&exe, &["fcpxml", &dir, "--json"]);
    assert_eq!(exported["title"], "Sequence 1", "{exported}");
    assert_eq!(exported["format"], "FFVideoFormat1080p25", "{exported}");
    assert_eq!(exported["frame_rate"], serde_json::json!({ "num": 25, "den": 1 }), "{exported}");
    assert_eq!(exported["duration_frames"], 11, "{exported}");
    assert_eq!(exported["clips"], 4, "{exported}");
    assert_eq!(exported["assets"], 2, "{exported}");
    let out_path = PathBuf::from(exported["output"].as_str().unwrap());
    assert_eq!(out_path, session.join("timeline.fcpxml"));
    let text = std::fs::read_to_string(&out_path).expect("read exported FCPXML");
    assert_eq!(exported["bytes"].as_u64().unwrap() as usize, text.len());
    assert!(
        text.starts_with(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">\n"
        ),
        "{text}"
    );
    assert!(text.contains("<format id=\"r1\" name=\"FFVideoFormat1080p25\" frameDuration=\"1/25s\" width=\"1920\" height=\"1080\"/>"), "{text}");
    assert_eq!(text.matches("<asset id=").count(), 2, "{text}");
    assert_eq!(text.matches("<asset-clip ").count(), 4, "{text}");
    assert_eq!(text.matches("lane=\"-2\"").count(), 2, "{text}");
    assert!(text.contains("<gap offset=\"1/5s\" duration=\"1/25s\"/>"), "{text}");
    assert!(text.contains("<event name=\"Sequence 1\">"), "{text}");
    assert!(text.ends_with("</fcpxml>\n"));
    assert!(exported["warnings"].as_array().unwrap().is_empty(), "{exported}");

    // Custom output path and title override (XML-escaped).
    let exported = run_json(
        &exe,
        &[
            "fcpxml",
            &dir,
            "--out",
            "exports/cut-v1.fcpxml",
            "--title",
            "My <Cut>",
            "--json",
        ],
    );
    assert_eq!(exported["title"], "My <Cut>");
    let custom = PathBuf::from(exported["output"].as_str().unwrap());
    assert_eq!(custom, session.join("exports").join("cut-v1.fcpxml"));
    let custom_text = std::fs::read_to_string(&custom).unwrap();
    assert!(custom_text.contains("<event name=\"My &lt;Cut&gt;\">"), "{custom_text}");

    // Human-readable output.
    let output = Command::new(&exe)
        .args(["fcpxml", &dir, "--out", "exports/plain.fcpxml"])
        .output()
        .expect("run widevideo fcpxml text");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("exported FCPXML with 4 clip(s) and 2 asset(s) (11 frames, 25/1 fps FFVideoFormat1080p25)"),
        "unexpected text output:\n{stdout}"
    );

    // Generator-only fixture: blipflash clips are skipped with printed warnings.
    let generators = root.join("generators");
    init_session(&exe, "av.kdenlive", &generators);
    let gen_dir = generators.to_str().unwrap().to_string();
    let exported = run_json(&exe, &["fcpxml", &gen_dir, "--json"]);
    assert_eq!(exported["clips"], 0, "{exported}");
    assert_eq!(exported["assets"], 0, "{exported}");
    assert_eq!(exported["duration_frames"], 500, "{exported}");
    let warnings = exported["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{exported}");
    assert!(warnings.iter().all(|w| w.as_str().unwrap_or("").contains("title or generator")));
    let output = Command::new(&exe)
        .args(["fcpxml", &gen_dir])
        .output()
        .expect("run widevideo fcpxml generators");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("exported FCPXML with 0 clip(s) and 0 asset(s)"), "{stdout}");
    assert_eq!(stdout.matches("warning: ").count(), 2, "{stdout}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_imports_fcpxml_and_reports_warnings() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_widevideo"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "widevideo-fcpxml-import-cli-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let session = root.join("session");
    init_session(&exe, "av.kdenlive", &session);
    let dir = session.to_str().unwrap().to_string();

    // Media next to the FCPXML is added to the bin; a relative file URL
    // resolves against the document's directory.
    let media_dir = session.join("media");
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::write(media_dir.join("import shot.mp4"), b"bytes").unwrap();
    let document = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.10">
    <resources>
        <format id="r1" name="FFVideoFormat1080p25" frameDuration="1/25s" width="1920" height="1080"/>
        <asset id="r2" name="Import Shot" start="0s" duration="3s" hasVideo="1">
            <media-rep kind="original-media" src="media/import%20shot.mp4"/>
        </asset>
    </resources>
    <library>
        <event name="CLI Event">
            <project name="CLI FCPXML">
                <sequence format="r1" duration="21s" tcStart="0s" tcFormat="NDF">
                    <spine>
                        <asset-clip ref="r2" offset="20s" name="Import Shot" start="1/25s" duration="2s" format="r1"/>
                        <title ref="r2" offset="22s" name="Caption" duration="1s"/>
                    </spine>
                </sequence>
            </project>
        </event>
    </library>
</fcpxml>
"#;
    let fcpxml_path = session.join("cut.fcpxml");
    std::fs::write(&fcpxml_path, document).unwrap();
    let imported = run_json(
        &exe,
        &[
            "fcpxml-import",
            &dir,
            "cut.fcpxml",
            "--label",
            "import CLI",
            "--json",
        ],
    );
    assert_eq!(imported["status"], "committed", "{imported}");
    assert_eq!(imported["title"], "CLI FCPXML");
    assert_eq!(imported["fps"], 25);
    assert_eq!(imported["clips"], 1);
    assert_eq!(imported["skipped"], 1);
    assert_eq!(imported["sources_created"], 1);
    assert_eq!(imported["tracks_created"], 0);
    assert_eq!(PathBuf::from(imported["fcpxml"].as_str().unwrap()), fcpxml_path);
    let warnings = imported["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].as_str().unwrap().contains("<title> 'Caption'"));

    let status = run_json(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["revision"], 1, "{status}");
    let track = status["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| {
            t["clips"]
                .as_array()
                .is_some_and(|clips| clips.iter().any(|c| c["id"] == "fcpxml-001"))
        })
        .expect("track with imported clip");
    assert_eq!(track["id"], "v1");
    let clip = track["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "fcpxml-001")
        .unwrap();
    assert_eq!(clip["source_id"], "fcpxml-src-1");
    assert_eq!(clip["start"], 500);
    assert_eq!(clip["duration"], 50);
    assert_eq!(clip["source_in"], 1);
    assert_eq!(clip["label"], "Import Shot");
    let source = status["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "fcpxml-src-1")
        .expect("added bin source");
    assert_eq!(source["service"], "avformat-novalidate");
    assert_eq!(source["caption"], "Import Shot");
    assert_eq!(source["length"], 75, "asset duration (3s) wins over 51 used frames");
    assert_eq!(
        PathBuf::from(source["resource"].as_str().unwrap()),
        media_dir.join("import shot.mp4")
    );

    // Human-readable output for a second document that reuses the source.
    let second = r#"<?xml version="1.0" encoding="UTF-8"?>
<fcpxml version="1.10">
    <resources>
        <format id="r1" frameDuration="1/25s"/>
        <asset id="r2" name="Import Shot" duration="3s">
            <media-rep kind="original-media" src="media/import%20shot.mp4"/>
        </asset>
    </resources>
    <library><event name="E"><project name="Second Import">
        <sequence format="r1" duration="30s"><spine>
            <asset-clip ref="r2" offset="25s" name="Reuse" start="0s" duration="1s"/>
        </spine></sequence>
    </project></event></library>
</fcpxml>
"#;
    std::fs::write(session.join("cut2.fcpxml"), second).unwrap();
    let output = Command::new(&exe)
        .args(["fcpxml-import", &dir, "cut2.fcpxml"])
        .output()
        .expect("run widevideo fcpxml-import text");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("imported 1 FCPXML clip(s) at 25 fps (0 skipped, 0 track(s), 0 source(s) added)"),
        "unexpected text output:\n{stdout}"
    );

    // Refusals are reported on stderr with a non-zero exit.
    std::fs::write(session.join("overlap.fcpxml"), document).unwrap();
    let output = Command::new(&exe)
        .args(["fcpxml-import", &dir, "overlap.fcpxml"])
        .output()
        .expect("run widevideo fcpxml-import refusal");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("overlaps existing clip 'fcpxml-001'"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let _ = std::fs::remove_dir_all(&root);
}