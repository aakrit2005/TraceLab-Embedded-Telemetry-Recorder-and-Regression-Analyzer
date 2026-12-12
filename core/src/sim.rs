use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    StartupDelayMs(u64),
    Timeout(u32),
    Silence(u32),
}

impl FromStr for Fault {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Some(n) = text
            .strip_prefix("startup_delay=")
            .and_then(|s| s.strip_suffix("ms"))
        {
            if n.bytes().all(|b| b.is_ascii_digit()) {
                return n
                    .parse()
                    .map(Self::StartupDelayMs)
                    .map_err(|_| "invalid delay");
            }
            return Err("invalid delay");
        }
        let (name, id) = text.split_once("@reading").ok_or("unknown fault")?;
        let id = match id {
            "1" => 1,
            "2" => 2,
            "3" => 3,
            _ => return Err("unknown reading"),
        };
        match name {
            "timeout" => Ok(Self::Timeout(id)),
            "silence" => Ok(Self::Silence(id)),
            _ => Err("unknown fault"),
        }
    }
}

#[derive(Debug)]
pub struct Scenario {
    pub seed: u64,
    pub faults: Vec<Fault>,
    pub horizon_us: u64,
}

impl Default for Scenario {
    fn default() -> Self {
        Self {
            seed: 0,
            faults: Vec::new(),
            horizon_us: 1_500_000,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Sim {
    pub lines: Vec<(u64, String)>,
    pub end_us: u64,
}

pub fn simulate(scenario: &Scenario) -> Result<Sim, &'static str> {
    use Fault::*;
    let mut delay = None;
    let mut faults = [None; 3];
    for &fault in &scenario.faults {
        match fault {
            StartupDelayMs(ms) => {
                if delay.replace(ms).is_some() {
                    return Err("duplicate startup delay");
                }
            }
            Timeout(id) | Silence(id) => {
                if !(1..=3).contains(&id) {
                    return Err("unknown reading");
                }
                if faults[(id - 1) as usize].replace(fault).is_some() {
                    return Err("conflicting reading faults");
                }
            }
        }
    }
    let ready = delay
        .unwrap_or(0)
        .checked_mul(1_000)
        .and_then(|d| d.checked_add(800_000))
        .ok_or("startup delay overflow")?;
    let mut sim = Sim {
        lines: vec![(0, "0,0,BOOT\n".into())],
        end_us: scenario.horizon_us,
    };
    if ready > sim.end_us {
        return Ok(sim);
    }
    if ready > u64::from(u32::MAX) {
        return Err("tick out of range");
    }
    sim.lines.push((ready, format!("1,{ready},READY\n")));
    for (i, base) in [2700, 2800, 2810].into_iter().enumerate() {
        let id = i as u64 + 1;
        let t = ready + id * 100_000;
        if t > sim.end_us || matches!(faults[i], Some(Silence(_))) {
            break;
        }
        if t > u64::from(u32::MAX) {
            return Err("tick out of range");
        }
        let seq = id + 1;
        let line = if matches!(faults[i], Some(Timeout(_))) {
            format!("{seq},{t},TIMEOUT,{id}\n")
        } else {
            // SplitMix64 at position id. Skipped readings never advance another ID's noise.
            let mut z = scenario
                .seed
                .wrapping_add(id.wrapping_mul(0x9e3779b97f4a7c15));
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^= z >> 31;
            let hundredths = base + (z % 21) as i32 - 10;
            format!(
                "{seq},{t},READING,{id},{}.{:02}\n",
                hundredths / 100,
                hundredths % 100
            )
        };
        sim.lines.push((t, line));
    }
    Ok(sim)
}

pub fn chunk(sim: &Sim, max_block: usize) -> Vec<(u64, Vec<u8>)> {
    let mut blocks = Vec::new();
    let mut bytes = Vec::new();
    let mut last_us = 0;
    for (host_us, line) in &sim.lines {
        for byte in line.bytes() {
            last_us = *host_us;
            bytes.push(byte);
            if bytes.len() == max_block.max(1) {
                blocks.push((last_us, std::mem::take(&mut bytes)));
            }
        }
    }
    if !bytes.is_empty() {
        blocks.push((last_us, bytes));
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::{Fault::*, *};

    #[test]
    fn seed_repeats_and_faults_preserve_other_values() {
        let mut scenario = Scenario {
            seed: 42,
            ..Scenario::default()
        };
        let a = simulate(&scenario).unwrap();
        assert_eq!(a, simulate(&scenario).unwrap());
        assert_eq!(
            a.lines,
            [
                (0, "0,0,BOOT\n".into()),
                (800_000, "1,800000,READY\n".into()),
                (900_000, "2,900000,READING,1,27.09\n".into()),
                (1_000_000, "3,1000000,READING,2,28.09\n".into()),
                (1_100_000, "4,1100000,READING,3,28.00\n".into()),
            ]
        );
        scenario.faults = vec![Timeout(2)];
        let b = simulate(&scenario).unwrap();
        assert_eq!(b.lines[3].1, "3,1000000,TIMEOUT,2\n");
        assert_eq!(b.lines[2], a.lines[2]);
        assert_eq!(b.lines[4], a.lines[4]);

        scenario.faults = vec![Silence(2)];
        let silent = simulate(&scenario).unwrap();
        assert_eq!(silent.lines, a.lines[..3]);
        assert_eq!(silent.end_us, 1_500_000);
        scenario.faults = vec![StartupDelayMs(120)];
        scenario.horizon_us = 1_020_000;
        let delayed = simulate(&scenario).unwrap();
        assert_eq!(delayed.lines.len(), 3);
        assert_eq!(delayed.lines[2].1, "2,1020000,READING,1,27.09\n");
    }

    #[test]
    fn invalid_faults_are_rejected() {
        for name in [
            "noise",
            "restart@reading1",
            "timeout@reading0",
            "silence@reading4",
            "startup_delay=-1ms",
            "startup_delay=10",
        ] {
            assert!(name.parse::<Fault>().is_err());
        }
        for faults in [
            vec![Timeout(2), Silence(2)],
            vec![Timeout(1), Timeout(1)],
            vec![StartupDelayMs(1), StartupDelayMs(2)],
            vec![StartupDelayMs(u64::MAX)],
            vec![Silence(0)],
            vec![Timeout(4)],
        ] {
            assert!(simulate(&Scenario {
                faults,
                ..Scenario::default()
            })
            .is_err());
        }
    }

    #[test]
    fn block_time_follows_the_last_byte_across_lines() {
        let sim = Sim {
            lines: vec![(10, "ab\n".into()), (20, "cd\n".into())],
            end_us: 30,
        };
        assert_eq!(
            chunk(&sim, 2),
            [
                (10, b"ab".to_vec()),
                (20, b"\nc".to_vec()),
                (20, b"d\n".to_vec())
            ]
        );
        assert_eq!(chunk(&sim, usize::MAX), [(20, b"ab\ncd\n".to_vec())]);
    }
}
