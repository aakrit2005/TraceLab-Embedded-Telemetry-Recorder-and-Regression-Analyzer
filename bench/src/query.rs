use crate::{
    matrix::distribution, recovery::experiment, text::draw, Check, INTERVAL_US, SEED, STREAMS,
};
use serde_json::json;
use std::{io, path::Path, time::Instant};
use tracelab_bench::frame::{query, MAX_POINTS, WIDTH_US};
use tracelab_core::{capture::Options, samples::scan_samples};

pub fn run(file: &Path) -> io::Result<bool> {
    let settings = json!({"file":file,"capture":Options::default(),"seed":SEED,"windows":100,
        "streams":STREAMS,"width_us":WIDTH_US,"max_points":MAX_POINTS,"frame_version":1,
        "warmup":"full scan","source":"direct --seconds 300 --keep"});
    experiment("0b.4", "query-window", settings, |_, report| {
        let mut check = Check::default();
        let summary = scan_samples(file, |b| check.add(b))?;
        report["scanned"] = check.report();
        if summary.samples != 15_000_000
            || summary.missing != 0
            || check.streams.iter().any(|s| {
                s.samples != 3_750_000 || s.first_us != Some(0) || s.last_us != Some(299_999_920)
            })
        {
            return Err(io::Error::other("expected 300 seconds of direct capture"));
        }

        let mut seed = SEED;
        let mut requests = Vec::new();
        let mut whole = Vec::new();
        let mut encoded = Vec::new();
        let mut rows = Vec::new();
        let mut bytes = 0;
        for _ in 0..100 {
            // Same starts as 0b.3, whose last indexed batch starts at 299.9 s.
            let start = draw(&mut seed) % (299_900_000 - WIDTH_US + 1);
            let mut times = [0; STREAMS];
            let before = Instant::now();
            for (stream, ns) in times.iter_mut().enumerate() {
                let frame = query(
                    file,
                    requests.len() as u32,
                    stream as u16,
                    start,
                    start + WIDTH_US,
                    MAX_POINTS,
                )?;
                bytes = frame.bytes.len();
                if frame.input_points != (WIDTH_US / u64::from(INTERVAL_US)) as usize
                    || bytes != 32 + 13 * MAX_POINTS
                {
                    return Err(io::Error::other("unexpected sample or frame size"));
                }
                *ns = frame.core_ns;
                requests.push(*ns);
            }
            let wall = before.elapsed().as_nanos() as u64;
            let total = times.iter().sum::<u64>();
            whole.push(total);
            encoded.push(wall);
            rows.push(json!([start, times, total, wall]));
        }
        report["columns"] = json!([
            "start_us",
            "stream_core_ns",
            "four_stream_core_ns",
            "four_stream_with_encoding_ns"
        ]);
        report["rows"] = json!(rows);
        report["core_query_ms"] = distribution(requests);
        report["four_stream_core_ms"] = distribution(whole);
        report["four_stream_with_encoding_ms"] = distribution(encoded);
        report["bytes_per_frame"] = json!(bytes);
        report["bytes_per_four_plots"] = json!(bytes * STREAMS);
        println!(
            "Core ms per request {}  four streams {}  bytes/frame {}",
            report["core_query_ms"], report["four_stream_core_ms"], report["bytes_per_frame"]
        );
        Ok(true)
    })
}
