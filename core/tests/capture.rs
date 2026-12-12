use std::{
    env, fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use tracelab_core::{
    capture::{CaptureWriter, Options},
    record::Session,
    samples::{scan_samples, Batch, Digest, ScanSummary},
};

struct Output(PathBuf);
impl Drop for Output {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(self.0.with_extension("mcap.tmp"));
    }
}

fn setup(name: &str, flush_ms: u64) -> (Output, Session, Options) {
    let path = env::temp_dir().join(format!(
        "tracelab-capture-{name}-{}.mcap",
        std::process::id()
    ));
    (
        Output(path),
        Session {
            source: name.into(),
        },
        Options {
            chunk_size: 1024 * 1024,
            compression: tracelab_core::samples::Compression::None,
            flush_ms,
            sync_ms: 100,
            queue_batches: 2,
        },
    )
}

fn batch(stream: u16, first: u64) -> Batch {
    Batch {
        stream,
        first,
        start_us: first * 80,
        interval_us: 80,
        values: vec![stream as f64; 1250],
        missing: vec![],
    }
}

#[test]
fn flood_drains_and_verifies_two_seconds() {
    let (out, session, options) = setup("flood", 20);
    let (mut handle, worker) = CaptureWriter::start(&out.0, &session, options).unwrap();
    let mut expected = Digest::new();
    for i in 0..20 {
        for stream in 0..2 {
            let b = batch(stream, i * 1250);
            expected.update(&b).unwrap();
            handle.submit(b).unwrap();
        }
    }
    let stats = handle.finish(worker).unwrap();
    assert_eq!((stats.batches_written, stats.samples_written), (40, 50_000));
    assert_eq!(stats.last_accepted, Some((1, 23750)));
    assert_eq!(stats.write_errors, 0);
    assert!((1..=2).contains(&stats.queue_high_water));
    assert!(stats.flushes > 0);
    let mut actual = Digest::new();
    let mut counts = [0; 2];
    let result = scan_samples(&out.0, |b| {
        counts[b.stream as usize] += b.values.len();
        actual.update(b)
    })
    .unwrap();
    assert_eq!(
        result,
        ScanSummary {
            batches: 40,
            samples: 50000,
            missing: 0
        }
    );
    assert_eq!(counts, [25000, 25000]);
    assert_eq!(actual.finish(), expected.finish());
}

#[test]
fn quiet_source_flushes_once_and_keeps_syncing() {
    let (out, session, options) = setup("quiet", 50);
    let (mut handle, worker) = CaptureWriter::start(&out.0, &session, options).unwrap();
    handle.submit(batch(0, 0)).unwrap();
    thread::sleep(Duration::from_millis(300));
    handle.submit(batch(0, 1250)).unwrap();
    let stats = handle.finish(worker).unwrap();
    assert_eq!(stats.flushes, 2);
    assert!(stats.syncs >= 2);
    assert_eq!(stats.write_errors, 0);
}

#[test]
fn failed_writer_reports_the_error_and_last_accepted_batch() {
    let (out, session, options) = setup("failure", 20);
    let (mut handle, worker) = CaptureWriter::start(&out.0, &session, options).unwrap();
    handle.submit(batch(0, 0)).unwrap();
    handle.submit(batch(0, 1251)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !worker.is_finished() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let error = handle.submit(batch(1, 0)).unwrap_err();
    assert_eq!(error.to_string(), "non-contiguous sample index");
    let stats = handle.finish(worker).unwrap();
    assert_eq!(stats.batches_accepted, 2);
    assert_eq!(stats.last_accepted, Some((0, 1251)));
    assert_eq!(stats.batches_written, 1);
    assert_eq!(stats.write_errors, 1);
    assert_eq!(stats.error, Some(error.to_string()));
    assert!(!out.0.exists() && !out.0.with_extension("mcap.tmp").exists());
}
