//! Single producer, bounded queue, one writer thread.
pub use crate::samples::Compression;
use crate::{
    record::Session,
    samples::{Batch, SampleWriter},
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{self, RecvTimeoutError, SyncSender, TrySendError},
        Arc, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Options {
    pub chunk_size: u64,
    pub compression: Compression,
    pub flush_ms: u64,
    pub sync_ms: u64,
    pub queue_batches: usize,
}

impl Default for Options {
    fn default() -> Self {
        let sample = crate::samples::Options::default();
        Self {
            chunk_size: sample.chunk_size,
            compression: sample.compression,
            flush_ms: 250,
            sync_ms: 1000,
            queue_batches: 64,
        }
    }
}

#[derive(Default, Debug, Serialize)]
pub struct Stats {
    pub batches_written: u64,
    pub samples_written: u64,
    pub batches_accepted: u64,
    /// (stream, first sample index) of the last batch queued, even on failure.
    pub last_accepted: Option<(u16, u64)>,
    pub queue_high_water: u64,
    pub stalls: u64,
    pub stall_total_us: u64,
    pub stall_max_us: u64,
    pub first_stall_us: Option<u64>,
    pub flushes: u64,
    pub syncs: u64,
    pub sync_mean_us: f64,
    pub sync_max_us: u64,
    pub max_sync_age_us: u64,
    pub write_errors: u64,
    pub error: Option<String>,
}

#[derive(Default)]
struct Shared {
    received: AtomicU64,
    error: OnceLock<io::Error>,
}

pub struct CaptureHandle {
    tx: SyncSender<Batch>,
    shared: Arc<Shared>,
    start: Instant,
    capacity: u64,
    stats: Stats,
}

pub struct CaptureWriter;

impl CaptureWriter {
    pub fn start(
        path: &Path,
        session: &Session,
        options: Options,
    ) -> io::Result<(CaptureHandle, JoinHandle<Stats>)> {
        if options.flush_ms == 0 || options.sync_ms == 0 || options.queue_batches == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero period or queue capacity",
            ));
        }
        let mut writer = SampleWriter::create(
            path,
            session,
            crate::samples::Options {
                chunk_size: options.chunk_size,
                compression: options.compression,
            },
        )?;
        let (tx, rx) = mpsc::sync_channel::<Batch>(options.queue_batches);
        let shared = Arc::new(Shared::default());
        let start = Instant::now();
        let handle = CaptureHandle {
            tx,
            shared: shared.clone(),
            start,
            capacity: options.queue_batches as u64,
            stats: Stats::default(),
        };
        let join = thread::Builder::new()
            .name("capture".into())
            .spawn(move || {
                let mut stats = Stats::default();
                let flush = Duration::from_millis(options.flush_ms);
                let sync = Duration::from_millis(options.sync_ms);
                let mut next_flush = start + flush;
                let mut next_sync = start + sync;
                let mut last_sync = start;
                let mut sync_time = Duration::ZERO;
                let mut dirty = false;
                let result = (|| {
                    loop {
                        let wait = next_flush
                            .min(next_sync)
                            .saturating_duration_since(Instant::now());
                        let mut done = false;
                        match rx.recv_timeout(wait) {
                            Ok(batch) => {
                                shared.received.fetch_add(1, Relaxed);
                                writer.write(&batch)?;
                                stats.batches_written += 1;
                                stats.samples_written += batch.values.len() as u64;
                                dirty = true;
                            }
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => done = true,
                        }
                        // Check deadlines on a busy queue too. Never flush an empty chunk.
                        let now = Instant::now();
                        if done || now >= next_flush {
                            if dirty {
                                writer.flush()?;
                                stats.flushes += 1;
                                dirty = false;
                            }
                            while next_flush <= now {
                                next_flush += flush;
                            }
                        }
                        if Instant::now() >= next_sync {
                            let before = Instant::now();
                            writer.sync()?;
                            let after = Instant::now();
                            let latency = after - before;
                            sync_time += latency;
                            stats.syncs += 1;
                            stats.sync_max_us = stats.sync_max_us.max(micros(latency));
                            stats.max_sync_age_us =
                                stats.max_sync_age_us.max(micros(after - last_sync));
                            last_sync = after;
                            while next_sync <= after {
                                next_sync += sync;
                            }
                        }
                        if done {
                            return writer.finish();
                        }
                    }
                })();
                stats.max_sync_age_us = stats.max_sync_age_us.max(micros(last_sync.elapsed()));
                if stats.syncs != 0 {
                    stats.sync_mean_us = sync_time.as_secs_f64() * 1e6 / stats.syncs as f64;
                }
                if let Err(error) = result {
                    stats.write_errors = 1;
                    stats.error = Some(error.to_string());
                    let _ = shared.error.set(error);
                }
                stats
            })?;
        Ok((handle, join))
    }
}

fn micros(d: Duration) -> u64 {
    d.as_micros() as u64
}

impl CaptureHandle {
    fn failure(&self) -> io::Error {
        match self.shared.error.get() {
            Some(e) => io::Error::new(e.kind(), e.to_string()),
            None => io::Error::new(io::ErrorKind::BrokenPipe, "writer stopped"),
        }
    }

    pub fn submit(&mut self, batch: Batch) -> io::Result<()> {
        if self.shared.error.get().is_some() {
            return Err(self.failure());
        }
        let id = (batch.stream, batch.first);
        match self.tx.try_send(batch) {
            Ok(()) => {}
            Err(TrySendError::Full(batch)) => {
                let before = Instant::now();
                self.stats.queue_high_water = self.capacity;
                self.stats
                    .first_stall_us
                    .get_or_insert(micros(before - self.start));
                self.stats.stalls += 1;
                let result = self.tx.send(batch);
                let elapsed = micros(before.elapsed());
                self.stats.stall_total_us += elapsed;
                self.stats.stall_max_us = self.stats.stall_max_us.max(elapsed);
                result.map_err(|_| self.failure())?;
            }
            Err(TrySendError::Disconnected(_)) => return Err(self.failure()),
        }
        self.stats.last_accepted = Some(id);
        self.stats.batches_accepted += 1;
        let queued = self.stats.batches_accepted - self.shared.received.load(Relaxed);
        self.stats.queue_high_water = self
            .stats
            .queue_high_water
            .max(queued.clamp(1, self.capacity));
        Ok(())
    }

    /// Close the producer, drain pending batches and join. Write failures are in the stats.
    pub fn finish(mut self, join: JoinHandle<Stats>) -> io::Result<Stats> {
        drop(self.tx);
        let worker = join
            .join()
            .map_err(|_| io::Error::other("capture thread panicked"))?;
        self.stats.batches_written = worker.batches_written;
        self.stats.samples_written = worker.samples_written;
        self.stats.flushes = worker.flushes;
        self.stats.syncs = worker.syncs;
        self.stats.sync_mean_us = worker.sync_mean_us;
        self.stats.sync_max_us = worker.sync_max_us;
        self.stats.max_sync_age_us = worker.max_sync_age_us;
        self.stats.write_errors = worker.write_errors;
        self.stats.error = worker.error;
        Ok(self.stats)
    }
}
