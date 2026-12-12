//! Compare the specified storage settings on the same direct workload.
use crate::{kill, measure, recovery::experiment, text::draw, Run, SEED, STREAMS};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{self, Error},
    path::Path,
    process::Command,
    time::Instant,
};
use tracelab_bench::frame::WIDTH_US as WIDTH;
use tracelab_core::{
    capture::{Compression, Options},
    record::hooks,
    samples::{read_samples_window, scan_samples},
};

const KILLS: usize = 20;

pub(crate) fn distribution(mut times: Vec<u64>) -> Value {
    times.sort_unstable();
    let at = |p: usize| times[(times.len() * p).div_ceil(100) - 1] as f64 / 1e6;
    json!({"p50":at(50),"p95":at(95),"max":at(100)})
}

pub fn seek(
    path: &Path,
    windows: u64,
    seed: u64,
    name: &str,
    capture: Option<Options>,
) -> io::Result<f64> {
    println!(
        "Manual cold-cache command (not executed): sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'"
    );
    // Recover writer settings for a standalone replay of a retained matrix file.
    let capture = capture.or_else(|| {
        let file = path.file_name()?;
        let json_path = Path::new("evidence/0b").join(file).with_extension("json");
        let run: Value = serde_json::from_reader(File::open(json_path).ok()?).ok()?;
        serde_json::from_value::<Options>(run["settings"]["capture"].clone()).ok()
    });
    let settings = json!({"file":path,"capture":capture,"windows":windows,"width_us":WIDTH,"seed":seed,"streams":STREAMS});
    let mut p95 = 0.0;
    experiment("0b.3", name, settings, |_, report| {
        let t = Instant::now();
        let file = File::open(path)?;
        report["first_open_us"] = json!(t.elapsed().as_secs_f64() * 1e6);
        report["file_bytes"] = json!(file.metadata()?.len());
        drop(file);
        let t = Instant::now();
        let first = read_samples_window(path, 0, 0, WIDTH)?;
        report["first_indexed_read_ms"] = json!(t.elapsed().as_secs_f64() * 1000.0);
        drop(first);
        let (chunks, last) = hooks::INDEX.get();
        println!(
            "First open {} µs, first indexed read {} ms",
            report["first_open_us"], report["first_indexed_read_ms"]
        );
        report["first_read_chunks"] = json!(chunks);
        report["last_indexed_us"] = json!(last);
        report["columns"] = json!([
            "start_us",
            "whole_ns",
            "stream0_ns",
            "stream1_ns",
            "stream2_ns",
            "stream3_ns",
            "chunk_visits"
        ]);
        for pass in ["initial", "warm"] {
            if pass == "warm" {
                let t = Instant::now();
                let scan = scan_samples(path, |_| Ok(()))?;
                report["full_scan_s"] = json!(t.elapsed().as_secs_f64());
                report["scan_samples"] = json!(scan.samples);
            }
            let mut rng = seed;
            let mut rows = Vec::new();
            for _ in 0..windows {
                let start = draw(&mut rng) % (last.saturating_sub(WIDTH) + 1);
                let mut row = [start, 0, 0, 0, 0, 0, 0];
                let whole = Instant::now();
                for s in 0..STREAMS {
                    let t = Instant::now();
                    let data = read_samples_window(path, s as u16, start, start + WIDTH)?;
                    row[2 + s] = t.elapsed().as_nanos() as u64;
                    row[6] += hooks::INDEX.get().0 as u64;
                    if capture.is_some()
                        && (data.len() != 125000
                            || data[0].0 != start.div_ceil(80) * 80
                            || data.last().unwrap().0 != data[0].0 + WIDTH - 80)
                    {
                        return Err(Error::other("incorrect direct seek window"));
                    }
                }
                row[1] = whole.elapsed().as_nanos() as u64;
                rows.push(row);
            }
            let whole = distribution(rows.iter().map(|r| r[1]).collect());
            p95 = whole["p95"].as_f64().unwrap();
            let stream = distribution(rows.iter().map(|r| r[2]).collect());
            let avg = rows.iter().map(|r| r[6]).sum::<u64>() as f64 / windows as f64;
            println!("{pass} {name}  whole ms {whole}  stream 0 ms {stream}  chunk visits {avg}");
            report[pass] = json!({"whole_ms":whole,"stream0_ms":stream,
              "individual_read_ms":distribution(rows.iter().flat_map(|r|r[2..6].iter().copied()).collect()),
              "mean_chunk_visits":avg,"mean_distinct_chunks":avg/4.0,"rows":rows});
        }
        Ok(true)
    })?;
    Ok(p95)
}

fn crash(name: &str, capture: Options) -> io::Result<f64> {
    let mut worst = 0.0;
    let passed = experiment(
        "0b.3",
        &format!("crash-{name}"),
        json!({"capture":capture,"scenario":"direct","seed":SEED,
        "trials":KILLS,"progress_ms":10,"samples_per_second":50000,"goal_ms":500}),
        |dir, report| {
            let ok = kill::trials(dir, report, "direct", KILLS, capture)?;
            worst = report["max_stream_loss_ms"]["worst"].as_f64().unwrap();
            Ok(ok)
        },
    )?;
    if !passed {
        return Err(Error::other("crash integrity failed"));
    }
    Ok(worst)
}

pub fn run() -> io::Result<bool> {
    let mut configs = Vec::new();
    for kib in [256, 2048] {
        for (codec, compression) in [
            ("none", Compression::None),
            #[cfg(feature = "lz4")]
            ("lz4", Compression::Lz4),
            #[cfg(feature = "zstd")]
            ("zstd", Compression::Zstd),
        ] {
            let name = format!("{kib}k-{codec}");
            let capture = Options {
                chunk_size: kib * 1024,
                compression,
                flush_ms: 250,
                sync_ms: 1000,
                queue_batches: 64,
            };
            let run = Run {
                mode: "flood".into(),
                seconds: 300,
                rate_multiplier: 1,
                capture,
                keep: true,
                text: None,
            };
            println!("Starting {name}");
            let passed = experiment(
                "0b.3",
                &format!("matrix-{name}"),
                json!(run),
                |_, report| {
                    let file = Path::new(report["evidence"].as_str().unwrap())
                        .file_name()
                        .unwrap();
                    let path = Path::new("target/bench").join(file).with_extension("mcap");
                    report["recording"] = json!(path);
                    report["workload"] = json!({"seed":SEED,"streams":4,"samples_per_second":50000,"batch_values":1250,"interval_us":80});
                    if !measure(&run, &path, report)? {
                        return Ok(false);
                    }
                    let p95 = seek(&path, 100, SEED, &format!("seek-{name}"), Some(capture))?;
                    report["warm_seek_p95_ms"] = json!(p95);
                    let python = Command::new("python3")
                        .args(["-c", include_str!("../check_mcap.py")])
                        .arg(&path)
                        .arg(codec)
                        .output()?;
                    if !python.status.success() {
                        return Err(Error::other(
                            String::from_utf8_lossy(&python.stderr).to_string(),
                        ));
                    }
                    report["python"] = serde_json::from_slice(&python.stdout)?;
                    let bytes = report["file_bytes"].as_u64().unwrap();
                    let cpu = report["cpu_s_per_million"].as_f64().unwrap();
                    let rate = report["written_per_s_through_finish"].as_f64().unwrap();
                    println!(
                        "{name} {rate:.0} samples/s {cpu:.4} CPU s/M {bytes} bytes p95 {p95:.3} ms"
                    );
                    configs.push((name.clone(), capture, bytes, cpu, rate, p95));
                    Ok(true)
                },
            )?;
            if !passed {
                return Ok(false);
            }
        }
    }
    let mut eligible = Vec::new();
    for (name, capture, bytes, cpu, rate, p95) in configs {
        let loss = crash(&name, capture)?;
        if rate >= 50000. && p95 < 100. && loss <= 500. {
            eligible.push((bytes, cpu, name, capture, loss));
        }
    }
    let Some((_, _, name, capture, baseline_loss)) = eligible
        .into_iter()
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
    else {
        println!("No configuration meets all targets");
        return Ok(false);
    };
    println!("Smallest qualifying file: {name}");
    for ms in [100, 250, 1000] {
        let capture = Options {
            flush_ms: ms,
            ..capture
        };
        let label = format!("{name}-{ms}ms");
        // Reuse the identical 20 paired trials for the 250 ms baseline.
        let loss = if ms == 250 {
            baseline_loss
        } else {
            crash(&label, capture)?
        };
        let run = Run {
            mode: "paced".into(),
            seconds: 60,
            rate_multiplier: 1,
            capture,
            keep: false,
            text: None,
        };
        let ok = experiment("0b.3", &format!("flush-{label}"), json!(run), |dir, r| {
            r["worst_loss_ms"] = json!(loss);
            r["seed"] = json!(SEED);
            let ok = measure(&run, &dir.join("capture.mcap"), r)?;
            println!(
                "{label} worst {loss} ms  sync mean {} us  CPU {} s",
                r["stats"]["sync_mean_us"], r["cpu_s_through_finish"]
            );
            Ok(ok)
        })?;
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_rank_in_milliseconds() {
        let numbers = (1..=100).rev().map(|n| n * 1_000_000).collect();
        assert_eq!(
            distribution(numbers),
            json!({"p50":50.0,"p95":95.0,"max":100.0})
        );
    }
}
