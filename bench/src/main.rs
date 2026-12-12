mod linux;

use clap::{value_parser, Arg, ArgAction, Command};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tracelab_core::{
    capture::{CaptureWriter, Options, Stats},
    record::Session,
    samples::{scan_samples, Batch, Digest},
};

const SEED: u64 = 42;
const LEN: u64 = 1250;
const STREAMS: usize = 4;
const INTERVAL_US: u32 = 80;

fn batch(stream: u16, first: u64) -> Batch {
    let values = (first..first + LEN)
        .map(|i| {
            // One SplitMix64 output per sample, independent of submission timing.
            let mut x = (SEED ^ (u64::from(stream) << 48) ^ i).wrapping_add(0x9e3779b97f4a7c15);
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
            let noise = ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
            let phase = std::f64::consts::TAU * f64::from(stream + 1) * i as f64 / 12500.0;
            ((phase.sin() + 0.1 * noise) * 1000.0).round() / 1000.0
        })
        .collect();
    Batch {
        stream,
        first,
        start_us: first * u64::from(INTERVAL_US),
        interval_us: INTERVAL_US,
        values,
        missing: vec![],
    }
}

#[derive(Default, Serialize)]
struct Stream {
    samples: u64,
    first_us: Option<u64>,
    last_us: Option<u64>,
}

#[derive(Default)]
struct Check {
    streams: [Stream; STREAMS],
    samples: u64,
    digest: Digest,
}

impl Check {
    fn add(&mut self, b: &Batch) -> io::Result<()> {
        let s = self
            .streams
            .get_mut(b.stream as usize)
            .ok_or_else(|| io::Error::other("unknown stream"))?;
        self.digest.update(b)?;
        let len = b.values.len() as u64;
        self.samples += len;
        s.samples += len;
        s.first_us.get_or_insert(b.start_us);
        s.last_us = Some(b.start_us + (len - 1) * u64::from(b.interval_us));
        Ok(())
    }

    fn report(&self) -> Value {
        json!({"samples":self.samples,"streams":self.streams,"digest":format!("{:016x}",self.digest.finish())})
    }
}

#[derive(Serialize)]
struct Run {
    mode: String,
    seconds: u64,
    rate_multiplier: u64,
    capture: Options,
    keep: bool,
}

fn measure(run: &Run, path: &Path, report: &mut Value) -> io::Result<bool> {
    let hz = linux::command("getconf", &["CLK_TCK"])
        .parse::<u64>()
        .map_err(io::Error::other)?;
    report["clock_ticks_per_second"] = json!(hz);
    let paced = run.mode == "paced";
    let groups = run
        .seconds
        .checked_mul(10)
        .and_then(|n| n.checked_mul(if paced { run.rate_multiplier } else { 1 }))
        .filter(|n| *n <= u64::MAX / 100_000_000)
        .ok_or_else(|| io::Error::other("workload overflow"))?;
    let planned = groups * LEN * STREAMS as u64;
    report["planned_samples"] = json!(planned);
    let session = Session {
        source: format!("direct {} {}x seed={SEED}", run.mode, run.rate_multiplier),
    };
    let (mut capture, worker) = match CaptureWriter::start(path, &session, run.capture) {
        Ok(pair) => pair,
        Err(e) => {
            report["stats"] = json!(Stats {
                write_errors: 1,
                error: Some(e.to_string()),
                ..Stats::default()
            });
            return Err(e);
        }
    };
    let mut generated = Check::default();
    let mut late = Duration::ZERO;
    let mut error = None;
    let seconds = run.seconds;
    let (stop, rx) = mpsc::channel();
    let start = Instant::now();
    let monitor = thread::spawn(move || linux::monitor(start, rx, hz as f64, seconds));
    'generate: for n in 0..groups {
        if paced {
            let deadline = start + Duration::from_nanos(n * 100_000_000 / run.rate_multiplier);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            late = late.max(deadline.elapsed());
        }
        for stream in 0..STREAMS {
            let b = batch(stream as u16, n * LEN);
            if let Err(e) = generated.add(&b).and_then(|_| capture.submit(b)) {
                error = Some(e.to_string());
                break 'generate;
            }
        }
    }
    let submitted = start.elapsed();
    // Each group is due at the start of its slot. Observe the complete final slot too.
    if paced && error.is_none() {
        thread::sleep(Duration::from_secs(run.seconds).saturating_sub(submitted));
    }
    let elapsed = start.elapsed();
    drop(stop);
    let series = monitor
        .join()
        .map_err(|_| io::Error::other("monitor panicked"))?;
    let stats = capture.finish(worker)?;
    let finished = start.elapsed();
    report["stats"] = json!(stats);
    report["generated"] = generated.report();
    report["max_lateness_us"] = json!(late.as_micros());
    report["last_submission_s"] = json!(submitted.as_secs_f64());
    report["capture_s"] = json!(elapsed.as_secs_f64());
    report["through_finish_s"] = json!(finished.as_secs_f64());
    report["written_per_s_through_finish"] =
        json!(stats.samples_written as f64 / finished.as_secs_f64());
    report["series"] = json!(series?);
    report["losses"] = json!(generated.samples);
    if let Some(e) = stats.error.or(error) {
        return Err(io::Error::other(e));
    }

    let size = path.metadata()?.len();
    report["file_bytes"] = json!(size);
    report["bytes_per_sample"] = json!(size as f64 / generated.samples as f64);
    let mut scanned = Check::default();
    let before = Instant::now();
    let result = scan_samples(path, |b| scanned.add(b));
    report["scan_s"] = json!(before.elapsed().as_secs_f64());
    report["scanned"] = scanned.report();
    report["losses"] = json!(generated.samples as i64 - scanned.samples as i64);
    if !run.keep {
        fs::remove_file(path)?;
    }
    let summary = result?;
    report["scan_batches"] = json!(summary.batches);
    report["scan_missing"] = json!(summary.missing);
    let mut pairs = generated.streams.iter().zip(&scanned.streams);
    let checks = [
        (
            "digest",
            generated.digest.finish() == scanned.digest.finish(),
        ),
        (
            "stream_counts",
            pairs.clone().all(|(a, b)| a.samples == b.samples),
        ),
        (
            "first_last_times",
            pairs.all(|(a, b)| a.first_us == b.first_us && a.last_us == b.last_us),
        ),
        (
            "counts",
            generated.samples == planned
                && stats.samples_written == planned
                && summary.samples == planned
                && stats.batches_written == groups * STREAMS as u64
                && summary.batches == stats.batches_written
                && summary.missing == 0,
        ),
    ];
    for (k, v) in checks {
        report["checks"][k] = json!(v);
    }
    Ok(checks.iter().all(|(_, passed)| *passed))
}

fn direct() -> io::Result<bool> {
    let number = |name| {
        Arg::new(name)
            .long(name)
            .value_parser(value_parser!(u64).range(1..))
    };
    let args = Command::new("tracelab-bench")
        .subcommand_required(true)
        .subcommand(
            Command::new("direct")
                .arg(number("seconds").required(true))
                .arg(
                    Arg::new("mode")
                        .long("mode")
                        .value_parser(["paced", "flood"])
                        .default_value("paced"),
                )
                .arg(number("rate-multiplier").default_value("1"))
                .arg(number("chunk-size").default_value("1048576"))
                .arg(number("flush-ms").default_value("250"))
                .arg(
                    Arg::new("out-dir")
                        .long("out-dir")
                        .value_parser(value_parser!(PathBuf))
                        .default_value("target/bench"),
                )
                .arg(Arg::new("keep").long("keep").action(ArgAction::SetTrue)),
        )
        .get_matches();
    let args = args.subcommand_matches("direct").unwrap();
    let number = |name| *args.get_one::<u64>(name).unwrap();
    let out = args.get_one::<PathBuf>("out-dir").unwrap();
    let run = Run {
        seconds: number("seconds"),
        mode: args.get_one::<String>("mode").unwrap().clone(),
        rate_multiplier: number("rate-multiplier"),
        keep: args.get_flag("keep"),
        capture: Options {
            chunk_size: number("chunk-size"),
            flush_ms: number("flush-ms"),
            sync_ms: 1000,
            queue_batches: 64,
        },
    };
    let rev = linux::command("git", &["rev-parse", "HEAD"]);
    let base = format!("direct-{}-{}x-{:.12}", run.mode, run.rate_multiplier, rev);
    let evidence = Path::new("evidence/0b");
    fs::create_dir_all(evidence)?;
    // The 60 s and 1800 s runs can have the same mode, multiplier and revision.
    let mut name = base.clone();
    let mut i = 1;
    while evidence.join(format!("{name}.json")).exists()
        || out.join(format!("{name}.mcap")).exists()
    {
        name = format!("{base}-{}s-{i}", run.seconds);
        i += 1;
    }
    let json_path = evidence.join(format!("{name}.json"));
    let mut file = File::create_new(&json_path)?;
    let path = out.join(format!("{name}.mcap"));
    let dir = fs::create_dir_all(out);
    let mut record = json!({
        "step":"0b.1b","started_utc":linux::command("date",&["-u","+%FT%TZ"]),
        "machine":linux::machine(out),"git_revision":rev,"release":!cfg!(debug_assertions),
        "settings":run,"workload":{"seed":SEED,"streams":STREAMS,"batch_values":LEN,
            "interval_us":INTERVAL_US,"compression":"none","monitor_s":5},
        "recording":path, "stats":Stats::default(), "series":[],
        "checks":{"digest":false,"stream_counts":false,"first_last_times":false,"counts":false},
        "integrity":false
    });
    let ok = match dir.and_then(|_| measure(&run, &path, &mut record)) {
        Ok(passed) => passed,
        Err(e) => {
            record["error"] = json!(e.to_string());
            eprintln!("{e}");
            false
        }
    };
    record["integrity"] = json!(ok);
    serde_json::to_writer_pretty(&mut file, &record)?;
    writeln!(file)?;
    println!("mode | rate | generated | written | scanned | losses | stalls | integrity");
    println!(
        "{} | {}x | {} | {} | {} | {} | {} | {}",
        run.mode,
        run.rate_multiplier,
        record["generated"]["samples"],
        record["stats"]["samples_written"],
        record["scanned"]["samples"],
        record["losses"],
        record["stats"]["stalls"],
        ok
    );
    println!("{}", json_path.display());
    Ok(ok)
}

fn main() -> ExitCode {
    match direct() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
