//! Slice 6 performance guard: bulk edits, inspection and single-step commits
//! stay inside generous wall-clock budgets (debug builds, shared CI machines).
//! The budgets are regression tripwires for accidental quadratic behavior,
//! not benchmarks; measured times are printed with `--nocapture`.

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

const BULK_CLIPS: usize = 500;
const SINGLE_COMMITS: usize = 20;
/// Generous per-operation budget for debug builds.
const OPERATION_BUDGET: Duration = Duration::from_secs(20);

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
        "widevideo-perf-e2e-{tag}-{}-{n}",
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

fn run_json_timed(exe: &Path, args: &[&str]) -> (Value, Duration) {
    let started = Instant::now();
    let output = Command::new(exe).args(args).output().expect("run widevideo");
    let elapsed = started.elapsed();
    assert!(
        output.status.success(),
        "widevideo {args:?} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "expected JSON from widevideo {args:?} ({err}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    (value, elapsed)
}

#[test]
fn bulk_edit_inspection_and_journal_replay_stay_within_budget() {
    let (exe, session) = fresh_session("bulk");
    let dir = session.to_str().unwrap().to_string();
    let root = session.parent().unwrap().to_path_buf();

    // One atomic transaction adding 500 clips to v2.
    let operations: Vec<Value> = (0..BULK_CLIPS)
        .map(|i| {
            json!({
                "op": "add_clip",
                "track_id": "v2",
                "clip": {
                    "id": format!("bulk-{i}"),
                    "source_id": "s2",
                    "start": (i as i64) * 25,
                    "duration": 25,
                    "source_in": 0,
                    "speed": 1.0,
                    "effects": []
                }
            })
        })
        .collect();
    let tx = json!({
        "label": format!("bulk add {BULK_CLIPS} clips"),
        "actor": "perf",
        "base_revision": 0,
        "operations": operations,
    });
    let tx_path = root.join("bulk.json");
    fs::write(&tx_path, serde_json::to_vec(&tx).unwrap()).unwrap();

    let (applied, apply_time) =
        run_json_timed(&exe, &["edit", &dir, "--json", "apply", "--file", tx_path.to_str().unwrap()]);
    assert_eq!(applied["entry"]["applied_revision"], 1, "{applied}");
    assert!(
        apply_time <= OPERATION_BUDGET,
        "bulk apply took {apply_time:?} (budget {OPERATION_BUDGET:?})"
    );

    // Reading the whole timeline must stay linear-ish, not explode with clips.
    let (timeline, inspect_time) = run_json_timed(&exe, &["rpc", &dir, "timeline.inspect"]);
    let clips = timeline["result"]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|track| track["id"] == "v2")
        .flat_map(|track| track["clips"].as_array().cloned().unwrap_or_default())
        .count();
    assert_eq!(clips, BULK_CLIPS, "v2 should hold all bulk clips");
    assert!(
        inspect_time <= OPERATION_BUDGET,
        "timeline.inspect took {inspect_time:?} (budget {OPERATION_BUDGET:?})"
    );

    let (status, status_time) = run_json_timed(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(status["revision"], 1);
    assert!(
        status_time <= OPERATION_BUDGET,
        "session status took {status_time:?} (budget {OPERATION_BUDGET:?})"
    );

    // A single follow-up commit (which replays base + journal) stays cheap.
    let (split, split_time) = run_json_timed(
        &exe,
        &[
            "edit", &dir, "--json", "split", "--track", "v1", "--clip", "c2-2", "--at", "100",
            "--new-id", "right",
        ],
    );
    assert_eq!(split["entry"]["seq"], 2, "{split}");
    assert!(
        split_time <= OPERATION_BUDGET,
        "single split after bulk took {split_time:?} (budget {OPERATION_BUDGET:?})"
    );

    // Journal replay with many separate entries: each commit replays all
    // earlier entries, so this guards against super-linear replay blowups.
    let mut replay_total = Duration::ZERO;
    let mut slowest = Duration::ZERO;
    for i in 0..SINGLE_COMMITS {
        let (added, elapsed) = run_json_timed(
            &exe,
            &[
                "edit",
                &dir,
                "--json",
                "add-clip",
                "--track",
                "v2",
                "--id",
                &format!("single-{i}"),
                "--source",
                "s2",
                "--start",
                &(100_000 + (i as i64) * 25).to_string(),
                "--duration",
                "25",
            ],
        );
        assert_eq!(added["entry"]["seq"], 3 + i as u64, "{added}");
        replay_total += elapsed;
        if elapsed > slowest {
            slowest = elapsed;
        }
    }
    assert!(
        slowest <= OPERATION_BUDGET,
        "slowest of {SINGLE_COMMITS} incremental commits took {slowest:?} (budget {OPERATION_BUDGET:?})"
    );
    // The whole run is what matters for the "many small edits" workflow.
    assert!(
        replay_total <= OPERATION_BUDGET * 3,
        "{SINGLE_COMMITS} incremental commits took {replay_total:?} in total"
    );

    let (final_status, final_status_time) =
        run_json_timed(&exe, &["session", "status", &dir, "--json"]);
    assert_eq!(
        final_status["revision"],
        2 + SINGLE_COMMITS as u64,
        "revision after incremental commits"
    );
    assert_eq!(
        final_status["journal_entries"],
        2 + SINGLE_COMMITS as u64,
        "journal entry count"
    );
    assert!(
        final_status_time <= OPERATION_BUDGET,
        "status with {} journal entries took {final_status_time:?}",
        final_status["journal_entries"]
    );

    eprintln!(
        "perf: bulk_apply={apply_time:?} timeline_inspect={inspect_time:?} status={status_time:?} \
         split={split_time:?} incremental_total={replay_total:?} incremental_slowest={slowest:?} \
         final_status={final_status_time:?}"
    );
    let _ = fs::remove_dir_all(&root);
}
