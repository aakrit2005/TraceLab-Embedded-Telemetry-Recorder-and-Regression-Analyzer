use super::{compare_raw, inconclusive, Kind, Raw, Report, Status};

const LINE_LIMIT: usize = 64 * 1024;
pub(crate) const DIAGNOSTIC_LIMIT: usize = 100;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub host_us: u64,
    pub reason: String,
    pub raw: Vec<u8>,
    // Preserve interleaving even when many messages share a block timestamp.
    #[serde(skip)]
    pub arrival: usize,
}

#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub raws: Vec<Raw>,
    pub diagnostics: Vec<Diagnostic>,
    pub dropped_diagnostics: u64,
}

fn digits(field: &str) -> bool {
    !field.is_empty() && field.bytes().all(|b| b.is_ascii_digit())
}

fn unsigned(field: &str) -> Result<u32, &'static str> {
    if !digits(field) {
        return Err("invalid unsigned integer");
    }
    field.parse().map_err(|_| "invalid unsigned integer")
}

fn message(bytes: &[u8], host_us: u64) -> Result<Raw, &'static str> {
    if bytes.is_empty() {
        return Err("missing fields");
    }
    let text = std::str::from_utf8(bytes)
        .ok()
        .filter(|s| s.is_ascii())
        .ok_or("expected ASCII")?;
    let fields: Vec<_> = text.splitn(6, ',').collect();
    let [seq, tick, body @ ..] = fields.as_slice() else {
        return Err("missing fields");
    };
    let kind = match body {
        ["BOOT"] => Kind::Boot,
        ["READY"] => Kind::SensorReady,
        ["TIMEOUT", id] => Kind::Timeout { id: unsigned(id)? },
        ["READING", id, value] => {
            let magnitude = value.strip_prefix('-').unwrap_or(value);
            let valid = match magnitude.split_once('.') {
                Some((whole, fraction)) => digits(whole) && digits(fraction),
                None => digits(magnitude),
            };
            if !valid {
                return Err("invalid Celsius value");
            }
            let celsius = value
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("invalid Celsius value")?;
            Kind::Reading {
                id: unsigned(id)?,
                celsius,
            }
        }
        _ => return Err("invalid message"),
    };
    Ok(Raw::device(unsigned(seq)?, unsigned(tick)?, host_us, kind))
}

/// ASCII, one message per LF or CRLF terminated line, with no whitespace.
/// The 64 KiB limit excludes the terminator. Blank lines are malformed.
///
/// ```text
/// seq,tick_us,BOOT
/// seq,tick_us,READY
/// seq,tick_us,READING,id,celsius
/// seq,tick_us,TIMEOUT,id
/// ```
///
/// Sequence, tick and ID are unsigned decimal u32 fields. Celsius must be finite
/// and match `-?digits[.digits]`. A message takes the timestamp of the block containing
/// its LF. Only the capture layer supplies Complete, without a sequence or tick.
#[derive(Default)]
pub struct Parser {
    line: Vec<u8>,
    discarded: bool,
    raw_count: usize,
    diagnostics: Vec<Diagnostic>,
    dropped: u64,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    fn record_diagnostic(&mut self, host_us: u64, reason: &'static str) {
        if self.diagnostics.len() < DIAGNOSTIC_LIMIT {
            self.diagnostics.push(Diagnostic {
                host_us,
                reason: reason.into(),
                arrival: self.raw_count + self.diagnostics.len(),
                raw: self.line[..self.line.len().min(64)].to_vec(),
            });
        } else {
            self.dropped += 1;
        }
    }

    pub fn push(&mut self, host_us: u64, bytes: &[u8], sink: &mut impl FnMut(Raw)) {
        for piece in bytes.split_inclusive(|&b| b == b'\n') {
            let complete = piece.strip_suffix(b"\n");
            let bytes = complete.unwrap_or(piece);
            // Keep room for one possible CR, then discard through the next LF.
            let take = bytes.len().min(LINE_LIMIT + 1 - self.line.len());
            self.line.extend_from_slice(&bytes[..take]);
            self.discarded |= take < bytes.len();
            if complete.is_none() {
                continue;
            }
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            let result = if self.discarded || self.line.len() > LINE_LIMIT {
                Err("line too long")
            } else {
                message(&self.line, host_us)
            };
            match result {
                Ok(raw) => {
                    sink(raw);
                    self.raw_count += 1;
                }
                Err(reason) => self.record_diagnostic(host_us, reason),
            }
            self.line.clear();
            self.discarded = false;
        }
    }

    pub fn finish(mut self, end_host_us: u64) -> (Vec<Diagnostic>, u64) {
        if !self.line.is_empty() {
            let reason = if self.line.len() > LINE_LIMIT {
                "line too long"
            } else {
                "partial final line"
            };
            self.record_diagnostic(end_host_us, reason);
        }
        (self.diagnostics, self.dropped)
    }
}

/// Collect the device messages from a [Parser] and append the capture's end marker.
pub fn parse(blocks: &[(u64, &[u8])], end_host_us: u64) -> Parsed {
    let mut parser = Parser::new();
    let mut raws = Vec::new();
    for &(host_us, block) in blocks {
        parser.push(host_us, block, &mut |raw| raws.push(raw));
    }
    let (diagnostics, dropped_diagnostics) = parser.finish(end_host_us);
    raws.push(Raw {
        seq: None,
        tick_us: None,
        host_us: end_host_us,
        kind: Kind::CaptureStatus(Status::Complete),
    });
    Parsed {
        raws,
        diagnostics,
        dropped_diagnostics,
    }
}

pub fn compare_parsed(baseline: &Parsed, candidate: &Parsed) -> Report {
    if [baseline, candidate]
        .iter()
        .any(|p| !p.diagnostics.is_empty() || p.dropped_diagnostics > 0)
    {
        return inconclusive("malformed input".into());
    }
    compare_raw(&baseline.raws, &candidate.raws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resolve, Kind::*, Verdict};
    use proptest::prelude::*;

    const VALID: &[u8] = b"0,0,BOOT\n1,1000,READY\r\n2,2000,READING,1,-2.5\n3,3000,TIMEOUT,2\n";

    #[test]
    fn byte_at_a_time_matches_collected_input() {
        let over = [vec![b'x'; LINE_LIMIT + 8], b"\n1,0,READY\n".to_vec()].concat();
        for bytes in [
            VALID,
            b"bad\r\n0,0,BOOT\n\nunfinished",
            &over,
            &[b'\n'; 101],
        ] {
            let mut expected = parse(&[(10, bytes)], 20);
            let mut parser = Parser::new();
            let mut raws = Vec::new();
            for byte in bytes {
                parser.push(10, std::slice::from_ref(byte), &mut |r| raws.push(r));
            }
            let (diagnostics, dropped_diagnostics) = parser.finish(20);
            assert_eq!(
                expected.raws.pop().unwrap().kind,
                CaptureStatus(Status::Complete)
            );
            assert_eq!(
                Parsed {
                    raws,
                    diagnostics,
                    dropped_diagnostics
                },
                expected
            );
        }
    }

    #[test]
    fn line_completion_and_recovery() {
        let p = parse(
            &[
                (10, b"0,0,BO"),
                (11, b""),
                (20, b"OT\r"),
                (30, b"\n\nbad line\n1,1000,RE"),
                (40, b"ADY\n2,2000,TIMEOUT,2"),
            ],
            90,
        );
        assert_eq!(
            p.raws,
            [
                Raw::device(0, 0, 30, Boot),
                Raw::device(1, 1000, 40, SensorReady),
                Raw {
                    seq: None,
                    tick_us: None,
                    host_us: 90,
                    kind: CaptureStatus(Status::Complete)
                },
            ]
        );
        assert_eq!(p.diagnostics.len(), 3);
        assert_eq!(p.diagnostics[0].raw, b"");
        assert_eq!(p.diagnostics[1].raw, b"bad line");
        assert_eq!(p.diagnostics[1].host_us, 30);
        assert_eq!(p.diagnostics[2].reason, "partial final line");
        assert_eq!(p.diagnostics[2].host_us, 90);
        let good = parse(&[(10, VALID)], 90);
        for report in [compare_parsed(&p, &good), compare_parsed(&good, &p)] {
            assert_eq!(report.verdict, Verdict::Inconclusive);
            assert_eq!(report.reason.as_deref(), Some("malformed input"));
            assert!(report.findings.is_empty());
        }
    }

    #[test]
    fn diagnostic_cap_counts_every_rejected_line() {
        let bytes = vec![b'\n'; 20_000_000];
        let p = parse(&[(1, &bytes)], 2);
        assert_eq!(p.diagnostics.len(), 100);
        assert_eq!(p.dropped_diagnostics, 19_999_900);
    }

    #[test]
    fn diagnostic_limit_and_dropped_only_evidence() {
        let mut blocks = vec![(1, b"\n".as_slice()); 100];
        let full = parse(&blocks, 2);
        assert_eq!(full.diagnostics.len(), 100);
        assert_eq!(full.dropped_diagnostics, 0);
        blocks.push((2, b"x")); // The partial final line also counts.
        let mut overflow = parse(&blocks, 3);
        assert_eq!(overflow.diagnostics.len(), 100);
        assert_eq!(overflow.dropped_diagnostics, 1);
        assert_eq!(overflow.diagnostics[99].host_us, 1);
        overflow.diagnostics.clear();
        let good = parse(&[(1, VALID)], 2);
        for report in [
            compare_parsed(&overflow, &good),
            compare_parsed(&good, &overflow),
        ] {
            assert_eq!(report.verdict, Verdict::Inconclusive);
            assert_eq!(report.reason.as_deref(), Some("malformed input"));
            assert!(report.findings.is_empty());
        }
    }

    #[test]
    fn celsius_requires_digits_on_both_sides_of_a_decimal_point() {
        for number in ["+5", "5.", ".5", "1e3", "-2.5E-1", "-.5", "1.2.3"] {
            let line = format!("2,1000,READING,1,{number}\n");
            let p = parse(&[(1, line.as_bytes())], 2);
            assert_eq!(p.diagnostics.len(), 1, "{number}");
            assert_eq!(p.diagnostics[0].reason, "invalid Celsius value");
            assert_eq!(p.raws.len(), 1);
        }
        for (number, expected) in [("27.0", 27.0_f64), ("-2.5", -2.5), ("0", 0.0), ("-0", -0.0)] {
            let line = format!("2,1000,READING,1,{number}\n");
            let blocks: Vec<_> = line.as_bytes().chunks(1).map(|b| (1, b)).collect();
            let p = parse(&blocks, 2);
            assert!(p.diagnostics.is_empty());
            let Reading { celsius, .. } = p.raws[0].kind else {
                panic!("missing reading")
            };
            assert_eq!(celsius.to_bits(), expected.to_bits());
        }
    }

    #[test]
    fn capture_end_adds_only_the_host_gap() {
        let blocks = [(50, b"0,6000,BOOT\n".as_slice()), (100, b"1,7999,READY\n")];
        let events = resolve(&parse(&blocks, 101).raws).unwrap();
        assert_eq!(events[1].ms, 1);
        assert_eq!(events[2].ms, 2); // 1,999 device us plus 1 host us.
        assert!(resolve(&parse(&blocks, 99).raws).is_err());
    }

    #[test]
    fn length_limit_excludes_the_terminator() {
        let mut line = vec![b'0'; 65_536 - b",0,BOOT".len()];
        line.extend_from_slice(b",0,BOOT");
        for end in [b"\n".as_slice(), b"\r\n"] {
            let p = parse(&[(1, &line), (2, end)], 3);
            assert!(p.diagnostics.is_empty());
            assert_eq!(p.raws[0], Raw::device(0, 0, 2, Boot));
        }
        let p = parse(&[(1, b"0"), (2, &line), (3, b"\n1,1,READY\n")], 4);
        assert_eq!(p.diagnostics.len(), 1);
        assert_eq!(p.diagnostics[0].reason, "line too long");
        assert_eq!(p.diagnostics[0].raw, [b'0'; 64]);
        assert_eq!(p.diagnostics[0].host_us, 3);
        assert_eq!(p.raws[0], Raw::device(1, 1, 3, SensorReady));
    }

    #[test]
    fn bad_fields_do_not_escape_or_hide_the_next_message() {
        let bad: &[&[u8]] = &[
            b"1,0,READING,1,nan",
            b"1,0,READING,1,inf",
            b"1,0,READING,1,1e999",
            b"4294967296,0,BOOT",
            b"1,4294967296,READY",
            b"2,0,TIMEOUT,4294967296",
            b"-1,0,BOOT",
            b"0,-1,READY",
            b"1,0,READING,-1,22.1",
            b"1,,BOOT",
            b"1,0,BOOT,",
            b"1,0,READING,2",
            b"1,0,READING,2,3,4",
            b"1, 0,READY",
            b"1,0,READING,2, 23",
            b"1,0,COMPLETE",
            b"\xef\xbb\xbf0,0,BOOT",
            b"0,0,\xff",
            b"0,0,BO\0OT",
            b"0,0,BOOT\r1,0,READY",
        ];
        for line in bad {
            let p = parse(&[(1, line), (2, b"\n0,0,BOOT\n")], 3);
            assert_eq!(p.diagnostics.len(), 1, "{line:?}");
            assert_eq!(p.diagnostics[0].raw, *line);
            assert_eq!(p.raws.len(), 2);
            assert_eq!(p.raws[0], Raw::device(0, 0, 2, Boot));
        }
        let p = parse(&[(1, b"1,0,READING,1,-0\n2,1,READING,2,-3.2\n")], 2);
        assert!(p.diagnostics.is_empty());
        assert!(
            matches!(p.raws[0].kind, Reading { celsius, .. } if celsius == 0.0 && celsius.is_sign_negative())
        );
        assert_eq!(
            p.raws[1].kind,
            Reading {
                id: 2,
                celsius: -3.2
            }
        );
    }

    #[test]
    fn empty_input_and_backwards_host_times() {
        let empty = parse(&[], 1);
        assert_eq!(empty, parse(&[(1, b"")], 1));
        assert!(empty.diagnostics.is_empty());
        assert_eq!(
            compare_parsed(&empty, &empty).verdict,
            Verdict::Inconclusive
        );
        let p = parse(&[(u64::MAX, b"0,0,BOOT\n"), (0, b"1,1000,READY\n")], 1_000);
        let events = resolve(&p.raws).unwrap();
        assert_eq!((events[1].ms, events[2].ms), (1, 2));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn arbitrary_cuts_preserve_messages(cuts in prop::collection::vec(any::<bool>(), VALID.len())) {
            let mut start = 0;
            let mut blocks = Vec::new();
            for (end, cut) in cuts.into_iter().enumerate() {
                if cut {
                    blocks.push((end as u64, &VALID[start..end]));
                    start = end;
                }
            }
            blocks.push((100, &VALID[start..]));
            let mut got = parse(&blocks, 200);
            let expected = parse(&[(0, VALID)], 200);
            for raw in &mut got.raws {
                if raw.seq.is_some() { raw.host_us = 0; }
            }
            prop_assert_eq!(got, expected);
        }

        #[test]
        fn interleaved_garbage_preserves_messages(
            junk in prop::collection::vec(any::<u8>(), 0..100), positions in 1u8..16,
        ) {
            let mut bytes = Vec::new();
            for (i, line) in VALID.split_inclusive(|&b| b == b'\n').enumerate() {
                if positions & (1 << i) != 0 {
                    bytes.push(b'!');
                    bytes.extend(junk.iter().copied().filter(|&b| b != b'\n'));
                    bytes.push(b'\n');
                }
                bytes.extend_from_slice(line);
            }
            let got = parse(&[(0, &bytes)], 200);
            prop_assert_eq!(got.raws, parse(&[(0, VALID)], 200).raws);
            prop_assert_eq!(got.diagnostics.len(), positions.count_ones() as usize);
        }
    }
}
