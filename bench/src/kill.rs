//! Process interruption, with the same bounded writer and paced sources as capture.
use crate::{batch, recovery, text, Check, INTERVAL_US, LEN, SEED, STREAMS};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, Error, Write},
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use tracelab_core::{
    capture::{CaptureWriter, Options},
    record::{hooks, scan_prefix, Session},
    samples::Batch,
};

const OPTIONS: Options = Options {
    chunk_size: 1 << 20,
    compression: tracelab_core::samples::Compression::None,
    flush_ms: 250,
    sync_ms: 1000,
    queue_batches: 64,
};
const LOW_US: u32 = 10_000;
static START: OnceLock<Instant> = OnceLock::new();
static DIE: OnceLock<(String, u64)> = OnceLock::new();

fn due(point: &str) -> bool {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    DIE.get()
        .is_some_and(|(phase, n)| phase == point && COUNT.fetch_add(1, Relaxed) + 1 == *n)
}

fn low(i: u64) -> Batch {
    Batch {
        stream: 0,
        first: i,
        start_us: i * u64::from(LOW_US),
        interval_us: LOW_US,
        values: vec![i as f64],
        missing: vec![],
    }
}

pub fn child(
    scenario: &str,
    path: &Path,
    die: Option<&String>,
    settings: Option<&String>,
) -> io::Result<bool> {
    if let Some(arg) = die {
        let (phase, n) = arg
            .split_once(':')
            .ok_or_else(|| Error::other("expected phase:N"))?;
        let n = n.parse::<u64>().map_err(Error::other)?;
        if n == 0 || !matches!(phase, "before-flush" | "after-flush" | "mid-batch") {
            return Err(Error::other("invalid interruption"));
        }
        DIE.set((phase.into(), n)).unwrap();
        hooks::WRITE
            .set(|file, data| {
                if data.starts_with(br#"{"t":"batch","#) && due("mid-batch") {
                    file.write_all(&data[..data.len() / 2]).unwrap();
                    std::process::abort();
                }
            })
            .unwrap();
    }
    hooks::FLUSH
        .set(|after| {
            if after {
                eprintln!("flush {}", START.get().unwrap().elapsed().as_micros());
            }
            if due(if after { "after-flush" } else { "before-flush" }) {
                std::process::abort();
            }
        })
        .unwrap();
    let start = Instant::now();
    START.set(start).unwrap();
    let (mut capture, worker) = CaptureWriter::start(
        path,
        &Session {
            source: scenario.into(),
        },
        settings
            .map(|s| serde_json::from_str(s))
            .transpose()?
            .unwrap_or(OPTIONS),
    )?;
    let counts = Arc::new([const { AtomicU64::new(0) }; STREAMS + 1]);
    let snapshot = counts.clone();
    thread::spawn(move || {
        for tick in 1..=2000 {
            let deadline = start + Duration::from_millis(tick * 10);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            let mut out = io::stdout().lock();
            for (s, count) in snapshot.iter().enumerate() {
                if let Some(i) = count.load(Relaxed).checked_sub(1) {
                    writeln!(out, "accepted {s} {i}").unwrap();
                }
            }
        }
    });
    // Publish on each successful submission too, so a death between heartbeats
    // does not hide a whole batch. Only the child ever writes this pipe.
    let mut submit = |b: Batch| -> io::Result<()> {
        let s = b.stream;
        let n = b.first + b.values.len() as u64;
        capture.submit(b)?;
        let mut out = io::stdout().lock();
        counts[s as usize].store(n, Relaxed);
        writeln!(out, "accepted {s} {}", n - 1)?;
        if scenario == "text" && s == 1 {
            eprintln!("text_submit {}", start.elapsed().as_micros());
        }
        Ok(())
    };
    if scenario == "text" {
        let mut late = Duration::ZERO;
        text::feed(
            text::Input {
                lines_per_sec: 2500,
                block_jitter: false,
            },
            20,
            start,
            submit,
            &mut Check {
                first_stream: 1,
                ..Check::default()
            },
            &mut late,
            &mut json!({}),
        )?;
    } else {
        for tick in 0..2000 {
            let deadline = start + Duration::from_millis(tick * 10);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            if scenario == "low" {
                submit(low(tick))?;
            } else if tick % 10 == 0 {
                for s in 0..STREAMS {
                    submit(batch(s as u16, tick / 10 * LEN))?;
                }
            }
        }
    }
    capture.finish(worker)?;
    Err(Error::other("child survived the interruption deadline"))
}

fn trial(
    dir: &Path,
    scenario: &str,
    delay: u64,
    die: Option<&str>,
    options: Options,
) -> io::Result<Value> {
    let path = dir.join("child.mcap");
    let tmp = path.with_extension("mcap.tmp");
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("kill-child")
        .arg(scenario)
        .arg(&path)
        .arg("--capture")
        .arg(serde_json::to_string(&options)?)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(point) = die {
        cmd.args(["--die-at", point]);
    }
    let start = Instant::now();
    let mut process = cmd.spawn()?;
    let stdout = process.stdout.take().unwrap();
    let progress = thread::spawn(move || -> io::Result<_> {
        let mut accepted = [0; STREAMS + 1];
        let mut input = io::BufReader::new(stdout);
        let mut line = String::new();
        while input.read_line(&mut line)? > 0 {
            if !line.ends_with('\n') {
                break;
            }
            let mut fields = line.split_whitespace();
            if fields.next() != Some("accepted") {
                return Err(Error::other("bad progress line"));
            }
            if let (Some(s), Some(i)) = (fields.next(), fields.next()) {
                let stream = s.parse::<usize>().map_err(Error::other)?;
                accepted[stream] = i.parse::<u64>().map_err(Error::other)? + 1;
            }
            line.clear();
        }
        Ok(accepted)
    });
    if die.is_none() {
        thread::sleep(Duration::from_micros(delay).saturating_sub(start.elapsed()));
        process.kill()?;
    }
    let output = process.wait_with_output()?;
    let elapsed = start.elapsed().as_micros();
    let accepted = progress
        .join()
        .map_err(|_| Error::other("progress reader failed"))??;
    let trace = String::from_utf8_lossy(&output.stderr);
    let signal = output.status.signal();
    if signal != Some(if die.is_some() { 6 } else { 9 }) {
        return Err(Error::other(format!(
            "child exited with {}: {trace}",
            output.status
        )));
    }
    let mut recovered = [0; STREAMS + 1];
    let mut exact = true;
    let prefix = scan_prefix(&tmp, |b| {
        let s = b.stream as usize;
        if s >= recovered.len() {
            exact = false;
            return;
        }
        exact &= match scenario {
            "low" => *b == low(b.first),
            "text" => {
                (1..=4).contains(&s)
                    && b.interval_us == 1600
                    && b.start_us == (4 * b.first + s as u64 - 1) * 400
                    && b.missing.is_empty()
                    && b.values.iter().enumerate().all(|(i, v)| {
                        *v == ((b.first + i as u64) * 4 + s as u64 - 1) as f64 / 100.0
                    })
            }
            _ => s < STREAMS && *b == batch(b.stream, b.first),
        };
        recovered[s] += b.values.len() as u64;
    })?;
    let file_bytes = tmp.metadata()?.len();
    fs::remove_file(tmp)?;
    let (ids, us) = match scenario {
        "text" => (1..5, text::INTERVAL_US),
        "low" => (0..1, u64::from(LOW_US)),
        _ => (0..4, u64::from(INTERVAL_US)),
    };
    let mut streams = vec![];
    for s in ids {
        let lost = accepted[s] as i64 - recovered[s] as i64;
        exact &= lost >= 0 && accepted[s] > 0;
        streams.push(json!({"stream":s,"accepted_last":accepted[s].checked_sub(1),
            "recovered_last":recovered[s].checked_sub(1),"loss_samples":lost,"loss_ms":lost as f64*us as f64/1000.0}));
    }
    let last = |name: &str| {
        trace
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix(name)?.parse::<u64>().ok())
    };
    Ok(
        json!({"offset_us":die.is_none().then_some(delay),"die_at":die,"signal":signal,"elapsed_us":elapsed,
        "file_bytes":file_bytes,"prefix":prefix,"streams":streams,"last_flush_us":last("flush "),
        "last_text_submit_us":last("text_submit "),"integrity":exact && !prefix.complete}),
    )
}

pub fn run() -> io::Result<bool> {
    let mut ok = true;
    for group in [
        "direct",
        "text",
        "low",
        "before-flush",
        "after-flush",
        "mid-batch",
    ] {
        let forced = group.contains('-');
        let scenario = if forced { "direct" } else { group };
        let n = if forced { 5 } else { 30 };
        ok &= recovery::experiment(
            "0b.2",
            &format!("kill-{group}"),
            json!({"capture":OPTIONS,"compression":"none",
            "scenario":scenario,"seed":SEED,"trials":n,"progress_ms":10,"goal_ms":500,
            "samples_per_second":match scenario{"low"=>100,"text"=>2500,_=>50000}}),
            |dir, report| trials(dir, report, group, n, OPTIONS),
        )?;
    }
    Ok(ok)
}

pub fn trials(
    dir: &Path,
    report: &mut Value,
    group: &str,
    n: usize,
    options: Options,
) -> io::Result<bool> {
    let forced = group.contains('-');
    let scenario = if forced { "direct" } else { group };

    let mut seed = SEED;
    let mut maxima = Vec::new();
    let mut good = true;
    for i in 0..n {
        let delay = 3_000_000 + text::draw(&mut seed) % 9_000_001;
        let k = if group == "mid-batch" {
            46 + i * 4
        } else {
            5 + i
        };
        let point = forced.then(|| format!("{group}:{k}"));
        let started = crate::linux::command("date", &["-u", "+%FT%TZ"]);
        let machine = crate::linux::machine(dir);
        let mut row = match trial(dir, scenario, delay, point.as_deref(), options) {
            Ok(row) => row,
            Err(e) => {
                report["runs"].as_array_mut().unwrap().push(json!({"started_utc":started,"machine":machine,
                "offset_us":(!forced).then_some(delay),"die_at":point,"error":e.to_string(),"integrity":false}));
                return Err(e);
            }
        };
        row["started_utc"] = json!(started);
        row["machine"] = machine;
        good &= row["integrity"] == true;
        let loss = row["streams"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["loss_ms"].as_f64().unwrap())
            .fold(0.0, f64::max);
        maxima.push(loss);
        report["runs"].as_array_mut().unwrap().push(row);
        println!("{group} {}/{n}  worst stream {loss} ms", i + 1);
    }
    maxima.sort_by(f64::total_cmp);
    let summary = json!({"median":(maxima[(n-1)/2]+maxima[n/2])/2.0,"p95":maxima[(95*n).div_ceil(100)-1],"worst":maxima[n-1]});
    println!("{group} loss ms {summary}");
    report["max_stream_loss_ms"] = summary;
    Ok(good)
}
