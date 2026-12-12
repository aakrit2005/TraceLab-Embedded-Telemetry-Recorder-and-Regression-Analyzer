use crate::{
    parser::DIAGNOSTIC_LIMIT,
    samples::{self, Batch},
    Diagnostic, Parsed, Raw,
};
use mcap::records::MessageHeader;
use mcap::sans_io::{LinearReadEvent, LinearReader, LinearReaderOptions};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Error, ErrorKind, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};

pub const PROFILE: &str = "tracelab/v1";
pub const LIBRARY: &str = concat!("tracelab-core ", env!("CARGO_PKG_VERSION"));
/// Small enough for the demo to exercise multiple chunks. Revisit in 0b.
const CHUNK_SIZE: u64 = 512;
/// Bound input before the first read. Revisit in 0b.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Bound the decoded capture in memory. Revisit in 0b.
pub const MAX_EVENTS: usize = 1_000_000;

pub type RecordError = io::Error;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub source: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
enum Payload {
    Raw(Raw),
    Diag(Diagnostic),
    Dropped { count: u64 },
}

pub(crate) fn invalid(reason: &'static str) -> RecordError {
    Error::new(ErrorKind::InvalidData, reason)
}

fn refuse_overwrite(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(_) => Err(Error::new(
            ErrorKind::AlreadyExists,
            "target already exists",
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

struct TempFile {
    path: PathBuf,
    renamed: bool,
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.renamed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

// The benchmark child can interrupt the real file write or observe flush boundaries.
// Normal core and CLI builds use File directly.
#[cfg(feature = "bench-recovery")]
#[doc(hidden)]
pub mod hooks {
    use super::*;
    use std::{io::Write, sync::OnceLock};
    // Count actual indexed chunk visits, including the session chunk on every call.
    thread_local! {
        pub static INDEX: std::cell::Cell<(usize,u64)> = const {std::cell::Cell::new((0,0))};
    }
    pub static WRITE: OnceLock<fn(&mut File, &[u8])> = OnceLock::new();
    pub static FLUSH: OnceLock<fn(bool)> = OnceLock::new();

    pub(super) struct Output(pub File);
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(probe) = WRITE.get() {
                probe(&mut self.0, bytes);
            }
            self.0.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    impl Seek for Output {
        fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
            self.0.seek(from)
        }
    }
    impl Output {
        pub(super) fn sync_all(&self) -> io::Result<()> {
            self.0.sync_all()
        }
    }
}

#[cfg(feature = "bench-recovery")]
use hooks::Output;
#[cfg(not(feature = "bench-recovery"))]
type Output = File;

pub(crate) struct Recording {
    writer: mcap::Writer<Output>,
    sync_file: Option<File>,
    target: PathBuf,
    tmp: TempFile,
    sequence: u32,
}

impl Recording {
    pub(crate) fn create(
        path: &Path,
        session: &Session,
        chunk_size: u64,
        samples: Option<samples::Compression>,
    ) -> io::Result<Self> {
        refuse_overwrite(path)?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let file = File::create_new(&tmp).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => Error::new(
                e.kind(),
                format!(
                    "stale temporary file {} exists. Remove it before retrying.",
                    tmp.to_string_lossy()
                ),
            ),
            _ => e,
        })?;
        // Only remove a temporary file we created ourselves.
        let tmp = TempFile {
            path: tmp.into(),
            renamed: false,
        };
        let sync_file = samples.is_some().then(|| file.try_clone()).transpose()?;
        #[cfg(feature = "bench-recovery")]
        let file = Output(file);
        let mut writer = mcap::WriteOptions::new()
            .profile(PROFILE)
            .library(LIBRARY)
            .compression(samples.unwrap_or(samples::Compression::None).codec()?)
            .chunk_size(Some(chunk_size))
            .create(file)
            .map_err(Error::other)?;
        let events_id = writer
            .add_channel(0, "tracelab/events", "json", &Default::default())
            .map_err(Error::other)?;
        let session_id = writer
            .add_channel(0, "tracelab/session", "json", &Default::default())
            .map_err(Error::other)?;
        assert_eq!((events_id, session_id), (1, 2));
        if samples.is_some() {
            let id = writer
                .add_channel(0, "tracelab/samples", "json", &Default::default())
                .map_err(Error::other)?;
            assert_eq!(id, 3);
        }
        let mut recording = Self {
            writer,
            sync_file,
            target: path.to_owned(),
            tmp,
            sequence: 0,
        };
        recording.send(2, 0, session)?;
        Ok(recording)
    }

    pub(crate) fn send(
        &mut self,
        channel_id: u16,
        host_us: u64,
        payload: &impl Serialize,
    ) -> io::Result<()> {
        let log_time = host_us
            .checked_mul(1000)
            .ok_or_else(|| invalid("timestamp overflow"))?;
        let header = MessageHeader {
            channel_id,
            sequence: self.sequence,
            log_time,
            publish_time: log_time,
        };
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| invalid("too many messages"))?;
        self.writer
            .write_to_known_channel(&header, &serde_json::to_vec(payload)?)
            .map_err(Error::other)
    }

    pub(crate) fn flush(&mut self) -> io::Result<()> {
        #[cfg(feature = "bench-recovery")]
        if let Some(probe) = hooks::FLUSH.get() {
            probe(false);
        }
        self.writer.flush().map_err(Error::other)?;
        #[cfg(feature = "bench-recovery")]
        if let Some(probe) = hooks::FLUSH.get() {
            probe(true);
        }
        Ok(())
    }

    pub(crate) fn sync(&self) -> io::Result<()> {
        self.sync_file
            .as_ref()
            .ok_or_else(|| invalid("no sync handle"))?
            .sync_data()
    }

    pub(crate) fn finish(mut self, verify: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        self.writer.finish().map_err(Error::other)?;
        self.writer.into_inner().sync_all()?;
        verify(&self.tmp.path)?;
        refuse_overwrite(&self.target)?;
        fs::rename(&self.tmp.path, &self.target)?;
        self.tmp.renamed = true;
        Ok(())
    }
}

pub fn write_recording(path: &Path, parsed: &Parsed, session: &Session) -> Result<(), RecordError> {
    let events = parsed.raws.len() + parsed.diagnostics.len();
    if events + usize::from(parsed.dropped_diagnostics > 0) > MAX_EVENTS {
        return Err(invalid("too many events"));
    }
    let mut recording = Recording::create(path, session, CHUNK_SIZE, None)?;
    let mut raws = parsed.raws.iter();
    let mut diagnostics = parsed.diagnostics.iter().peekable();
    let mut last_us = 0;
    for index in 0..events {
        let payload = if let Some(d) = diagnostics.next_if(|d| d.arrival == index) {
            last_us = d.host_us;
            Payload::Diag(d.clone())
        } else {
            let raw = raws
                .next()
                .ok_or_else(|| invalid("invalid diagnostic order"))?;
            last_us = raw.host_us;
            Payload::Raw(*raw)
        };
        recording.send(1, last_us, &payload)?;
    }
    if parsed.dropped_diagnostics > 0 {
        let dropped = Payload::Dropped {
            count: parsed.dropped_diagnostics,
        };
        recording.send(1, last_us, &dropped)?;
    }
    recording.finish(|tmp| {
        let (saved, capture) = read_recording(tmp)?;
        if &saved != session || &capture != parsed {
            return Err(invalid("recording verification failed"));
        }
        Ok(())
    })
}

fn take<const N: usize>(data: &mut &[u8]) -> io::Result<[u8; N]> {
    let (prefix, rest) = data
        .split_first_chunk::<N>()
        .ok_or_else(|| invalid("short record"))?;
    *data = rest;
    Ok(*prefix)
}

fn string<'a>(data: &mut &'a [u8]) -> io::Result<&'a str> {
    let size = u32::from_le_bytes(take(data)?) as usize;
    let (bytes, rest) = data
        .split_at_checked(size)
        .ok_or_else(|| invalid("short header"))?;
    *data = rest;
    std::str::from_utf8(bytes).map_err(|_| invalid("invalid header text"))
}

fn records(
    mut input: impl Read,
    options: LinearReaderOptions,
    record_limit: usize,
    mut visit: impl FnMut(u8, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut reader = LinearReader::new_with_options(LinearReaderOptions {
        prevalidate_chunk_crcs: true,
        validate_summary_section_crc: true,
        check_finishes_after_end_magic: true,
        record_length_limit: Some(record_limit),
        ..options
    });
    while let Some(event) = reader.next_event() {
        match event.map_err(|e| {
            let kind = match e {
                mcap::McapError::UnsupportedCompression(_) => ErrorKind::Unsupported,
                _ => ErrorKind::InvalidData,
            };
            Error::new(kind, e)
        })? {
            LinearReadEvent::ReadRequest(_) => {
                let n = input.read(reader.insert(64 * 1024))?;
                reader.notify_read(n);
            }
            LinearReadEvent::Record { opcode, data } => visit(opcode, data)?,
        }
    }
    Ok(())
}

// A v1 footer is 9 bytes of framing, 20 bytes of fields and 8 bytes of end magic.
// Start at DataEnd so the reader checks the summary CRC before we use any offsets.
fn indexed_ranges(
    file: &mut File,
    window: &Range<u64>,
    record_limit: usize,
) -> io::Result<Vec<(Range<u64>, bool)>> {
    let footer_start = file.seek(SeekFrom::End(-37))?;
    let mut footer = [0; 17];
    file.read_exact(&mut footer)?;
    let mut fields = footer.as_slice();
    if take::<1>(&mut fields)? != [0x02] || u64::from_le_bytes(take(&mut fields)?) != 20 {
        return Err(invalid("missing footer"));
    }
    let end = u64::from_le_bytes(take(&mut fields)?)
        .checked_sub(13)
        .filter(|&offset| offset < footer_start)
        .ok_or_else(|| invalid("missing summary"))?;
    file.seek(SeekFrom::Start(end))?;
    let mut ranges = Vec::new();
    #[cfg(feature = "bench-recovery")]
    let mut index = (0usize, 0u64);
    let mut previous_end = 0;
    let mut skipped = false;
    let mut data_end = false;
    let mut footer_seen = false;
    let options = LinearReaderOptions::default()
        .with_skip_start_magic(true)
        .with_emit_chunks(true);
    records(file, options, record_limit, |op, mut data| {
        if !data_end {
            if op != 0x0f || data.len() != 4 {
                return Err(invalid("missing data end"));
            }
            data_end = true;
        } else if op == 0x08 {
            // ChunkIndex times are inclusive nanoseconds. Offsets are in file order.
            let first = u64::from_le_bytes(take(&mut data)?) / 1000;
            let last = u64::from_le_bytes(take(&mut data)?) / 1000;
            let offset = u64::from_le_bytes(take(&mut data)?);
            let length = u64::from_le_bytes(take(&mut data)?);
            if first > last
                || offset < previous_end
                || length < 49
                || length > end.saturating_sub(offset)
            {
                return Err(invalid("invalid chunk index"));
            }
            previous_end = offset + length;
            #[cfg(feature = "bench-recovery")]
            {
                index.1 = index.1.max(last);
            }
            // Tiny chunks can put the channel definitions alone in the first chunk.
            // Include the header and those definitions with the first indexed message (session).
            if ranges.is_empty() && u32::from_le_bytes(take(&mut data)?) == 0 {
                #[cfg(feature = "bench-recovery")]
                {
                    index.0 += 1;
                }
                return Ok(());
            }
            if ranges.is_empty()
                || (!window.is_empty() && first < window.end && last >= window.start)
            {
                let start = if ranges.is_empty() { 0 } else { offset };
                ranges.push((start..previous_end, skipped));
                skipped = false;
            } else {
                skipped = true;
            }
        } else if op == 0x02 {
            footer_seen = true;
        }
        Ok(())
    })?;
    if !footer_seen || ranges.is_empty() {
        return Err(invalid("missing footer or chunk index"));
    }
    #[cfg(feature = "bench-recovery")]
    hooks::INDEX.set((index.0 + ranges.len(), index.1));
    Ok(ranges)
}

pub fn read_recording(path: &Path) -> Result<(Session, Parsed), RecordError> {
    let (_, session, parsed) = read_with_library(path)?;
    Ok((session, parsed))
}

pub fn read_with_library(path: &Path) -> Result<(String, Session, Parsed), RecordError> {
    read(path, None)
}

/// Read v1 events in file order for host times in [start_us, end_us).
/// Checks the summary, session and selected chunks. Use read_recording to verify the entire file.
pub fn read_window(
    path: &Path,
    start_us: u64,
    end_us: u64,
) -> Result<(Session, Parsed), RecordError> {
    if start_us > end_us {
        return Err(Error::new(ErrorKind::InvalidInput, "start is after end"));
    }
    let (_, session, parsed) = read(path, Some(start_us..end_us))?;
    Ok((session, parsed))
}

fn read(path: &Path, window: Option<Range<u64>>) -> Result<(String, Session, Parsed), RecordError> {
    let mut parsed = Parsed::default();
    let (library, session) = read_messages(
        path,
        window.as_ref(),
        MAX_FILE_BYTES,
        1024 * 1024,
        |channel, us, data| {
            if parsed.dropped_diagnostics != 0 {
                return Err(invalid("unexpected message"));
            }
            if channel == 3 || window.as_ref().is_some_and(|w| !w.contains(&us)) {
                return Ok(());
            }
            match serde_json::from_slice(data)? {
                Payload::Raw(raw) if raw.host_us == us => parsed.raws.push(raw),
                Payload::Diag(mut d)
                    if d.host_us == us
                        && d.raw.len() <= 64
                        && parsed.diagnostics.len() < DIAGNOSTIC_LIMIT =>
                {
                    d.arrival = parsed.raws.len() + parsed.diagnostics.len();
                    parsed.diagnostics.push(d);
                }
                Payload::Dropped { count } if count > 0 => parsed.dropped_diagnostics = count,
                _ => return Err(invalid("invalid event payload")),
            }
            Ok(())
        },
    )?;
    Ok((library, session, parsed))
}

fn open_recording(path: &Path, file_limit: u64) -> io::Result<(File, u64)> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid("not a regular file"));
    }
    if metadata.len() > file_limit {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!("file exceeds {} MiB", file_limit / (1024 * 1024)),
        ));
    }
    Ok((file, metadata.len()))
}

#[derive(Default)]
struct Messages {
    library: Option<String>,
    session: Option<Session>,
    sample_channel: bool,
    footer: bool,
    allow_gap: bool,
    next: u32,
}

impl Messages {
    fn accept(
        &mut self,
        opcode: u8,
        mut data: &[u8],
        mut visit: impl FnMut(u16, u64, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        match opcode {
            0x01 => {
                if self.library.is_some() || string(&mut data)? != PROFILE {
                    return Err(invalid("unsupported MCAP header or profile"));
                }
                self.library = Some(string(&mut data)?.to_owned());
                if !data.is_empty() {
                    return Err(invalid("trailing header data"));
                }
            }
            0x02 => self.footer = true,
            0x04 if u16::from_le_bytes(take(&mut data)?) == 3 => {
                // ID 3 by itself could be an unrelated channel in an older file.
                self.sample_channel = u16::from_le_bytes(take(&mut data)?) == 0
                    && string(&mut data)? == "tracelab/samples"
                    && string(&mut data)? == "json";
            }
            0x05 => {
                if self.library.is_none() {
                    return Err(invalid("unexpected message"));
                }
                let channel = u16::from_le_bytes(take(&mut data)?);
                let seq = u32::from_le_bytes(take(&mut data)?);
                let log = u64::from_le_bytes(take(&mut data)?);
                let publish = u64::from_le_bytes(take(&mut data)?);
                if channel == 1 && seq as usize > MAX_EVENTS {
                    return Err(invalid("too many events"));
                }
                if seq < self.next
                    || (!self.allow_gap && seq != self.next)
                    || log != publish
                    || log % 1000 != 0
                {
                    return Err(invalid("invalid message sequence or time"));
                }
                let next = seq
                    .checked_add(1)
                    .ok_or_else(|| invalid("too many messages"))?;
                self.allow_gap = false;
                match channel {
                    2 if self.session.is_none() => {
                        self.session = Some(serde_json::from_slice(data)?)
                    }
                    2 => return Err(invalid("duplicate session")),
                    1 | 3 if self.session.is_none() => {
                        return Err(invalid("message before session"))
                    }
                    1 => visit(channel, log / 1000, data)?,
                    3 if self.sample_channel => visit(channel, log / 1000, data)?,
                    _ => return Err(invalid("unknown channel")),
                }
                self.next = next;
            }
            _ => {}
        }
        Ok(())
    }
}

pub(crate) fn read_messages(
    path: &Path,
    window: Option<&Range<u64>>,
    file_limit: u64,
    record_limit: usize,
    mut visit: impl FnMut(u16, u64, &[u8]) -> io::Result<()>,
) -> io::Result<(String, Session)> {
    let (mut file, len) = open_recording(path, file_limit)?;
    let ranges = match window {
        Some(times) => indexed_ranges(&mut file, times, record_limit)?,
        None => vec![(0..len, false)],
    };
    let mut messages = Messages::default();
    for (range, allow_gap) in ranges {
        messages.allow_gap = allow_gap;
        let before = messages.next;
        let options = LinearReaderOptions::default()
            .with_skip_start_magic(range.start != 0)
            .with_skip_end_magic(window.is_some())
            .with_validate_data_section_crc(window.is_none());
        file.seek(SeekFrom::Start(range.start))?;
        let mut part = (&mut file).take(range.end - range.start);
        records(&mut part, options, record_limit, |opcode, data| {
            messages.accept(opcode, data, &mut visit)
        })?;
        if part.limit() != 0 {
            return Err(invalid("truncated recording"));
        }
        // A damaged chunk opcode could otherwise be skipped as an unrelated record.
        if window.is_some() && messages.next == before {
            return Err(invalid("indexed chunk has no messages"));
        }
    }
    if window.is_none() && !messages.footer {
        return Err(invalid("missing footer"));
    }
    Ok((
        messages.library.ok_or_else(|| invalid("missing header"))?,
        messages.session.ok_or_else(|| invalid("missing session"))?,
    ))
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PrefixSummary {
    pub batches: u64,
    pub samples: u64,
    pub last_sequence: Option<u32>,
    pub stop_reason: String,
    pub complete: bool,
    /// None if the interruption preceded the first verified session message.
    pub source: Option<String>,
}

/// Experimental, in file order. Content damage ends the prefix. I/O failures propagate.
/// A missing trailer never invalidates batches from earlier verified chunks.
pub fn scan_prefix(path: &Path, mut visit: impl FnMut(&Batch)) -> io::Result<PrefixSummary> {
    let (file, len) = open_recording(path, samples::MAX_FILE_BYTES)?;
    let mut messages = Messages::default();
    let mut next = std::collections::HashMap::new();
    let (mut batches, mut count) = (0, 0);
    let mut data_end = false;
    // Frame the entire chunk first. A torn header, partial compressed frame or
    // missing CRC must never turn into a stream of unverified messages.
    let outer = LinearReaderOptions::default()
        .with_emit_chunks(true)
        .with_validate_data_section_crc(true);
    let result = records(
        file.take(len),
        outer,
        samples::MAX_RECORD_BYTES,
        |op, data| {
            if op != 0x06 && data.len() > 1024 * 1024 {
                return Err(invalid("oversized metadata record"));
            }
            match op {
                0x01 if messages.library.is_none() => {
                    messages.accept(op, data, |_, _, _| Err(invalid("unexpected message")))
                }
                _ if messages.library.is_none() => Err(invalid("missing header")),
                0x06 if !data_end => {
                    let mut fields = data;
                    take::<16>(&mut fields)?;
                    let size = u64::from_le_bytes(take(&mut fields)?);
                    if size > samples::MAX_RECORD_BYTES as u64 || take::<4>(&mut fields)? == [0; 4]
                    {
                        return Err(invalid("oversized chunk or missing chunk CRC"));
                    }
                    let plain = string(&mut fields)?.is_empty();
                    let stored = u64::from_le_bytes(take(&mut fields)?);
                    if stored != fields.len() as u64 || (plain && stored != size) {
                        return Err(invalid("inconsistent chunk length"));
                    }
                    // Reuse LinearReader's bounded decompression and prevalidation on
                    // this one record, with no following bytes an inner length could consume.
                    let length = (data.len() as u64).to_le_bytes();
                    let frame = std::slice::from_ref(&op)
                        .chain(length.as_slice())
                        .chain(data);
                    let inner = LinearReaderOptions::default()
                        .with_skip_start_magic(true)
                        .with_skip_end_magic(true);
                    records(frame, inner, samples::MAX_RECORD_BYTES, |code, payload| {
                        if !matches!(code, 0x03..=0x05) {
                            return Err(invalid("unexpected chunk record"));
                        }
                        messages.accept(code, payload, |channel, us, data| {
                            let batch = samples::decode(channel, us, data)?;
                            samples::advance(&mut next, &batch)?;
                            visit(&batch);
                            batches += 1;
                            count += batch.values.len() as u64;
                            Ok(())
                        })
                    })
                }
                0x07 if !data_end => Ok(()),
                0x0f if !data_end && data.len() == 4 => {
                    data_end = true;
                    Ok(())
                }
                0x03 | 0x04 | 0x08 | 0x0b | 0x0e if data_end => Ok(()),
                0x02 if data_end && data.len() == 20 => {
                    messages.footer = true;
                    Ok(())
                }
                _ => Err(invalid("unexpected top-level record")),
            }
        },
    );
    let complete = result.is_ok() && messages.footer && messages.session.is_some();
    let stop_reason = match result {
        Err(e) if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::UnexpectedEof) => {
            e.to_string()
        }
        Err(e) => return Err(e),
        Ok(()) if !complete => "missing session or footer".into(),
        Ok(()) => "complete".into(),
    };
    Ok(PrefixSummary {
        batches,
        samples: count,
        last_sequence: messages.next.checked_sub(1),
        stop_reason,
        complete,
        source: messages.session.map(|s| s.source),
    })
}
