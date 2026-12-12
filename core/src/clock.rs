use super::{compare, inconclusive, Event, Kind, Report, DEMO};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Raw {
    pub seq: Option<u32>,
    pub tick_us: Option<u32>,
    pub host_us: u64,
    pub kind: Kind,
}

impl Raw {
    pub fn device(seq: u32, tick_us: u32, host_us: u64, kind: Kind) -> Self {
        Self {
            seq: Some(seq),
            tick_us: Some(tick_us),
            host_us,
            kind,
        }
    }
}

pub fn resolve(raw: &[Raw]) -> Result<Vec<Event>, &'static str> {
    let mut events = Vec::with_capacity(raw.len());
    let mut elapsed_us = 0_i128;
    let mut previous: Option<&Raw> = None;
    for current in raw {
        match (current.seq, current.tick_us, current.kind) {
            (Some(_), Some(_), Kind::Boot) => elapsed_us = 0,
            (None, None, Kind::CaptureStatus(_)) => {
                let prev = previous.ok_or("Boot missing")?;
                let delta = current
                    .host_us
                    .checked_sub(prev.host_us)
                    .ok_or("capture ended before last message")?;
                elapsed_us += i128::from(delta);
            }
            (Some(seq), Some(tick), _) => {
                let prev = previous.ok_or("Boot missing")?;
                let prev_tick = prev.tick_us.ok_or("device message after capture end")?;
                if prev.seq.map(|s| s.wrapping_add(1)) != Some(seq) {
                    return Err("sequence gap");
                }
                let d = i128::from(tick.wrapping_sub(prev_tick));
                let h = i128::from(current.host_us) - i128::from(prev.host_us);
                if tick < prev_tick {
                    if (h - d).abs() > DEMO.jitter_us {
                        return Err("ambiguous timer transition");
                    }
                } else if h - d >= (1_i128 << 32) - DEMO.jitter_us {
                    return Err("missed timer wrap");
                }
                elapsed_us += d;
            }
            _ => return Err("missing sequence or tick"),
        }
        // Keep the sub-millisecond remainder across events and wraps.
        events.push(Event {
            ms: i64::try_from(elapsed_us / 1_000).map_err(|_| "device time overflow")?,
            kind: current.kind,
        });
        previous = Some(current);
    }
    Ok(events)
}

pub fn compare_raw(baseline: &[Raw], candidate: &[Raw]) -> Report {
    let a = match resolve(baseline) {
        Ok(events) => events,
        Err(reason) => return inconclusive(format!("baseline clock: {reason}")),
    };
    let b = match resolve(candidate) {
        Ok(events) => events,
        Err(reason) => return inconclusive(format!("candidate clock: {reason}")),
    };
    compare(&a, &b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind::*, Status::Complete, Verdict};

    #[test]
    fn wrap_adds_exactly_ten_microseconds() {
        let events = resolve(&[
            Raw::device(0, 4_294_967_290, 0, Boot),
            Raw::device(1, 4, 10, SensorReady),
            Raw::device(2, 993, 999, Timeout { id: 1 }),
            Raw::device(3, 994, 1_000, CaptureStatus(Complete)),
        ])
        .unwrap();
        // The 10 us carry plus 989 us must be below 1 ms, plus 990 exactly 1 ms.
        assert_eq!(
            events.iter().map(|e| e.ms).collect::<Vec<_>>(),
            [0, 0, 0, 1]
        );
    }

    #[test]
    fn sequence_gap_takes_precedence_over_tick_drop() {
        let run = [
            Raw::device(0, 4_294_967_290, 0, Boot),
            Raw::device(2, 4, 10, SensorReady),
        ];
        assert_eq!(resolve(&run), Err("sequence gap"));
        let report = compare_raw(&run, &[]);
        assert_eq!(report.verdict, Verdict::Inconclusive);
        assert_eq!(
            report.reason.as_deref(),
            Some("baseline clock: sequence gap")
        );
        assert!(report.findings.is_empty());
    }

    #[test]
    fn sequence_wrap_and_restart_use_the_previous_device_message() {
        let mut run = [
            Raw::device(u32::MAX - 1, 0, 0, Boot),
            Raw::device(u32::MAX, 1000, 1000, SensorReady),
            Raw::device(0, 2000, 2000, Timeout { id: 1 }),
            Raw::device(40, 0, 3000, Boot),
            Raw::device(41, 1000, 4000, SensorReady),
        ];
        let events = resolve(&run).unwrap();
        assert_eq!((events[2].ms, events[3].ms, events[4].ms), (2, 0, 1));
        run[4].seq = Some(42);
        assert_eq!(resolve(&run), Err("sequence gap"));
        run[4].kind = Boot;
        assert_eq!(resolve(&run).unwrap()[4].ms, 0);
    }

    #[test]
    fn missed_wrap_uses_host_minus_device_delta() {
        let start = Raw::device(0, 0, 0, Boot);
        let last = Raw::device(1, 123, 4_294_957_419, SensorReady);
        assert_eq!(resolve(&[start, last]), Err("missed timer wrap"));
        assert!(resolve(&[
            start,
            Raw {
                host_us: last.host_us - 1,
                ..last
            }
        ])
        .is_ok());
    }

    #[test]
    fn jitter_is_inclusive_when_tick_and_sequence_wrap_together() {
        let start = Raw::device(u32::MAX, u32::MAX, 20_000, Boot);
        // d = 1. Exercise both signs of h - d, including a backwards host clock.
        for host in [10_001, 30_001] {
            let run = [start, Raw::device(0, 0, host, SensorReady)];
            assert_eq!(resolve(&run).unwrap()[1].ms, 0);
        }
        for host in [10_000, 30_002, u64::MAX] {
            let run = [start, Raw::device(0, 0, host, SensorReady)];
            assert_eq!(resolve(&run), Err("ambiguous timer transition"));
        }
    }

    #[test]
    fn zero_delta_and_extreme_host_times() {
        let start = Raw::device(0, 0, u64::MAX, Boot);
        let same = Raw::device(1, 0, 0, SensorReady);
        assert_eq!(resolve(&[start, same]).unwrap()[1].ms, 0);
        let gap = [
            Raw::device(0, 0, 0, Boot),
            Raw::device(1, 0, u64::MAX, SensorReady),
        ];
        assert_eq!(resolve(&gap), Err("missed timer wrap"));
        let drop = [Raw::device(0, u32::MAX, u64::MAX, Boot), same];
        assert_eq!(resolve(&drop), Err("ambiguous timer transition"));
    }

    #[test]
    fn empty_single_and_consecutive_boots() {
        let a = Raw::device(99, u32::MAX, u64::MAX, Boot);
        let b = Raw::device(0, 0, 0, Boot);
        let ready = Raw::device(1, 2_000, 2_000, SensorReady);
        assert!(resolve(&[]).unwrap().is_empty());
        assert_eq!(resolve(&[a]).unwrap()[0].ms, 0);
        assert_eq!(resolve(&[ready]), Err("Boot missing"));
        let run = resolve(&[a, b, ready]).unwrap();
        assert_eq!((run[0].ms, run[1].ms, run[2].ms), (0, 0, 2));
        assert_eq!(compare_raw(&[a], &[]).verdict, Verdict::Inconclusive);
    }
}
