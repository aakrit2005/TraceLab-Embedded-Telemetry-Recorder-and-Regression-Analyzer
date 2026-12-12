use serde_json::{json, Value};
use std::{env, fs, path::PathBuf, process::Command};
use tracelab_core::record::{write_recording, Session};
use tracelab_core::{chunk, compare_parsed, parse, simulate, Fault, Parsed, Scenario};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn capture(faults: Vec<Fault>) -> Parsed {
    let sim = simulate(&Scenario {
        seed: 42,
        faults,
        ..Default::default()
    })
    .unwrap();
    let blocks = chunk(&sim, 4096);
    let input: Vec<_> = blocks.iter().map(|(t, b)| (*t, b.as_slice())).collect();
    parse(&input, sim.end_us)
}

#[test]
fn demo_from_files() {
    use Fault::*;
    let path = env::temp_dir().join(format!("tracelab-cli-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Temp(path);
    let run = |args: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_tracelab"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        if code >= 64 {
            assert!(output.stdout.is_empty());
            assert!(!output.stderr.is_empty());
            return Value::Null;
        }
        assert!(output.stderr.is_empty());
        if args == ["--help"] {
            assert!(String::from_utf8_lossy(&output.stdout).contains("simulate"));
            return Value::Null;
        }
        assert_eq!(output.stdout.iter().filter(|&&b| b == b'\n').count(), 1);
        serde_json::from_slice(&output.stdout).unwrap()
    };
    for (file, faults, count) in [
        ("base.mcap", vec![], 6),
        ("delayed.mcap", vec!["startup_delay=120ms"], 6),
        (
            "candidate.mcap",
            vec!["startup_delay=120ms", "timeout@reading2"],
            6,
        ),
        ("silent.mcap", vec!["silence@reading2"], 4),
    ] {
        let mut args = vec!["simulate", "--seed", "42", "--out", file];
        for f in faults {
            args.extend(["--fault", f]);
        }
        assert_eq!(run(&args, 0), json!({"recording":file,"events":count}));
    }
    let base = capture(vec![]);
    let seek = |file: &str, start: &str, end: &str, code| {
        run(&["seek", file, "--start-us", start, "--end-us", end], code)
    };
    assert_eq!(
        seek("base.mcap", "1100000", "1500000", 0),
        json!({
            "session":{"source":"simulator seed=42 faults="},
            "raws":[
                {"seq":0,"tick_us":0,"host_us":1100000,"kind":"Boot"},
                {"seq":1,"tick_us":800000,"host_us":1100000,"kind":"SensorReady"},
                {"seq":2,"tick_us":900000,"host_us":1100000,"kind":{"Reading":{"id":1,"celsius":27.09}}},
                {"seq":3,"tick_us":1000000,"host_us":1100000,"kind":{"Reading":{"id":2,"celsius":28.09}}},
                {"seq":4,"tick_us":1100000,"host_us":1100000,"kind":{"Reading":{"id":3,"celsius":28.0}}}
            ],
            "diagnostics":[], "dropped_diagnostics":0
        })
    );
    assert_eq!(
        seek("base.mcap", "1500000", "1500001", 0)["raws"],
        json!([{"seq":null,"tick_us":null,"host_us":1500000,"kind":{"CaptureStatus":"Complete"}}])
    );
    for (name, faults, code) in [
        ("delayed.mcap", vec![StartupDelayMs(120)], 0),
        ("candidate.mcap", vec![StartupDelayMs(120), Timeout(2)], 1),
        ("silent.mcap", vec![Silence(2)], 1),
    ] {
        let candidate = capture(faults);
        assert_eq!(seek(name, "0", "1500001", 0)["raws"], json!(candidate.raws));
        let report = compare_parsed(&base, &candidate);
        assert_eq!(run(&["compare", "base.mcap", name], code), json!(report));
    }

    // A valid recording can itself contain inconclusive evidence.
    let noise = parse(&[(42, b"bad line\n")], 100);
    write_recording(
        &dir.0.join("noise.mcap"),
        &noise,
        &Session {
            source: "test".into(),
        },
    )
    .unwrap();
    let reopened = run(&["compare", "base.mcap", "noise.mcap"], 2);
    assert_eq!(reopened, json!(compare_parsed(&base, &noise)));
    assert_eq!(reopened["reason"], "malformed input");

    let bytes = fs::read(dir.0.join("candidate.mcap")).unwrap();
    fs::write(dir.0.join("half.mcap"), &bytes[..bytes.len() / 2]).unwrap();
    seek("half.mcap", "0", "1", 65);
    seek("missing", "0", "1", 66);
    seek("base.mcap", "2", "1", 64);
    for (a, b, side) in [
        ("base.mcap", "half.mcap", "candidate"),
        ("half.mcap", "base.mcap", "baseline"),
    ] {
        let verdict = run(&["compare", a, b], 2);
        assert_eq!(verdict["verdict"], "Inconclusive");
        assert_eq!(verdict["findings"], json!([]));
        assert_eq!(verdict["matched_ids"], json!([]));
        assert_eq!(verdict["first_divergence"], Value::Null);
        assert!(verdict["reason"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{side} recording: ")));
    }
    assert_eq!(
        run(&["compare", "base.mcap", "base.mcap"], 0)["verdict"],
        "Pass"
    );
    assert_eq!(
        run(&["inspect", "base.mcap"], 0),
        json!({
            "profile":"tracelab/v1", "library":"tracelab-core 0.1.0",
            "session":{"source":"simulator seed=42 faults="},
            "events":{"Boot":1, "SensorReady":1, "Reading":3, "CaptureStatus":1},
            "diagnostics":0, "dropped":0, "first_host_us":1100000, "last_host_us":1500000
        })
    );
    run(&["inspect", "half.mcap"], 65);
    run(&["inspect", "missing"], 66);
    run(&["compare", "missing", "base.mcap"], 66);
    run(&["compare", "base.mcap", "missing"], 66);
    run(&["simulate", "--seed", "42", "--out", "base.mcap"], 74);
    run(
        &[
            "simulate",
            "--seed",
            "42",
            "--fault",
            "invalid",
            "--out",
            "invalid.mcap",
        ],
        64,
    );
    run(&["compare", "base.mcap"], 64);
    run(&["--help"], 0);
}
