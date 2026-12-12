//! Shared by the headless measurement and the binary Tauri command.
use std::{io, path::Path, time::Instant};
use tracelab_core::{
    samples::read_samples_window,
    view::{decimate_minmax, Point},
};

pub const MAX_POINTS: usize = 3000;
pub const WIDTH_US: u64 = 10_000_000;

pub struct Frame {
    pub bytes: Vec<u8>,
    pub core_ns: u64,
    pub input_points: usize,
}

pub fn query(
    file: &Path,
    request_id: u32,
    stream: u16,
    start_us: u64,
    end_us: u64,
    max_points: usize,
) -> io::Result<Frame> {
    if stream >= 4
        || !(2..=MAX_POINTS).contains(&max_points)
        || end_us.checked_sub(start_us) != Some(WIDTH_US)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid plot window",
        ));
    }
    let start = Instant::now();
    let samples = read_samples_window(file, stream, start_us, end_us)?;
    let points = decimate_minmax(&samples, start_us, end_us, max_points);
    let core_ns = start.elapsed().as_nanos() as u64;
    Ok(Frame {
        bytes: encode(request_id, stream, start_us, core_ns, &points),
        core_ns,
        input_points: samples.len(),
    })
}

// v1, little endian. Pad odd-length u32 time arrays to align the f64 values.
fn encode(id: u32, stream: u16, origin: u64, ns: u64, points: &[Point]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(32 + 13 * points.len() + 4);
    bytes.extend(b"TLVW");
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(id.to_le_bytes());
    bytes.extend(stream.to_le_bytes());
    bytes.extend((points.len() as u32).to_le_bytes());
    bytes.extend(origin.to_le_bytes());
    bytes.extend(ns.to_le_bytes());
    for &(t, _) in points {
        bytes.extend(((t - origin) as u32).to_le_bytes());
    }
    if points.len() % 2 != 0 {
        bytes.extend([0; 4]);
    }
    for &(_, v) in points {
        bytes.extend(v.unwrap_or(0.0).to_le_bytes());
    }
    bytes.extend(points.iter().map(|p| u8::from(p.1.is_some())));
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_matches_frontend_fixture() {
        let points = [(100, Some(1.5)), (110, None), (120, Some(-2.0))];
        let bytes = encode(7, 2, 100, 1_500_000, &points);
        assert_eq!(
            bytes,
            include_bytes!("../../app/frontend/v1.bin").as_slice()
        );
    }
}
