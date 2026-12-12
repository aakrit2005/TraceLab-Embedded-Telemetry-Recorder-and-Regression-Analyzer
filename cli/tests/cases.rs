#[allow(dead_code)]
#[path = "../src/main.rs"]
mod cli;

use serde_json::{json, Value};
use std::env;
use std::process::{Command, ExitCode};
use tracelab_core::{
    chunk, compare, compare_parsed, compare_raw, parse, simulate, Event, Kind::*, Parsed, Raw,
    Scenario, Sim, Status::*,
};

const CASE: &str = "TRACELAB_TEST_CASE";

fn reading(ms: i64, id: u32, celsius: f64) -> Event {
    Event {
        ms,
        kind: Reading { id, celsius },
    }
}

fn complete(ms: i64) -> Event {
    Event {
        ms,
        kind: CaptureStatus(Complete),
    }
}

fn raw(events: &[Event]) -> Vec<Raw> {
    events
        .iter()
        .enumerate()
        .map(|(seq, event)| {
            let t = event.ms as u32 * 1_000;
            Raw::device(seq as u32, t, u64::from(t), event.kind)
        })
        .collect()
}

fn from_bytes(sim: &Sim, size: usize) -> Parsed {
    let owned = chunk(sim, size);
    let blocks: Vec<_> = owned.iter().map(|(t, b)| (*t, b.as_slice())).collect();
    parse(&blocks, sim.end_us)
}

fn child(case: &str) -> ExitCode {
    if let Some((name, size)) = case.split_once('/') {
        let size = size.parse().unwrap();
        let mut scenario = Scenario {
            seed: 42,
            ..Scenario::default()
        };
        let a = simulate(&scenario).unwrap();
        let faults: &[&str] = match name {
            "delayed" | "garbage" => &["startup_delay=120ms"],
            "candidate" => &["startup_delay=120ms", "timeout@reading2"],
            "silent" => &["silence@reading2"],
            "lost" | "duplicate" | "backwards" => &[],
            _ => panic!("unknown byte case"),
        };
        scenario.faults = faults.iter().map(|s| s.parse().unwrap()).collect();
        let mut b = simulate(&scenario).unwrap();
        match name {
            "garbage" => b.lines.insert(2, (950_000, "bad line\n".into())),
            "lost" => {
                b.lines.remove(3);
            }
            "duplicate" => b.lines.insert(3, b.lines[2].clone()),
            "backwards" => b.lines[3].1.replace_range(..1, "1"),
            _ => {}
        }
        return cli::dispatch(compare_parsed(&from_bytes(&a, size), &from_bytes(&b, size)));
    }
    let mut baseline = [
        Event { ms: 0, kind: Boot },
        Event {
            ms: 800,
            kind: SensorReady,
        },
        reading(900, 1, 27.0),
        reading(1000, 2, 28.0),
        reading(1100, 3, 28.1),
        complete(1100),
    ];
    let mut candidate = vec![
        Event { ms: 0, kind: Boot },
        Event {
            ms: 920,
            kind: SensorReady,
        },
        reading(1020, 1, 27.0),
        reading(1120, 2, 28.0),
        reading(1220, 3, 28.1),
        complete(1220),
    ];
    match case {
        "delay" => {}
        "timeout" => {
            candidate[3] = Event {
                ms: 1120,
                kind: Timeout { id: 2 },
            }
        }
        "interrupted" => {
            candidate.truncate(3);
            candidate.push(Event {
                ms: 1020,
                kind: CaptureStatus(Interrupted),
            });
        }
        "silent" | "short" | "still-waiting-for-3" => {
            candidate.truncate(3);
            candidate.push(complete(match case {
                "silent" => 1500,
                "short" => 1100,
                _ => 1130,
            }));
        }
        "deadline-1" | "deadline" | "deadline+1" => {
            // Isolate reading 2 by observing reading 3 at +200 in both runs.
            baseline[4].ms = 1000;
            candidate.truncate(3);
            candidate.push(reading(1120, 3, 28.1));
            candidate.push(complete(match case {
                "deadline-1" => 1129,
                "deadline" => 1130,
                _ => 1131,
            }));
        }
        "extra" => {
            candidate[5] = reading(1320, 4, 29.0);
            candidate.push(complete(1320));
        }
        "wrap" | "ambiguous" => {
            let mut b = raw(&candidate);
            for event in &mut b {
                event.tick_us = event.tick_us.map(|t| t.wrapping_add(4_294_867_296));
                if case == "ambiguous" && event.kind != Boot {
                    event.host_us += 2_000_000;
                }
            }
            return cli::dispatch(compare_raw(&raw(&baseline), &b));
        }
        "restart" => {
            let mut b = raw(&candidate[..3]);
            b.push(Raw::device(0, 50_000, 1_500_000, Boot));
            b.push(Raw::device(1, 400_000, 1_850_000, CaptureStatus(Complete)));
            return cli::dispatch(compare_raw(&raw(&baseline), &b));
        }
        _ => panic!("unknown test case"),
    }
    cli::dispatch(compare(&baseline, &candidate))
}

fn check(case: &str, code: i32, expected: Value) {
    let output = Command::new(env::current_exe().unwrap())
        .env(CASE, case)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{case}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report, expected, "{case}");
    assert!(output.stderr.is_empty(), "{case}");
    println!("{case} (exit {code}) ... ok");
}

fn check_bytes(name: &str, code: i32, expected: Value) {
    for size in [1, 7, usize::MAX] {
        check(&format!("{name}/{size}"), code, expected.clone());
    }
}

// With harness = false, a child writes only the dispatcher's JSON to stdout.
fn main() -> ExitCode {
    if let Ok(case) = env::var(CASE) {
        return child(&case);
    }

    let cli = Command::new(env!("CARGO_BIN_EXE_tracelab"))
        .output()
        .unwrap();
    assert_eq!(cli.status.code(), Some(64));
    assert!(cli.stdout.is_empty());
    assert!(String::from_utf8_lossy(&cli.stderr).contains("Usage:"));
    println!("no input (exit 64) ... ok");

    let delayed = json!({
        "verdict": "Pass", "reason": null, "startup_delta_ms": 120,
        "matched_ids": [1, 2, 3], "findings": [], "first_divergence": null
    });
    for case in ["delay", "wrap"] {
        check(case, 0, delayed.clone());
    }
    check_bytes("delayed", 0, delayed);
    for case in ["lost", "duplicate", "backwards"] {
        check_bytes(
            case,
            2,
            json!({
                "verdict": "Inconclusive", "reason": "candidate clock: sequence gap",
                "startup_delta_ms": null, "matched_ids": [], "findings": [], "first_divergence": null
            }),
        );
    }
    check(
        "ambiguous",
        2,
        json!({
            "verdict": "Inconclusive", "reason": "candidate clock: ambiguous timer transition",
            "startup_delta_ms": null, "matched_ids": [], "findings": [], "first_divergence": null
        }),
    );
    let restart = json!({
        "kind": "Restart", "aligned_ms": 100, "baseline_ms": null, "candidate_ms": null
    });
    check(
        "restart",
        1,
        json!({
            "verdict": "Regression", "reason": null, "startup_delta_ms": 120,
            "matched_ids": [1], "first_divergence": restart, "findings": [restart]
        }),
    );
    let timeout = json!({
        "verdict": "Regression", "reason": null, "startup_delta_ms": 120,
        "matched_ids": [1, 3],
        "findings": [{
            "kind": "Timeout", "reading_id": 2, "aligned_ms": 200,
            "baseline_ms": 1000, "candidate_ms": 1120
        }],
        "first_divergence": {
            "kind": "Timeout", "reading_id": 2, "aligned_ms": 200,
            "baseline_ms": 1000, "candidate_ms": 1120
        }
    });
    check("timeout", 1, timeout.clone());
    check_bytes("candidate", 1, timeout);
    check(
        "interrupted",
        2,
        json!({
            "verdict": "Inconclusive", "reason": "candidate capture interrupted",
            "startup_delta_ms": null, "matched_ids": [], "findings": [], "first_divergence": null
        }),
    );

    let missing_2 = json!({
        "kind": "Missing", "reading_id": 2, "aligned_ms": 200,
        "baseline_ms": 1000, "candidate_ms": null
    });
    check_bytes(
        "silent",
        1,
        json!({
            "verdict": "Regression", "reason": null, "startup_delta_ms": 0,
            "matched_ids": [1], "first_divergence": missing_2,
            "findings": [missing_2, {
                "kind": "Missing", "reading_id": 3, "aligned_ms": 300,
                "baseline_ms": 1100, "candidate_ms": null
            }]
        }),
    );
    check_bytes(
        "garbage",
        2,
        json!({
            "verdict": "Inconclusive", "reason": "malformed input", "startup_delta_ms": null,
            "matched_ids": [], "findings": [], "first_divergence": null
        }),
    );
    check(
        "silent",
        1,
        json!({
            "verdict": "Regression", "reason": null, "startup_delta_ms": 120,
            "matched_ids": [1], "first_divergence": missing_2,
            "findings": [missing_2, {
                "kind": "Missing", "reading_id": 3, "aligned_ms": 300,
                "baseline_ms": 1100, "candidate_ms": null
            }]
        }),
    );
    for case in ["short", "deadline-1"] {
        check(
            case,
            2,
            json!({
                "verdict": "Inconclusive", "reason": "observation ended before reading 2 was due",
                "startup_delta_ms": null, "matched_ids": [], "findings": [], "first_divergence": null
            }),
        );
    }
    for case in ["deadline", "deadline+1"] {
        check(
            case,
            1,
            json!({
                "verdict": "Regression", "reason": null, "startup_delta_ms": 120,
                "matched_ids": [1, 3], "first_divergence": missing_2, "findings": [missing_2]
            }),
        );
    }
    check(
        "still-waiting-for-3",
        2,
        json!({
            "verdict": "Inconclusive", "reason": "observation ended before reading 3 was due",
            "startup_delta_ms": null, "matched_ids": [], "findings": [], "first_divergence": null
        }),
    );
    let extra_4 = json!({
        "kind": "Extra", "reading_id": 4, "aligned_ms": 400,
        "baseline_ms": null, "candidate_ms": 1320
    });
    check(
        "extra",
        1,
        json!({
            "verdict": "Regression", "reason": null, "startup_delta_ms": 120,
            "matched_ids": [1, 2, 3], "first_divergence": extra_4, "findings": [extra_4]
        }),
    );
    ExitCode::SUCCESS
}
