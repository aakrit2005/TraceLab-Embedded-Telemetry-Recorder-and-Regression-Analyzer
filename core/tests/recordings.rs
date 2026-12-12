use mcap::records::MessageHeader;
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use tracelab_core::record::{read_recording, read_window, write_recording, Session, PROFILE};
use tracelab_core::{chunk, parse, simulate, Fault, Kind, Parsed, Raw, Scenario};

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let path = env::temp_dir().join(format!("tracelab-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn capture(faults: Vec<Fault>) -> Parsed {
    let sim = simulate(&Scenario {
        seed: 42,
        faults,
        ..Default::default()
    })
    .unwrap();
    let blocks = chunk(&sim, 4096);
    let data: Vec<_> = blocks.iter().map(|(t, b)| (*t, b.as_slice())).collect();
    parse(&data, sim.end_us)
}

fn session() -> Session {
    Session {
        source: "simulator seed=42 faults=".into(),
    }
}

#[test]
fn all_prefixes_and_single_byte_mutations() {
    let dir = Temp::new("sweep");
    let path = dir.0.join("baseline.mcap");
    let expected = (session(), capture(vec![]));
    write_recording(&path, &expected.1, &expected.0).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    for i in 0..bytes.len() {
        fs::write(&path, &bytes[..i]).unwrap();
        assert!(read_recording(&path).is_err(), "accepted prefix {i}");
        assert!(
            read_window(&path, 0, u64::MAX).is_err(),
            "sought in prefix {i}"
        );
        for mask in [0x01, 0xff] {
            bytes[i] ^= mask;
            fs::write(&path, &bytes).unwrap();
            if let Ok(found) = read_recording(&path) {
                assert_eq!(found, expected, "changed result at {i} xor {mask}");
            }
            if let Ok(found) = read_window(&path, 0, u64::MAX) {
                assert_eq!(found, expected, "changed window at {i} xor {mask}");
            }
            bytes[i] ^= mask;
        }
    }
}

#[test]
fn recordings_preserve_arrival_order_and_evidence() {
    use Fault::*;
    let dir = Temp::new("roundtrip");
    let noise = [b'\n'; 103];
    let captures = [
        capture(vec![]),
        capture(vec![StartupDelayMs(120)]),
        capture(vec![StartupDelayMs(120), Timeout(2)]),
        capture(vec![Silence(2)]),
        parse(
            &[(10, b"0,0,BOOT\nbad\n1,1,READY\n"), (9, b"invalid\n")],
            50,
        ),
        parse(&[(9, &noise)], 11),
        Parsed::default(),
    ];
    assert_eq!(captures[4].diagnostics[0].arrival, 1);
    assert_eq!(captures[4].diagnostics[1].arrival, 3);
    assert_eq!(captures[5].dropped_diagnostics, 3);
    for (n, p) in captures.into_iter().enumerate() {
        let path = dir.0.join(format!("{n}.mcap"));
        let s = Session {
            source: "test • device\nsource".into(),
        };
        write_recording(&path, &p, &s).unwrap();
        let reopened = read_recording(&path).unwrap();
        assert_eq!(read_window(&path, 0, u64::MAX).unwrap(), reopened);
        assert_eq!(reopened, (s, p));
    }
}

#[test]
fn windows_keep_file_order_and_skip_unrelated_chunks() {
    let dir = Temp::new("seek");
    let path = dir.0.join("times.mcap");
    let mut p = Parsed::default();
    for id in 0..40 {
        let host = match id {
            8 | 31 => 200,
            9 => 202,
            10 => 201,
            11 => 203,
            _ => 1000 + u64::from(id),
        };
        let celsius = if id == 8 { -0.0 } else { f64::from(id) / 7.0 };
        p.raws.push(Raw::device(
            id,
            id * 10,
            host,
            Kind::Reading { id, celsius },
        ));
    }
    write_recording(&path, &p, &session()).unwrap();
    let window = read_window(&path, 200, 203).unwrap();
    assert_eq!(
        window.1.raws,
        [p.raws[8], p.raws[9], p.raws[10], p.raws[31]]
    );
    let Kind::Reading { celsius, .. } = window.1.raws[0].kind else {
        panic!()
    };
    assert_eq!(celsius.to_bits(), (-0.0_f64).to_bits());
    for (start, end) in [(200, 200), (0, 200), (204, 1000), (1040, u64::MAX)] {
        assert_eq!(read_window(&path, start, end).unwrap().1, Parsed::default());
    }
    assert!(read_window(&path, 203, 200).is_err());

    // A full scan, even one filtering messages by timestamp, would hit this bad CRC.
    let mut bytes = fs::read(&path).unwrap();
    let key = br#""seq":18,"#;
    let at = bytes.windows(key.len()).position(|b| b == key).unwrap();
    bytes[at] ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(read_recording(&path).is_err());
    assert!(read_window(&path, 1018, 1019).is_err());
    assert_eq!(read_window(&path, 200, 203).unwrap(), window);
}

#[test]
fn window_preserves_diagnostics_at_their_relative_positions() {
    let dir = Temp::new("mixed");
    let path = dir.0.join("noise.mcap");
    let p = parse(&[(1, b"0,0,BOOT\n"), (2, b"bad\n1,5,READY\nbad\n")], 3);
    write_recording(&path, &p, &session()).unwrap();
    let (_, found) = read_window(&path, 2, 3).unwrap();
    assert_eq!(found.raws, [p.raws[1]]);
    assert_eq!(found.diagnostics.len(), 2);
    assert_eq!(found.diagnostics[0].arrival, 0);
    assert_eq!(found.diagnostics[1].arrival, 2);
    assert_eq!(found.diagnostics[1].raw, b"bad");
}

#[test]
fn write_errors_preserve_targets_and_clean_up() {
    let dir = Temp::new("errors");
    let path = dir.0.join("out.mcap");
    let tmp = dir.0.join("out.mcap.tmp");
    fs::write(&path, b"keep me").unwrap();
    let mut p = capture(vec![]);
    assert!(write_recording(&path, &p, &session()).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"keep me");
    assert!(!tmp.exists());
    fs::remove_file(&path).unwrap();
    p.raws[1].host_us = u64::MAX;
    assert!(write_recording(&path, &p, &session()).is_err());
    assert!(!path.exists() && !tmp.exists());
}

#[test]
fn stale_temporary_file_is_named_and_preserved() {
    let dir = Temp::new("stale");
    let path = dir.0.join("out.mcap");
    let tmp = dir.0.join("out.mcap.tmp");
    fs::write(&tmp, b"not ours").unwrap();
    let err = write_recording(&path, &capture(vec![]), &session()).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(err
        .to_string()
        .contains(&format!("stale temporary file {}", tmp.display())));
    assert!(!path.exists());
    assert_eq!(fs::read(&tmp).unwrap(), b"not ours");
}

#[cfg(unix)]
#[test]
fn unwritable_directory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Temp::new("readonly");
    let path = dir.0.join("out.mcap");
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o555)).unwrap();
    // Privileged test runners may still be able to write here.
    if fs::File::create_new(dir.0.join("probe")).is_err() {
        assert!(write_recording(&path, &capture(vec![]), &session()).is_err());
        assert!(!path.exists() && !dir.0.join("out.mcap.tmp").exists());
    }
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o755)).unwrap();
}

fn fixture(path: &Path, profile: &str, packets: &[(u16, &str)]) {
    let mut w = mcap::WriteOptions::new()
        .profile(profile)
        .compression(None)
        .create(fs::File::create(path).unwrap())
        .unwrap();
    for topic in ["tracelab/events", "tracelab/session", "other"] {
        w.add_channel(0, topic, "json", &Default::default())
            .unwrap();
    }
    for (i, &(channel_id, body)) in packets.iter().enumerate() {
        let h = MessageHeader {
            channel_id,
            sequence: i as u32,
            log_time: 0,
            publish_time: 0,
        };
        w.write_to_known_channel(&h, body.as_bytes()).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn rejects_wrong_profile_order_channels_and_json() {
    let dir = Temp::new("bad");
    let path = dir.0.join("bad.mcap");
    let s = (2, r#"{"source":"others"}"#);
    let e = (
        1,
        r#"{"t":"raw","seq":0,"tick_us":0,"host_us":0,"kind":"Boot"}"#,
    );
    fixture(&path, PROFILE, &[s, e]);
    assert_eq!(read_recording(&path).unwrap().1.raws.len(), 1);
    fixture(&path, "other/v1", &[s, e]);
    assert!(read_recording(&path).is_err());
    for packets in [
        vec![],
        vec![s, s],
        vec![e, s],
        vec![s, (3, e.1)],
        vec![(2, r#"{"source":"x","extra":0}"#)],
        vec![s, (1, r#"{"t":"unknown"}"#)],
        vec![
            s,
            (
                1,
                r#"{"t":"raw","seq":1,"tick_us":0,"host_us":0,"kind":"Nonsense"}"#,
            ),
        ],
        vec![
            s,
            (
                1,
                r#"{"t":"raw","seq":1,"tick_us":0,"host_us":0,"kind":"Boot","extra":1}"#,
            ),
        ],
        vec![
            s,
            (
                1,
                r#"{"t":"raw","seq":1,"tick_us":0,"host_us":0,"kind":{"Timeout":{"id":1,"bad":1}}}"#,
            ),
        ],
        vec![
            s,
            (
                1,
                r#"{"t":"diag","host_us":0,"reason":"x","raw":[],"bad":1}"#,
            ),
        ],
        vec![s, (1, r#"{"t":"dropped","count":1,"bad":1}"#)],
        vec![s, (1, r#"{"t":"dropped","count":1}"#), e],
    ] {
        fixture(&path, PROFILE, &packets);
        assert!(read_recording(&path).is_err(), "accepted {packets:?}");
    }
}

#[test]
fn rejects_invalid_paths_and_sizes() {
    let dir = Temp::new("limits");
    let path = dir.0.join("bad.mcap");
    assert!(read_recording(&dir.0).is_err());
    fs::write(&path, b"unrelated").unwrap();
    assert!(read_recording(&path).is_err());
    fs::File::create(&path).unwrap().set_len(1 << 30).unwrap();
    assert_eq!(
        read_recording(&path).unwrap_err().to_string(),
        "file exceeds 64 MiB"
    );
}

#[test]
fn reads_across_blocks_and_rejects_bytes_after_end_magic() {
    let dir = Temp::new("blocks");
    let path = dir.0.join("long.mcap");
    let mut s = session();
    s.source = "a".repeat(70_000);
    let p = capture(vec![]);
    write_recording(&path, &p, &s).unwrap();
    assert_eq!(read_recording(&path).unwrap(), (s, p));
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(0);
    fs::write(&path, bytes).unwrap();
    assert!(read_recording(&path).is_err());
}
