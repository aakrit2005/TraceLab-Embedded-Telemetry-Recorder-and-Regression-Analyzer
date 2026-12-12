mod kill;
mod matrix;
mod query;
mod recovery;
mod text;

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
use tracelab_bench::linux;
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
    first_stream: u16,
    batches: u64,
    streams: [Stream; STREAMS],
    samples: u64,
    digest: Digest,
}

impl Check {
    fn add(&mut self, b: &Batch) -> io::Result<()> {
        let s = self
            .streams
            .get_mut(b.stream.wrapping_sub(self.first_stream) as usize)
            .ok_or_else(|| io::Error::other("unknown stream"))?;
        self.digest.update(b)?;
        let len = b.values.len() as u64;
        self.batches += 1;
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
    #[serde(flatten)]
    text: Option<text::Input>,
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
    let planned = match run.text {
        Some(input) => input.lines(run.seconds)?,
        None => groups * LEN * STREAMS as u64,
    };
    report["planned_samples"] = json!(planned);
    let session = Session {
        source: match run.text {
            Some(t) => format!(
                "text {} lines/s jitter={} seed={SEED}",
                t.lines_per_sec, t.block_jitter
            ),
            None => format!("direct {} {}x seed={SEED}", run.mode, run.rate_multiplier),
        },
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
    let first_stream = u16::from(run.text.is_some());
    let mut generated = Check {
        first_stream,
        ..Check::default()
    };
    let mut late = Duration::ZERO;
    let mut error = None;
    let seconds = run.seconds;
    let (stop, rx) = mpsc::channel();
    let ticks = linux::cpu_ticks()?;
    let start = Instant::now();
    let monitor = thread::spawn(move || linux::monitor(start, rx, hz as f64, seconds));
    if let Some(input) = run.text {
        error = text::feed(
            input,
            seconds,
            start,
            |b| capture.submit(b),
            &mut generated,
            &mut late,
            report,
        )
        .err()
        .map(|e| e.to_string());
    } else {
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
    let cpu_finish = (linux::cpu_ticks()? - ticks) as f64 / hz as f64;
    report["cpu_s_through_finish"] = json!(cpu_finish);
    if generated.samples > 0 {
        report["cpu_s_per_million"] = json!(cpu_finish * 1e6 / generated.samples as f64);
    }
    report["stats"] = json!(stats);
    report["generated"] = generated.report();
    report["max_lateness_us"] = json!(late.as_micros());
    report["last_submission_s"] = json!(submitted.as_secs_f64());
    report["capture_s"] = json!(elapsed.as_secs_f64());
    report["through_finish_s"] = json!(finished.as_secs_f64());
    report["written_per_s_through_finish"] =
        json!(stats.samples_written as f64 / finished.as_secs_f64());
    let series = series?;
    let cpu = linux::cpu_seconds(&series);
    report["cpu_seconds"] = json!(cpu);
    if run.text.is_some() && generated.samples > 0 {
        report["cpu_us_per_line"] = json!(1e6 * cpu / generated.samples as f64);
        if let Some(bytes) = report["wire_bytes"].as_u64() {
            report["elapsed_bytes_per_s"] = json!(bytes as f64 / elapsed.as_secs_f64());
        }
    }
    report["series"] = json!(series);
    report["losses"] = json!(generated.samples);
    if let Some(e) = stats.error.or(error) {
        return Err(io::Error::other(e));
    }

    let size = path.metadata()?.len();
    report["file_bytes"] = json!(size);
    report["bytes_per_sample"] = json!(size as f64 / generated.samples as f64);
    let mut scanned = Check {
        first_stream,
        ..Check::default()
    };
    let before = Instant::now();
    let result = scan_samples(path, |b| scanned.add(b));
    report["scan_s"] = json!(before.elapsed().as_secs_f64());
    report["scanned"] = scanned.report();
    report["losses"] = json!(generated.samples as i64 - scanned.samples as i64);
    let windows = if run.text.is_some() && result.is_ok() {
        text::windows(path, planned, report)
    } else {
        Ok(())
    };
    if !run.keep {
        fs::remove_file(path)?;
    }
    let summary = result?;
    windows?;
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
                && stats.batches_written == generated.batches
                && summary.batches == stats.batches_written
                && summary.missing == 0,
        ),
    ];
    for (k, v) in checks {
        report["checks"][k] = json!(v);
    }
    Ok(report["checks"]
        .as_object()
        .unwrap()
        .values()
        .all(|v| v == true))
}

fn execute() -> io::Result<bool> {
    let number = |name| {
        Arg::new(name)
            .long(name)
            .value_parser(value_parser!(u64).range(1..))
    };
    let common = |name| {
        Command::new(name)
            .arg(number("seconds").required(true))
            .arg(number("chunk-size").default_value("1048576"))
            .arg(number("flush-ms").default_value("250"))
            .arg(Arg::new("keep").long("keep").action(ArgAction::SetTrue))
    };
    let args = Command::new("tracelab-bench")
        .subcommand_required(true)
        .subcommand(
            common("direct")
                .arg(
                    Arg::new("mode")
                        .long("mode")
                        .value_parser(["paced", "flood"])
                        .default_value("paced"),
                )
                .arg(number("rate-multiplier").default_value("1"))
                .arg(
                    Arg::new("out-dir")
                        .long("out-dir")
                        .value_parser(value_parser!(PathBuf))
                        .default_value("target/bench"),
                ),
        )
        .subcommand(
            common("text")
                .arg(number("lines-per-sec").default_value("2500"))
                .arg(
                    Arg::new("block-jitter")
                        .long("block-jitter")
                        .action(ArgAction::SetTrue),
                ),
        )
        .subcommand(
            Command::new("recover")
                .arg(
                    Arg::new("src")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("dst")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                ),
        )
        .subcommand(Command::new("recover-matrix"))
        .subcommand(Command::new("kill-run"))
        .subcommand(Command::new("matrix"))
        .subcommand(
            Command::new("query-window").arg(
                Arg::new("file")
                    .required(true)
                    .value_parser(value_parser!(PathBuf)),
            ),
        )
        .subcommand(
            Command::new("seek")
                .arg(
                    Arg::new("file")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(number("windows").default_value("100"))
                .arg(
                    Arg::new("seed")
                        .long("seed")
                        .value_parser(value_parser!(u64))
                        .default_value("42"),
                ),
        )
        .subcommand(
            Command::new("kill-child")
                .hide(true)
                .arg(
                    Arg::new("scenario")
                        .required(true)
                        .value_parser(["direct", "text", "low"]),
                )
                .arg(
                    Arg::new("out")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(Arg::new("capture").long("capture"))
                .arg(Arg::new("die-at").long("die-at")),
        )
        .get_matches();
    let (cmd, args) = args.subcommand().unwrap();
    let path = |key| args.get_one::<PathBuf>(key).unwrap().as_path();
    let number = |name| *args.get_one::<u64>(name).unwrap();
    match cmd {
        "matrix" => return matrix::run(),
        "query-window" => return query::run(path("file")),
        "seek" => {
            return matrix::seek(
                path("file"),
                number("windows"),
                number("seed"),
                "seek",
                None,
            )
            .map(|_| true)
        }
        "recover" => {
            println!("{}", recovery::recover(path("src"), path("dst"))?);
            return Ok(true);
        }
        "recover-matrix" => return recovery::matrix(),
        "kill-run" => return kill::run(),
        "kill-child" => {
            return kill::child(
                args.get_one::<String>("scenario").unwrap(),
                path("out"),
                args.get_one::<String>("die-at"),
                args.get_one::<String>("capture"),
            )
        }
        _ => {}
    }
    let mut run = Run {
        seconds: number("seconds"),
        mode: cmd.into(),
        rate_multiplier: 1,
        keep: args.get_flag("keep"),
        text: None,
        capture: Options {
            chunk_size: number("chunk-size"),
            compression: tracelab_core::samples::Compression::None,
            flush_ms: number("flush-ms"),
            sync_ms: 1000,
            queue_batches: 64,
        },
    };
    let rev = linux::command("git", &["rev-parse", "HEAD"]);
    let (out, base, step, workload) = if cmd == "text" {
        let input = text::Input {
            lines_per_sec: number("lines-per-sec"),
            block_jitter: args.get_flag("block-jitter"),
        };
        run.text = Some(input);
        let split = if input.block_jitter {
            "jitter"
        } else {
            "plain"
        };
        (
            Path::new("target/bench"),
            format!(
                "text-{split}-{}lps-{}s-{:.12}",
                input.lines_per_sec, run.seconds, rev
            ),
            "0b.1c",
            json!({"seed":SEED,"streams":STREAMS,"first_stream":1,"interval_us":text::INTERVAL_US,"emission_ms":10,"compression":"none","monitor_s":5}),
        )
    } else {
        run.mode = args.get_one::<String>("mode").unwrap().clone();
        run.rate_multiplier = number("rate-multiplier");
        (
            args.get_one::<PathBuf>("out-dir").unwrap().as_path(),
            format!("direct-{}-{}x-{:.12}", run.mode, run.rate_multiplier, rev),
            "0b.1b",
            json!({"seed":SEED,"streams":STREAMS,"batch_values":LEN,"interval_us":INTERVAL_US,"compression":"none","monitor_s":5}),
        )
    };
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
        "step":step,"started_utc":linux::command("date",&["-u","+%FT%TZ"]),
        "machine":linux::machine(out),"git_revision":rev,"release":!cfg!(debug_assertions),
        "settings":run,"workload":workload,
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
    if run.text.is_some() {
        println!("bytes/line | bytes/s | CPU us/line | peak blocks | peak batches | lost lines | diagnostics");
        println!(
            "{} | {} | {} | {} | {} | {} | {}",
            record["bytes_per_line"],
            record["wire_bytes_per_s"],
            record["cpu_us_per_line"],
            record["blocks"]["queue_high_water"],
            record["stats"]["queue_high_water"],
            record["ingest"]["lost_lines"],
            record["ingest"]["diagnostics"]
        );
    }
    println!("{}", json_path.display());
    Ok(ok)
}

fn main() -> ExitCode {
    match execute() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
