use crate::{parser::DIAGNOSTIC_LIMIT, Diagnostic, Parsed, Raw};
use mcap::records::MessageHeader;
use mcap::sans_io::{LinearReadEvent, LinearReader, LinearReaderOptions};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Error, ErrorKind, Read};
use std::path::Path;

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

fn invalid(reason: &'static str) -> RecordError {
    Error::new(ErrorKind::InvalidData, reason)
}

pub fn write_recording(path: &Path, parsed: &Parsed, session: &Session) -> Result<(), RecordError> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    // Only remove a temporary file we created ourselves.
    let file = File::create_new(&tmp)?;
    let result = (|| {
        let events = parsed.raws.len() + parsed.diagnostics.len();
        if events + usize::from(parsed.dropped_diagnostics > 0) > MAX_EVENTS {
            return Err(invalid("too many events"));
        }
        let mut writer = mcap::WriteOptions::new()
            .profile(PROFILE)
            .library(LIBRARY)
            .compression(None)
            .chunk_size(Some(CHUNK_SIZE))
            .create(file)
            .map_err(Error::other)?;
        let events_id = writer
            .add_channel(0, "tracelab/events", "json", &Default::default())
            .map_err(Error::other)?;
        let session_id = writer
            .add_channel(0, "tracelab/session", "json", &Default::default())
            .map_err(Error::other)?;
        assert_eq!((events_id, session_id), (1, 2));

        let mut sequence = 0;
        let mut send = |channel_id, host_us: u64, bytes: Vec<u8>| {
            let log_time = host_us
                .checked_mul(1000)
                .ok_or_else(|| invalid("timestamp overflow"))?;
            let header = MessageHeader {
                channel_id,
                sequence,
                log_time,
                publish_time: log_time,
            };
            sequence += 1;
            writer
                .write_to_known_channel(&header, &bytes)
                .map_err(Error::other)
        };
        send(2, 0, serde_json::to_vec(session)?)?;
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
            send(1, last_us, serde_json::to_vec(&payload)?)?;
        }
        if parsed.dropped_diagnostics > 0 {
            let dropped = Payload::Dropped {
                count: parsed.dropped_diagnostics,
            };
            send(1, last_us, serde_json::to_vec(&dropped)?)?;
        }
        writer.finish().map_err(Error::other)?;
        writer.into_inner().sync_all()?;

        let (saved, capture) = read_recording(Path::new(&tmp))?;
        if &saved != session || &capture != parsed {
            return Err(invalid("recording verification failed"));
        }
        match path.symlink_metadata() {
            Ok(_) => {
                return Err(Error::new(
                    ErrorKind::AlreadyExists,
                    "target already exists",
                ))
            }
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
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

pub fn read_recording(path: &Path) -> Result<(Session, Parsed), RecordError> {
    let (_, session, parsed) = read_with_library(path)?;
    Ok((session, parsed))
}

pub fn read_with_library(path: &Path) -> Result<(String, Session, Parsed), RecordError> {
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid("not a regular file"));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(invalid("file exceeds 64 MiB"));
    }
    let mut reader = LinearReader::new_with_options(LinearReaderOptions {
        prevalidate_chunk_crcs: true,
        validate_data_section_crc: true,
        validate_summary_section_crc: true,
        check_finishes_after_end_magic: true,
        record_length_limit: Some(1024 * 1024),
        ..Default::default()
    });
    let mut library = None;
    let mut session = None;
    let mut parsed = Parsed::default();
    let mut footer = false;
    let mut next = 0u32;
    while let Some(event) = reader.next_event() {
        use LinearReadEvent::*;
        match event.map_err(Error::other)? {
            ReadRequest(_) => {
                let n = file.read(reader.insert(64 * 1024))?;
                reader.notify_read(n);
            }
            Record {
                opcode: 0x01,
                mut data,
            } => {
                if library.is_some() || string(&mut data)? != PROFILE {
                    return Err(invalid("unsupported MCAP header or profile"));
                }
                library = Some(string(&mut data)?.to_owned());
                if !data.is_empty() {
                    return Err(invalid("trailing header data"));
                }
            }
            Record { opcode: 0x02, .. } => footer = true,
            Record {
                opcode: 0x05,
                mut data,
            } => {
                if library.is_none() || parsed.dropped_diagnostics != 0 {
                    return Err(invalid("unexpected message"));
                }
                if next as usize > MAX_EVENTS {
                    return Err(invalid("too many events"));
                }
                let channel = u16::from_le_bytes(take(&mut data)?);
                let seq = u32::from_le_bytes(take(&mut data)?);
                let log = u64::from_le_bytes(take(&mut data)?);
                let publish = u64::from_le_bytes(take(&mut data)?);
                if seq != next || log != publish || log % 1000 != 0 {
                    return Err(invalid("invalid message sequence or time"));
                }
                next += 1;
                match channel {
                    2 if session.is_none() => session = Some(serde_json::from_slice(data)?),
                    2 => return Err(invalid("duplicate session")),
                    1 if session.is_none() => return Err(invalid("event before session")),
                    1 => match serde_json::from_slice(data)? {
                        Payload::Raw(raw) if raw.host_us == log / 1000 => parsed.raws.push(raw),
                        Payload::Diag(mut d)
                            if d.host_us == log / 1000
                                && d.raw.len() <= 64
                                && parsed.diagnostics.len() < DIAGNOSTIC_LIMIT =>
                        {
                            d.arrival = parsed.raws.len() + parsed.diagnostics.len();
                            parsed.diagnostics.push(d);
                        }
                        Payload::Dropped { count } if count > 0 => {
                            parsed.dropped_diagnostics = count
                        }
                        _ => return Err(invalid("invalid event payload")),
                    },
                    _ => return Err(invalid("unknown channel")),
                }
            }
            Record { .. } => {}
        }
    }
    if !footer {
        return Err(invalid("missing footer"));
    }
    Ok((
        library.ok_or_else(|| invalid("missing header"))?,
        session.ok_or_else(|| invalid("missing session"))?,
        parsed,
    ))
}
