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
    // One-byte blocks give an independent reference for each line's completion time.
    let blocks = chunk(&sim, 1);
    let input: Vec<_> = blocks.iter().map(|(t, b)| (*t, b.as_slice())).collect();
    parse(&input, sim.end_us)
}

impl Temp {
    fn with_baseline(name: &str) -> Self {
        let path = env::temp_dir().join(format!("tracelab-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let dir = Temp(path);
        assert_eq!(
            dir.run(&["simulate", "--seed", "42", "--out", "base.mcap"], 0),
            json!({"recording":"base.mcap","events":6})
        );
        dir
    }

    fn run(&self, args: &[&str], code: i32) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_tracelab"))
            .current_dir(&self.0)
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
    }

    fn seek(&self, file: &str, start: &str, end: &str, code: i32) -> Value {
        self.run(&["seek", file, "--start-us", start, "--end-us", end], code)
    }

    fn check_unavailable(&self, file: &str) {
        self.run(&["inspect", file], 66);
        self.seek(file, "0", "1", 66);
        self.run(&["compare", file, "base.mcap"], 66);
        self.run(&["compare", "base.mcap", file], 66);
    }

    fn check_invalid(&self, file: &str) {
        self.run(&["inspect", file], 65);
        self.seek(file, "0", "1", 65);
        for (a, b, side) in [
            ("base.mcap", file, "candidate"),
            (file, "base.mcap", "baseline"),
        ] {
            let verdict = self.run(&["compare", a, b], 2);
            assert_eq!(verdict["verdict"], "Inconclusive");
            assert_eq!(verdict["findings"], json!([]));
            assert_eq!(verdict["matched_ids"], json!([]));
            assert_eq!(verdict["first_divergence"], Value::Null);
            assert!(verdict["reason"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{side} recording: ")));
        }
    }
}

#[test]
fn demo_from_files() {
    use Fault::*;
    let dir = Temp::with_baseline("cli");
    for (file, faults, count) in [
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
        assert_eq!(dir.run(&args, 0), json!({"recording":file,"events":count}));
    }
    let base = capture(vec![]);
    assert_eq!(
        dir.seek("base.mcap", "0", "1500000", 0),
        json!({
            "session":{"source":"simulator seed=42 faults="},
            "raws":[
                {"seq":0,"tick_us":0,"host_us":0,"kind":"Boot"},
                {"seq":1,"tick_us":800000,"host_us":800000,"kind":"SensorReady"},
                {"seq":2,"tick_us":900000,"host_us":900000,"kind":{"Reading":{"id":1,"celsius":27.09}}},
                {"seq":3,"tick_us":1000000,"host_us":1000000,"kind":{"Reading":{"id":2,"celsius":28.09}}},
                {"seq":4,"tick_us":1100000,"host_us":1100000,"kind":{"Reading":{"id":3,"celsius":28.0}}}
            ],
            "diagnostics":[], "dropped_diagnostics":0
        })
    );
    assert_eq!(
        dir.seek("base.mcap", "1500000", "1500001", 0)["raws"],
        json!([{"seq":null,"tick_us":null,"host_us":1500000,"kind":{"CaptureStatus":"Complete"}}])
    );
    for (name, faults, code) in [
        ("delayed.mcap", vec![StartupDelayMs(120)], 0),
        ("candidate.mcap", vec![StartupDelayMs(120), Timeout(2)], 1),
        ("silent.mcap", vec![Silence(2)], 1),
    ] {
        let candidate = capture(faults);
        assert_eq!(
            dir.seek(name, "0", "1500001", 0)["raws"],
            json!(candidate.raws)
        );
        let report = compare_parsed(&base, &candidate);
        assert_eq!(
            dir.run(&["compare", "base.mcap", name], code),
            json!(report)
        );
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
    let reopened = dir.run(&["compare", "base.mcap", "noise.mcap"], 2);
    assert_eq!(reopened, json!(compare_parsed(&base, &noise)));
    assert_eq!(reopened["reason"], "malformed input");

    let bytes = fs::read(dir.0.join("candidate.mcap")).unwrap();
    fs::write(dir.0.join("half.mcap"), &bytes[..bytes.len() / 2]).unwrap();
    dir.check_invalid("half.mcap");
    dir.seek("base.mcap", "2", "1", 64);
    assert_eq!(
        dir.run(&["compare", "base.mcap", "base.mcap"], 0)["verdict"],
        "Pass"
    );
    assert_eq!(
        dir.run(&["inspect", "base.mcap"], 0),
        json!({
            "profile":"tracelab/v1", "library":"tracelab-core 0.1.0",
            "session":{"source":"simulator seed=42 faults="},
            "events":{"Boot":1, "SensorReady":1, "Reading":3, "CaptureStatus":1},
            "diagnostics":0, "dropped":0, "first_host_us":0, "last_host_us":1500000
        })
    );
    dir.run(&["simulate", "--seed", "42", "--out", "base.mcap"], 74);
    dir.run(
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
    dir.run(&["compare", "base.mcap"], 64);
    dir.run(&["--help"], 0);
}

#[test]
fn simulated_baseline_uses_scheduled_times() {
    let dir = Temp::with_baseline("timeline");
    assert_eq!(
        dir.seek("base.mcap", "900000", "1000000", 0)["raws"],
        json!([{"seq":2,"tick_us":900000,"host_us":900000,"kind":{"Reading":{"id":1,"celsius":27.09}}}])
    );
    assert_eq!(
        dir.seek("base.mcap", "0", "800001", 0)["raws"],
        json!([
            {"seq":0,"tick_us":0,"host_us":0,"kind":"Boot"},
            {"seq":1,"tick_us":800000,"host_us":800000,"kind":"SensorReady"}
        ])
    );
}

#[test]
fn missing_input_exits_66() {
    Temp::with_baseline("missing").check_unavailable("missing.mcap");
}

#[cfg(unix)]
#[test]
fn permission_denied_exits_66() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Temp::with_baseline("permission");
    let path = dir.0.join("private.mcap");
    fs::copy(dir.0.join("base.mcap"), &path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0)).unwrap();
    // A privileged runner may still be able to open the file.
    if let Err(e) = fs::File::open(&path) {
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        dir.check_unavailable("private.mcap");
    }
}

#[test]
fn invalid_recordings_and_directories_are_inconclusive() {
    let dir = Temp::with_baseline("invalid");
    let mut bytes = fs::read(dir.0.join("base.mcap")).unwrap();
    fs::write(dir.0.join("damaged.mcap"), b"not MCAP").unwrap();
    let profile = b"tracelab/v1";
    let at = bytes
        .windows(profile.len())
        .position(|s| s == profile)
        .unwrap();
    bytes[at + profile.len() - 1] = b'2';
    fs::write(dir.0.join("unsupported.mcap"), bytes).unwrap();
    for file in ["damaged.mcap", "unsupported.mcap", "."] {
        dir.check_invalid(file);
    }
}
