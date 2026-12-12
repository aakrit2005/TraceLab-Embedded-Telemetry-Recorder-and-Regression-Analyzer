//! Numeric samples on the v1 host-time axis.
use crate::record::{invalid, read_messages, Recording, Session};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io, ops::Range, path::Path};

pub const MAX_BATCH_VALUES: usize = 4096;
pub const MAX_BATCH_SPAN_US: u64 = 1_000_000;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub stream: u16,
    pub first: u64,
    pub start_us: u64,
    pub interval_us: u32,
    pub values: Vec<f64>,
    pub missing: Vec<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
enum Payload<T> {
    Batch(T),
}

impl Batch {
    fn position(&self, i: u64) -> io::Result<(u64, u64)> {
        let index = self
            .first
            .checked_add(i)
            .ok_or_else(|| invalid("sample index overflow"))?;
        let time = i
            .checked_mul(u64::from(self.interval_us))
            .and_then(|offset| self.start_us.checked_add(offset))
            .ok_or_else(|| invalid("sample time overflow"))?;
        Ok((index, time))
    }

    fn validate(&self) -> io::Result<()> {
        let len = self.values.len();
        if !(1..=MAX_BATCH_VALUES).contains(&len) || (len > 1 && self.interval_us == 0) {
            return Err(invalid("invalid batch length or interval"));
        }
        let (_, end) = self.position((len - 1) as u64)?;
        if end - self.start_us > MAX_BATCH_SPAN_US {
            return Err(invalid("batch span exceeds one second"));
        }
        if !self.values.iter().all(|v| v.is_finite()) {
            return Err(invalid("non-finite sample"));
        }
        if self.missing.windows(2).any(|pair| pair[0] >= pair[1])
            || self
                .missing
                .iter()
                .any(|&i| self.values.get(i as usize) != Some(&0.0))
        {
            return Err(invalid("invalid missing samples"));
        }
        Ok(())
    }

    fn visit_samples(&self, mut visit: impl FnMut(u64, u64, Option<f64>)) -> io::Result<()> {
        let mut missing = self.missing.iter().copied().peekable();
        for (i, &value) in self.values.iter().enumerate() {
            let (index, time) = self.position(i as u64)?;
            let present = missing.next_if_eq(&(i as u32)).is_none();
            visit(index, time, present.then_some(value));
        }
        Ok(())
    }
}

fn advance(next: &mut HashMap<u16, u64>, batch: &Batch) -> io::Result<()> {
    let index = next.entry(batch.stream).or_default();
    if *index != batch.first {
        return Err(invalid("non-contiguous sample index"));
    }
    *index = batch
        .first
        .checked_add(batch.values.len() as u64)
        .ok_or_else(|| invalid("sample index overflow"))?;
    Ok(())
}

pub struct SampleWriter {
    recording: Option<Recording>,
    next: HashMap<u16, u64>,
}

impl SampleWriter {
    pub fn create(path: &Path, session: &Session, chunk_size: u64) -> io::Result<Self> {
        if chunk_size > 8 * 1024 * 1024 {
            return Err(invalid("chunk size exceeds 8 MiB"));
        }
        Ok(Self {
            recording: Some(Recording::create(path, session, chunk_size, true)?),
            next: HashMap::new(),
        })
    }

    /// A failed write discards the temporary recording, including earlier batches.
    pub fn write(&mut self, batch: &Batch) -> io::Result<()> {
        let mut recording = self
            .recording
            .take()
            .ok_or_else(|| invalid("writer aborted"))?;
        batch.validate()?;
        advance(&mut self.next, batch)?;
        recording.send(3, batch.start_us, &Payload::Batch(batch))?;
        self.recording = Some(recording);
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.recording
            .as_mut()
            .ok_or_else(|| invalid("writer aborted"))?
            .flush()
    }

    pub fn sync(&self) -> io::Result<()> {
        self.recording
            .as_ref()
            .ok_or_else(|| invalid("writer aborted"))?
            .sync()
    }

    pub fn finish(self) -> io::Result<()> {
        self.recording
            .ok_or_else(|| invalid("writer aborted"))?
            .finish(|_| Ok(()))
    }
}

fn read_batches(
    path: &Path,
    window: Option<&Range<u64>>,
    mut visit: impl FnMut(&Batch) -> io::Result<()>,
) -> io::Result<()> {
    read_messages(
        path,
        window,
        MAX_FILE_BYTES,
        MAX_RECORD_BYTES,
        |channel, us, data| {
            if channel != 3 {
                return Err(invalid("expected sample batch"));
            }
            let Payload::Batch(batch): Payload<Batch> = serde_json::from_slice(data)?;
            if batch.start_us != us {
                return Err(invalid("batch timestamp mismatch"));
            }
            batch.validate()?;
            visit(&batch)
        },
    )?;
    Ok(())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScanSummary {
    pub batches: u64,
    pub samples: u64,
    pub missing: u64,
}

/// Visit batches in file order. Only a successful return verifies the entire file.
pub fn scan_samples(
    path: &Path,
    mut visit: impl FnMut(&Batch) -> io::Result<()>,
) -> io::Result<ScanSummary> {
    let mut next = HashMap::new();
    let mut summary = ScanSummary::default();
    read_batches(path, None, |batch| {
        advance(&mut next, batch)?;
        visit(batch)?;
        summary.batches += 1;
        summary.samples += batch.values.len() as u64;
        summary.missing += batch.missing.len() as u64;
        Ok(())
    })?;
    Ok(summary)
}

/// Return (host time in microseconds, value) pairs in file order. None denotes a missing sample.
pub fn read_samples_window(
    path: &Path,
    stream: u16,
    start_us: u64,
    end_us: u64,
) -> io::Result<Vec<(u64, Option<f64>)>> {
    if start_us > end_us {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "start is after end",
        ));
    }
    // The index records batch starts. Look back one maximum span to catch batches
    // that begin before the window, then trim individual samples to the exact bounds.
    let query = start_us.saturating_sub(MAX_BATCH_SPAN_US)..end_us;
    let mut result = Vec::new();
    read_batches(path, Some(&query), |batch| {
        if batch.stream == stream {
            batch.visit_samples(|_, time, value| {
                if (start_us..end_us).contains(&time) {
                    result.push((time, value));
                }
            })?;
        }
        Ok(())
    })?;
    Ok(result)
}

/// FNV-1a over little-endian stream, index, host time and IEEE-754 bits, in file order.
/// All ones is a NaN bit pattern, so it can only denote a missing sample.
pub struct Digest(u64);

impl Default for Digest {
    fn default() -> Self {
        Self(0xcbf29ce484222325)
    }
}

impl Digest {
    pub fn new() -> Self {
        Self::default()
    }

    fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }

    pub fn update(&mut self, batch: &Batch) -> io::Result<()> {
        batch.validate()?;
        batch.visit_samples(|index, time, value| {
            self.add(&batch.stream.to_le_bytes());
            self.add(&index.to_le_bytes());
            self.add(&time.to_le_bytes());
            self.add(&value.map_or(u64::MAX, f64::to_bits).to_le_bytes());
        })
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}
