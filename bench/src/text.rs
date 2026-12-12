use crate::{Check, SEED, STREAMS};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{sync_channel, Receiver},
    },
    thread,
    time::{Duration, Instant},
};
use tracelab_core::{
    samples::{read_samples_window, Batch, RegularBatcher},
    Kind, Parser,
};

const BLOCKS: usize = 64;
const TICK_US: u64 = 400;
pub const INTERVAL_US: u64 = TICK_US * STREAMS as u64;

#[derive(Clone, Copy, Serialize)]
pub struct Input {
    pub lines_per_sec: u64,
    pub block_jitter: bool,
}

impl Input {
    pub fn lines(self, seconds: u64) -> io::Result<u64> {
        seconds
            .checked_mul(self.lines_per_sec)
            .filter(|&n| n > 0 && n - 1 <= u64::from(u32::MAX) / TICK_US)
            .ok_or_else(|| io::Error::other("line count would wrap tick_us"))
    }
}

pub fn draw(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    *seed >> 16
}

#[derive(Default, Serialize)]
struct Ingest {
    lost_lines: u64,
    sequence_errors: u64,
    diagnostics: usize,
    dropped_diagnostics: u64,
}

fn ingest(
    rx: Receiver<(u64, Vec<u8>)>,
    received: &AtomicU64,
    mut submit: impl FnMut(Batch) -> io::Result<()> + Send,
    start: Instant,
    total: u64,
) -> io::Result<Ingest> {
    let mut parser = Parser::new();
    let mut batches = RegularBatcher::new();
    let mut counts = Ingest::default();
    let mut next = 0;
    for (host, bytes) in rx {
        received.fetch_add(1, Relaxed);
        let mut result = Ok(());
        parser.push(host, &bytes, &mut |raw| {
            if result.is_err() {
                return;
            }
            let (Some(seq), Some(tick), Kind::Reading { id, celsius }) =
                (raw.seq, raw.tick_us, raw.kind)
            else {
                result = Err(io::Error::other("expected reading"));
                return;
            };
            if !(1..=STREAMS as u32).contains(&id) {
                result = Err(io::Error::other("unexpected stream"));
                return;
            }
            let seq = u64::from(seq);
            if seq != next {
                counts.sequence_errors += 1;
                counts.lost_lines += seq.saturating_sub(next);
            }
            next = next.max(seq + 1);
            if let Some(batch) = batches.push(id as u16, u64::from(tick), celsius) {
                result = submit(batch);
            }
        });
        result?;
    }
    let (diagnostics, dropped) = parser.finish(start.elapsed().as_micros() as u64);
    counts.diagnostics = diagnostics.len();
    counts.dropped_diagnostics = dropped;
    counts.lost_lines += total.saturating_sub(next);
    for batch in batches.flush() {
        submit(batch)?;
    }
    Ok(counts)
}

pub fn feed(
    input: Input,
    seconds: u64,
    start: Instant,
    submit: impl FnMut(Batch) -> io::Result<()> + Send,
    generated: &mut Check,
    late: &mut Duration,
    report: &mut Value,
) -> io::Result<()> {
    let total = input.lines(seconds)?;
    let received = AtomicU64::new(0);
    let mut blocks = 0u64;
    let mut high_water = 0;
    let mut wire_bytes = 0u64;
    let mut seed = SEED;
    let mut k = 0;
    // Build the source digest from the original numbers before any decoding.
    let mut source = RegularBatcher::new();
    let counts = thread::scope(|scope| -> io::Result<Ingest> {
        let (tx, rx) = sync_channel(BLOCKS);
        let worker = scope.spawn(|| ingest(rx, &received, submit, start, total));
        for slot in 1..=seconds * 100 {
            let deadline = start + Duration::from_millis(slot * 10);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            *late = (*late).max(deadline.elapsed());
            let mut bytes = Vec::new();
            while k < slot * input.lines_per_sec / 100 {
                let stream = (k % STREAMS as u64 + 1) as u16;
                let tick = k * TICK_US;
                if let Some(batch) = source.push(stream, tick, k as f64 / 100.0) {
                    generated.add(&batch)?;
                }
                writeln!(
                    bytes,
                    "{k},{tick},READING,{stream},{}.{:02}",
                    k / 100,
                    k % 100
                )?;
                k += 1;
            }
            let host = start.elapsed().as_micros() as u64;
            wire_bytes += bytes.len() as u64;
            let mut rest = bytes.as_slice();
            while !rest.is_empty() {
                let n = if input.block_jitter {
                    rest.len().min((draw(&mut seed) % 512 + 1) as usize)
                } else {
                    rest.len()
                };
                tx.send((host, rest[..n].to_vec()))
                    .map_err(|_| io::Error::other("ingest stopped"))?;
                blocks += 1;
                high_water =
                    high_water.max((blocks - received.load(Relaxed)).clamp(1, BLOCKS as u64));
                rest = &rest[n..];
            }
        }
        drop(tx);
        worker
            .join()
            .map_err(|_| io::Error::other("ingest thread panicked"))?
    })?;
    for batch in source.flush() {
        generated.add(&batch)?;
    }
    report["ingest"] = json!(counts);
    report["blocks"] = json!({"count":blocks,"capacity":BLOCKS,"queue_high_water":high_water});
    report["wire_bytes"] = json!(wire_bytes);
    report["bytes_per_line"] = json!(wire_bytes as f64 / total as f64);
    report["wire_bytes_per_s"] = json!(wire_bytes as f64 / seconds as f64);
    report["checks"]["sequence"] = json!(counts.sequence_errors == 0 && counts.lost_lines == 0);
    report["checks"]["diagnostics"] =
        json!(counts.diagnostics == 0 && counts.dropped_diagnostics == 0);
    Ok(())
}

// Pick a real line, then start less than one stream interval before it. The
// oracle uses only line numbers, independent of both the parser and batcher.
pub fn windows(path: &Path, lines: u64, report: &mut Value) -> io::Result<()> {
    let mut seed = SEED;
    let mut spots = Vec::new();
    for _ in 0..20 {
        let k = draw(&mut seed) % lines;
        let stream = (k % STREAMS as u64 + 1) as u16;
        let t = k * TICK_US;
        let start = t.saturating_sub(draw(&mut seed) % INTERVAL_US);
        let end = t + 1 + draw(&mut seed) % 2_000_000;
        let expected = (k..lines)
            .step_by(STREAMS)
            .take_while(|i| i * TICK_US < end)
            .map(|i| (i * TICK_US, Some(i as f64 / 100.0)));
        let found = read_samples_window(path, stream, start, end)?;
        let ok = found.iter().copied().eq(expected);
        spots.push(
            json!({"stream":stream,"start_us":start,"end_us":end,"samples":found.len(),"ok":ok}),
        );
    }
    report["checks"]["windows"] = json!(spots.iter().all(|s| s["ok"] == true));
    report["windows"] = Value::Array(spots);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_tick_wrap_before_starting_capture() {
        let mut input = Input {
            lines_per_sec: 10_737_419,
            block_jitter: false,
        };
        assert_eq!(input.lines(1).unwrap(), 10_737_419);
        input.lines_per_sec += 1;
        assert!(input.lines(1).is_err());
        assert!(input.lines(u64::MAX).is_err());
    }
}
