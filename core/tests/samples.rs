use std::{
    env, fs, io,
    path::{Path, PathBuf},
};
use tracelab_core::{
    record::{read_recording, Session},
    samples::{read_samples_window, scan_samples, Batch, Digest, SampleWriter, ScanSummary},
    Parsed,
};

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("tracelab-samples-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir.join("samples.mcap"))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

fn session() -> Session {
    Session {
        source: "samples".into(),
    }
}

fn batch(stream: u16, first: u64, start_us: u64, interval_us: u32, n: usize) -> Batch {
    Batch {
        stream,
        first,
        start_us,
        interval_us,
        values: (0..n).map(|i| (first + i as u64) as f64 / 7.0).collect(),
        missing: vec![],
    }
}

fn write(path: &Path, batches: &[Batch]) -> u64 {
    let mut w = SampleWriter::create(path, &session(), 512).unwrap();
    let mut digest = Digest::new();
    for b in batches {
        w.write(b).unwrap();
        digest.update(b).unwrap();
    }
    w.finish().unwrap();
    digest.finish()
}

fn scan(path: &Path) -> io::Result<(ScanSummary, u64)> {
    let mut digest = Digest::new();
    let summary = scan_samples(path, |b| digest.update(b))?;
    Ok((summary, digest.finish()))
}

#[test]
fn all_sample_prefixes_and_single_byte_mutations() {
    let Temp(ref path) = Temp::new("sweep");
    let batches = [
        batch(7, 0, 0, 500, 1700),
        batch(7, 1700, 1_000_000, 500, 25),
    ];
    let digest = write(path, &batches);
    let original = (
        ScanSummary {
            batches: 2,
            samples: 1725,
            missing: 0,
        },
        digest,
    );
    assert_eq!(scan(path).unwrap(), original);
    let window = || read_samples_window(path, 7, 1500, 1_005_000);
    let expected = window().unwrap();
    assert_eq!(expected.len(), 1707);
    let mut bytes = fs::read(path).unwrap();
    assert!((29_000..=31_000).contains(&bytes.len()), "{}", bytes.len());
    for i in 0..bytes.len() {
        fs::write(path, &bytes[..i]).unwrap();
        assert!(scan(path).is_err(), "accepted prefix {i}");
        for mask in [0x01, 0xff] {
            bytes[i] ^= mask;
            fs::write(path, &bytes).unwrap();
            if let Ok(found) = scan(path) {
                assert_eq!(found, original, "different scan at {i} xor {mask}");
            }
            if let Ok(found) = window() {
                assert_eq!(found, expected, "different window at {i} xor {mask}");
            }
            bytes[i] ^= mask;
        }
    }
}

#[test]
fn two_streams_round_trip_in_file_order() {
    let dir = Temp::new("roundtrip");
    // At 1 ms the span cap allows at most 1001 values. 244 us fits a full 4096.
    for (n, interval, count) in [(100, 1000, 200), (1001, 1000, 20), (4096, 244, 6)] {
        let path = dir.0.with_file_name(format!("{n}.mcap"));
        let mut batches = Vec::new();
        for first in (0..10_000).step_by(n) {
            let len = n.min(10_000 - first);
            // A later timestamp on the first stream makes interleaved starts go backwards.
            for (stream, offset) in [(65535, 50000), (0, 0)] {
                let start = offset + first as u64 * u64::from(interval);
                let mut b = batch(stream, first as u64, start, interval, len);
                for i in [0, 5000, 9999] {
                    if (first..first + len).contains(&i) {
                        b.values[i - first] = 0.0;
                        b.missing.push((i - first) as u32);
                    }
                }
                batches.push(b);
            }
        }
        let digest = write(&path, &batches);
        let mut seen = batches.iter();
        let mut actual = Digest::new();
        let summary = scan_samples(&path, |b| {
            assert_eq!(Some(b), seen.next());
            actual.update(b)
        })
        .unwrap();
        assert!(seen.next().is_none());
        assert_eq!(
            summary,
            ScanSummary {
                batches: count,
                samples: 20_000,
                missing: 6
            }
        );
        assert_eq!(actual.finish(), digest);
        assert_eq!(
            read_recording(&path).unwrap(),
            (session(), Parsed::default())
        );
    }
}

#[test]
fn windows_match_flattened_scan() {
    let Temp(ref path) = Temp::new("windows");
    let mut a = batch(0, 0, 0, 4000, 251);
    a.missing = vec![0, 1, 250];
    for &i in &a.missing {
        a.values[i as usize] = 0.0;
    }
    let batches = [
        a,
        batch(65535, 0, 300_000, 4000, 251),
        batch(0, 251, 2_000_000, 4000, 251),
        batch(65535, 251, 1_600_000, 4000, 251),
        batch(0, 502, 4_000_000, 4000, 251),
    ];
    write(path, &batches);
    let mut flat = Vec::new();
    scan_samples(path, |b| {
        for (i, &x) in b.values.iter().enumerate() {
            let time = b.start_us + i as u64 * u64::from(b.interval_us);
            let value = if b.missing.contains(&(i as u32)) {
                None
            } else {
                Some(x)
            };
            flat.push((b.stream, time, value));
        }
        Ok(())
    })
    .unwrap();
    let check = |stream, start, end| {
        let expected: Vec<_> = flat
            .iter()
            .filter(|&&(s, t, _)| s == stream && start <= t && t < end)
            .map(|&(_, t, x)| (t, x))
            .collect();
        assert_eq!(
            read_samples_window(path, stream, start, end).unwrap(),
            expected,
            "{stream} [{start}, {end})"
        );
    };
    for (start, end) in [
        (0, 0),
        (0, u64::MAX),
        (0, 4001),
        (4000, 4000),
        (1_000_001, 2_000_000),
        (2_123_456, 2_132_000),
        (5_000_000, 5_000_001),
        (u64::MAX, u64::MAX),
    ] {
        check(0, start, end);
        check(65535, start, end);
    }
    assert_eq!(
        read_samples_window(path, 0, 5_000_000, 5_000_001).unwrap(),
        [(5_000_000, Some(752.0 / 7.0))]
    );
    assert!(read_samples_window(path, 0, 5, 4).is_err());
    let mut seed = 42u64;
    let mut draw = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        seed >> 16
    };
    for i in 0..300 {
        let start = draw() % 5_100_000;
        check(
            if i % 2 == 0 { 0 } else { 65535 },
            start,
            start + draw() % 2_000_000,
        );
    }
}

#[test]
fn digest_tracks_bits_indices_order_and_missing() {
    let b = Batch {
        values: vec![1.0, -0.0, 3.25],
        ..batch(9, 0, 1000, 100, 3)
    };
    let digest = |b: &Batch| {
        let mut d = Digest::new();
        d.update(b).unwrap();
        d.finish()
    };
    let expected = 0x9d91_f843_b26a_331d;
    assert_eq!(digest(&b), expected);
    let mut changed = b.clone();
    changed.values[0] = f64::from_bits(1.0f64.to_bits() ^ 1);
    assert_ne!(digest(&changed), expected);
    changed = b.clone();
    changed.values.swap(0, 2);
    assert_ne!(digest(&changed), expected);
    changed = b.clone();
    changed.values.pop();
    assert_ne!(digest(&changed), expected);
    assert_ne!(
        digest(&Batch {
            first: 1,
            ..b.clone()
        }),
        expected
    );
    assert_ne!(
        digest(&Batch {
            stream: 10,
            ..b.clone()
        }),
        expected
    );
    assert_ne!(
        digest(&Batch {
            start_us: 999,
            ..b.clone()
        }),
        expected
    );
    let missing = Batch {
        values: vec![1.0, 0.0, 3.25],
        missing: vec![1],
        ..b
    };
    assert_eq!(digest(&missing), 0x0873_00cc_2971_c955);
    assert_ne!(
        digest(&Batch {
            missing: vec![],
            ..missing
        }),
        0x0873_00cc_2971_c955
    );
}

#[test]
fn exact_float_bits_all_missing_and_singleton() {
    let dir = Temp::new("exact");
    let values = vec![
        -0.0,
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::MAX,
        -f64::MAX,
    ];
    let batches = [
        Batch {
            values: values.clone(),
            ..batch(65535, 0, 0, 250_000, 5)
        },
        Batch {
            missing: vec![0, 1, 2],
            values: vec![0.0; 3],
            ..batch(0, 0, 10, 2, 3)
        },
        batch(65535, 5, u64::MAX / 1000, 0, 1),
    ];
    for chunk in [1, 512, 8 * 1024 * 1024] {
        let path = dir.0.with_file_name(format!("{chunk}.mcap"));
        let mut w = SampleWriter::create(&path, &session(), chunk).unwrap();
        for b in &batches {
            w.write(b).unwrap();
        }
        w.finish().unwrap();
        assert_eq!(
            scan(&path).unwrap().0,
            ScanSummary {
                batches: 3,
                samples: 9,
                missing: 3
            }
        );
        let points = read_samples_window(&path, 65535, 0, u64::MAX).unwrap();
        assert_eq!(points.len(), 6);
        for ((_, x), expected) in points.iter().zip(&values) {
            assert_eq!(x.unwrap().to_bits(), expected.to_bits());
        }
        assert_eq!(points[5], (u64::MAX / 1000, Some(5.0 / 7.0)));
        assert_eq!(
            read_samples_window(&path, 0, 0, u64::MAX).unwrap(),
            [(10, None), (12, None), (14, None)]
        );
    }
}

#[test]
fn invalid_batches_abort_without_leaving_files() {
    let Temp(ref path) = Temp::new("invalid");
    let tmp = path.with_extension("mcap.tmp");
    let valid = batch(3, 0, 0, 1, 2);
    let mut cases = vec![
        batch(3, 0, 0, 1, 0),
        batch(3, 0, 0, 1, 4097),
        batch(3, 0, 0, 1000, 4096),
        batch(3, 0, 0, 1_000_001, 2),
        batch(3, 0, 0, u32::MAX, 2),
        batch(3, 0, 0, 0, 2),
        batch(3, 0, u64::MAX, 1, 2),
        batch(3, 0, u64::MAX / 1000 + 1, 0, 1),
        batch(3, 1, 0, 1, 1),
        Batch {
            first: u64::MAX,
            ..valid.clone()
        },
    ];
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        cases.push(Batch {
            values: vec![v],
            ..valid.clone()
        });
    }
    for missing in [vec![0, 0], vec![1, 0], vec![2], vec![u32::MAX]] {
        cases.push(Batch {
            missing,
            values: vec![0.0; 2],
            ..valid.clone()
        });
    }
    cases.push(Batch {
        missing: vec![1],
        ..valid.clone()
    });
    for b in cases {
        let mut w = SampleWriter::create(path, &session(), 512).unwrap();
        assert!(w.write(&b).is_err(), "accepted {b:?}");
        assert!(!tmp.exists() && !path.exists());
        assert!(w.finish().is_err());
    }
    for first in [1, 3] {
        let mut w = SampleWriter::create(path, &session(), 512).unwrap();
        w.write(&valid).unwrap();
        w.write(&batch(4, 0, 0, 1, 1)).unwrap();
        assert!(w.write(&batch(3, first, 10, 1, 1)).is_err());
        assert!(w.finish().is_err());
        assert!(!tmp.exists() && !path.exists());
    }
}

#[test]
fn writer_preserves_other_files_and_cleans_up_on_drop() {
    let Temp(ref path) = Temp::new("ownership");
    let tmp = path.with_extension("mcap.tmp");
    let create = || SampleWriter::create(path, &session(), 512);
    assert!(SampleWriter::create(path, &session(), 8 * 1024 * 1024 + 1).is_err());
    assert!(!path.exists() && !tmp.exists());
    fs::write(&tmp, "ours").unwrap();
    assert!(create().is_err());
    assert_eq!(fs::read(&tmp).unwrap(), b"ours");
    fs::remove_file(&tmp).unwrap();
    drop(create().unwrap());
    assert!(!path.exists() && !tmp.exists());
    let writer = create().unwrap();
    fs::write(path, "keep").unwrap();
    assert!(writer.finish().is_err());
    assert!(create().is_err());
    assert_eq!(fs::read(path).unwrap(), b"keep");
    assert!(!tmp.exists());
}

#[test]
fn windows_skip_unrelated_chunks_and_scan_propagates_visitor_errors() {
    let Temp(ref path) = Temp::new("skip");
    let batches = [
        batch(0, 0, 0, 1000, 100),
        batch(0, 100, 3_000_000, 1000, 100),
        batch(0, 200, 6_000_000, 1000, 100),
    ];
    write(path, &batches);
    let error = scan_samples(path, |_| Err(io::Error::other("stop"))).unwrap_err();
    assert_eq!(error.to_string(), "stop");
    let mut data = fs::read(path).unwrap();
    let key = br#""first":100,"#;
    let i = data.windows(key.len()).position(|w| w == key).unwrap();
    data[i] ^= 1;
    fs::write(path, data).unwrap();
    assert!(scan(path).is_err());
    assert!(read_recording(path).is_err());
    assert!(read_samples_window(path, 0, 3_001_000, 3_002_000).is_err());
    assert_eq!(
        read_samples_window(path, 0, 6_001_000, 6_002_000).unwrap(),
        [(6_001_000, Some(201.0 / 7.0))]
    );
}

// Use the MCAP writer directly so invalid payloads still have valid CRCs.
fn fixture(path: &Path, packets: &[(u32, &str)]) {
    let mut w = mcap::WriteOptions::new()
        .profile("tracelab/v1")
        .compression(None)
        .create(fs::File::create(path).unwrap())
        .unwrap();
    for name in ["tracelab/events", "tracelab/session", "tracelab/samples"] {
        w.add_channel(0, name, "json", &Default::default()).unwrap();
    }
    let mut send = |channel_id, sequence, body: &str| {
        let header = mcap::records::MessageHeader {
            channel_id,
            sequence,
            log_time: 0,
            publish_time: 0,
        };
        w.write_to_known_channel(&header, body.as_bytes()).unwrap();
    };
    send(2, 0, r#"{"source":"samples"}"#);
    for &(seq, body) in packets {
        send(3, seq, body);
    }
    w.finish().unwrap();
}

#[test]
fn scan_validates_payloads_and_continuity_even_with_valid_crcs() {
    let Temp(ref path) = Temp::new("bad-input");
    let good = r#"{"t":"batch","stream":9,"first":0,"start_us":0,"interval_us":1,"values":[1.0,2.0],"missing":[]}"#;
    fixture(path, &[(1, good)]);
    assert_eq!(
        scan(path).unwrap().0,
        ScanSummary {
            batches: 1,
            samples: 2,
            missing: 0
        }
    );
    for bad in [
        good.replace("batch", "other"),
        good.replace(r#""stream""#, r#""extra":5,"stream""#),
        good.replace(r#""first":0"#, r#""first":1"#),
        good.replace(r#""start_us":0"#, r#""start_us":1"#),
        good.replace(r#""interval_us":1"#, r#""interval_us":1000001"#),
        good.replace("[1.0,2.0]", "[]"),
        good.replace("[]", "[1]"),
        good.replace("1.0", "1e999"),
    ] {
        fixture(path, &[(1, &bad)]);
        assert!(scan(path).is_err(), "accepted {bad}");
        assert_eq!(
            read_recording(path).unwrap(),
            (session(), Parsed::default())
        );
    }
    for first in [0, 1, 3] {
        let bad = good.replace(r#""first":0"#, &format!(r#""first":{first}"#));
        fixture(path, &[(1, good), (2, &bad)]);
        assert!(scan(path).is_err());
    }
    fixture(path, &[(2, good)]);
    assert!(scan(path).is_err());
    assert!(read_recording(path).is_err());
}

#[test]
fn sample_limits_are_separate_from_event_limits() {
    let Temp(ref path) = Temp::new("limits");
    let mut w = SampleWriter::create(path, &session(), 2 * 1024 * 1024).unwrap();
    for i in 0..20 {
        w.write(&batch(0, i * 4096, i * 4096, 1, 4096)).unwrap();
    }
    w.finish().unwrap();
    assert!(fs::metadata(path).unwrap().len() > 1024 * 1024);
    assert!(read_recording(path).is_err());
    assert_eq!(scan(path).unwrap().0.samples, 81920);
    assert_eq!(
        read_samples_window(path, 0, 81919, 81920).unwrap(),
        [(81919, Some(81919.0 / 7.0))]
    );
    fs::File::create(path)
        .unwrap()
        .set_len(16 * 1024 * 1024 * 1024 + 1)
        .unwrap();
    assert!(scan(path).unwrap_err().to_string().contains("file exceeds"));
    assert!(read_samples_window(path, 0, 0, 1)
        .unwrap_err()
        .to_string()
        .contains("file exceeds"));
}

#[test]
fn prefix_preserves_complete_chunks_and_stops_at_damage() {
    use tracelab_core::record::scan_prefix;
    let Temp(ref path) = Temp::new("prefix");
    let expected: Vec<_> = (0..6).map(|i| batch(3, i * 10, i * 100, 10, 10)).collect();
    let mut writer = SampleWriter::create(path, &session(), 16384).unwrap();
    for pair in expected.chunks(2) {
        for b in pair {
            writer.write(b).unwrap();
        }
        writer.flush().unwrap();
    }
    writer.finish().unwrap();
    let bytes = fs::read(path).unwrap();
    let check = |input: &[u8], count: usize, complete: bool| {
        fs::write(path, input).unwrap();
        let mut actual = Vec::new();
        let summary = scan_prefix(path, |b| actual.push(b.clone())).unwrap();
        assert_eq!(actual, expected[..count], "{summary:?}");
        assert_eq!(
            (summary.batches, summary.samples),
            (count as u64, count as u64 * 10)
        );
        assert_eq!(summary.complete, complete, "{summary:?}");
        assert_eq!(summary.last_sequence, (count > 0).then_some(count as u32));
        if count > 0 {
            assert_eq!(summary.source.as_deref(), Some("samples"));
        }
        if !complete {
            assert!(!summary.stop_reason.is_empty());
            assert!(scan(path).is_err());
        }
    };
    check(&bytes, 6, true);
    let mut offset = 8;
    let mut n = 0;
    while offset < bytes.len() - 8 {
        let len = u64::from_le_bytes(bytes[offset + 1..offset + 9].try_into().unwrap()) as usize;
        let end = offset + 9 + len;
        if bytes[offset] == 6 {
            check(&bytes[..end - 1], n, false);
            let mut bad = bytes.clone();
            bad[end - 1] ^= 1;
            check(&bad, n, false);
            bad[offset + 33..offset + 37].fill(0);
            check(&bad, n, false);
            n += 2;
            check(&bytes[..end], n, false);
            check(
                &[&bytes[..end], b"garbage after a chunk"].concat(),
                n,
                false,
            );
        }
        offset = end;
    }
    assert_eq!(n, 6);
    check(&[&bytes[..], b"garbage"].concat(), 6, false);
}

#[test]
fn prefix_stops_on_first_invalid_message_even_with_good_crc() {
    use tracelab_core::record::scan_prefix;
    let Temp(ref path) = Temp::new("prefix-gap");
    let good = r#"{"t":"batch","stream":3,"first":0,"start_us":0,"interval_us":1,"values":[1.0],"missing":[]}"#;
    let next = good.replace(r#""first":0"#, r#""first":1"#);
    for bad in [(2, good), (3, next.as_str()), (2, "{")] {
        fixture(path, &[(1, good), bad, (3, &next)]);
        let mut n = 0;
        let prefix = scan_prefix(path, |_| n += 1).unwrap();
        assert_eq!((n, prefix.last_sequence, prefix.samples), (1, Some(1), 1));
        assert!(!prefix.complete);
    }
}

#[test]
fn optional_codecs_round_trip_or_fail_cleanly() {
    use tracelab_core::{
        record::scan_prefix,
        samples::{Compression, Options},
    };
    let dir = Temp::new("codecs");
    let b = batch(0, 0, 0, 100, 1250);
    for (compression, enabled) in [
        (Compression::None, true),
        (Compression::Lz4, cfg!(feature = "lz4")),
        (Compression::Zstd, cfg!(feature = "zstd")),
    ] {
        let path = dir.0.with_file_name(format!("{compression:?}.mcap"));
        let writer = SampleWriter::create(
            &path,
            &session(),
            Options {
                compression,
                chunk_size: 256 * 1024,
            },
        );
        if !enabled {
            assert_eq!(writer.err().unwrap().kind(), io::ErrorKind::Unsupported);
            assert!(!path.exists() && !path.with_extension("mcap.tmp").exists());
            continue;
        }
        let mut w = writer.unwrap();
        w.write(&b).unwrap();
        w.finish().unwrap();
        assert_eq!(scan(&path).unwrap().0.samples, 1250);
        assert_eq!(
            read_samples_window(&path, 0, 700, 800).unwrap(),
            [(700, Some(1.0))]
        );
        assert!(
            scan_prefix(&path, |seen| assert_eq!(seen, &b))
                .unwrap()
                .complete
        );
        assert_eq!(read_recording(&path).unwrap().0, session());
    }
}

#[test]
fn unsupported_chunk_is_an_error_even_for_recovery() {
    use tracelab_core::record::scan_prefix;
    let Temp(ref path) = Temp::new("unknown-codec");
    write(path, &[batch(0, 0, 0, 10, 50)]);
    let mut file = fs::read(path).unwrap();
    // Change the first chunk's compression name without shifting its index.
    let chunk = 17 + u64::from_le_bytes(file[9..17].try_into().unwrap()) as usize;
    assert_eq!(file[chunk], 6);
    let field = chunk + 9 + 28;
    let size = u64::from_le_bytes(file[field + 4..field + 12].try_into().unwrap());
    file[field..field + 4].copy_from_slice(&3u32.to_le_bytes());
    file[field + 4..field + 7].copy_from_slice(b"xyz");
    file[field + 7..field + 15].copy_from_slice(&(size - 3).to_le_bytes());
    fs::write(path, file).unwrap();
    for err in [
        scan(path).unwrap_err(),
        read_recording(path).unwrap_err(),
        read_samples_window(path, 0, 0, 10).unwrap_err(),
        scan_prefix(path, |_| panic!("unverified")).unwrap_err(),
    ] {
        assert_eq!(err.kind(), io::ErrorKind::Unsupported, "{err}");
    }
}
