use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub mod capture;
mod clock;
mod parser;
pub mod record;
pub mod samples;
mod sim;
pub mod view;
pub use clock::{compare_raw, resolve, Raw};
pub use parser::{compare_parsed, parse, Diagnostic, Parsed, Parser};
pub use sim::{chunk, simulate, Fault, Scenario, Sim};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub ms: i64,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Kind {
    Boot,
    SensorReady,
    Reading { id: u32, celsius: f64 },
    Timeout { id: u32 },
    CaptureStatus(Status),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Status {
    Complete,
    Interrupted,
}

struct Policy {
    readings: usize,
    startup_ms: i64,
    reading_ms: i64,
    celsius: f64,
    jitter_us: i128,
}

const DEMO: Policy = Policy {
    readings: 3,
    startup_ms: 150,
    reading_ms: 10,
    celsius: 0.5,
    jitter_us: 10_000,
};

#[derive(Debug, PartialEq, Serialize)]
pub enum Verdict {
    Pass,
    Regression,
    Inconclusive,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub verdict: Verdict,
    pub reason: Option<String>,
    pub startup_delta_ms: Option<i64>,
    pub matched_ids: Vec<u32>,
    pub findings: Vec<Finding>,
    pub first_divergence: Option<Finding>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Finding {
    pub aligned_ms: i64,
    pub baseline_ms: Option<i64>,
    pub candidate_ms: Option<i64>,
    #[serde(flatten)]
    pub issue: Issue,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "kind")]
pub enum Issue {
    StartupDrift,
    Restart,
    Missing {
        reading_id: u32,
    },
    Extra {
        reading_id: u32,
    },
    Timeout {
        reading_id: u32,
    },
    TimeDrift {
        reading_id: u32,
        delta_ms: i64,
    },
    ValueDrift {
        reading_id: u32,
        baseline_c: f64,
        candidate_c: f64,
    },
}

struct Sample {
    id: u32,
    ms: i64,
    celsius: Option<f64>, // None is an explicit timeout.
}

struct Run {
    ready_ms: i64,
    startup_ms: i64,
    observed_through: i64,
    restarted: bool,
    samples: Vec<Sample>,
    extras: Vec<Finding>,
}

fn observe(events: &[Event], required: Option<&[Sample]>) -> Result<Run, &'static str> {
    use Kind::*;
    if events
        .iter()
        .any(|e| e.kind == CaptureStatus(Status::Interrupted))
    {
        return Err("capture interrupted");
    }
    let mut observed_through = events
        .iter()
        .filter(|e| e.kind == CaptureStatus(Status::Complete))
        .map(|e| e.ms)
        .max()
        .ok_or("capture status missing")?;
    if events.iter().any(|e| e.ms < 0) {
        return Err("negative device time");
    }
    let index = events
        .iter()
        .position(|e| e.kind == SensorReady)
        .ok_or("SensorReady missing")?;
    let ready_ms = events[index].ms;
    let mut boots = events.iter().enumerate().filter(|(_, e)| e.kind == Boot);
    let (_, boot) = boots
        .next()
        .filter(|(pos, _)| *pos < index)
        .ok_or("Boot missing")?;
    if boot.ms > ready_ms {
        return Err("SensorReady before Boot");
    }
    // Capture status applies to the whole run. Only the first epoch is comparable.
    let restart = boots.next();
    let events = if let Some((pos, _)) = restart {
        if required.is_none() {
            return Err("restart");
        }
        if pos < index {
            return Err("restart before SensorReady");
        }
        observed_through = events[pos - 1].ms;
        &events[..pos]
    } else {
        events
    };
    if observed_through < ready_ms {
        return Err("capture ended before SensorReady");
    }

    let mut samples = Vec::new();
    let mut extras = Vec::new();
    let mut seen = HashSet::new();
    for (pos, &Event { ms, kind }) in events.iter().enumerate() {
        if required.is_none() && pos < index {
            continue;
        }
        let (id, celsius) = match kind {
            Reading { id, celsius } if celsius.is_finite() => (id, Some(celsius)),
            Reading { .. } => return Err("non-finite reading"),
            Timeout { id } => (id, None),
            _ => continue,
        };
        if let Some(required) = required {
            // Only the first eligible outcome consumes a required ID.
            if pos < index
                || ms < ready_ms
                || !required.iter().any(|x| x.id == id)
                || !seen.insert(id)
            {
                extras.push(Finding {
                    aligned_ms: ms - ready_ms,
                    baseline_ms: None,
                    candidate_ms: Some(ms),
                    issue: Issue::Extra { reading_id: id },
                });
                continue;
            }
        } else if ms < ready_ms {
            return Err("reading time before SensorReady");
        } else if !seen.insert(id) {
            return Err("duplicate reading ID");
        }
        samples.push(Sample { id, ms, celsius });
    }
    Ok(Run {
        ready_ms,
        startup_ms: ready_ms - boot.ms,
        observed_through,
        restarted: restart.is_some(),
        samples,
        extras,
    })
}

pub fn inconclusive(reason: String) -> Report {
    Report {
        verdict: Verdict::Inconclusive,
        reason: Some(reason),
        startup_delta_ms: None,
        matched_ids: vec![],
        findings: vec![],
        first_divergence: None,
    }
}

pub fn compare(baseline: &[Event], candidate: &[Event]) -> Report {
    let a = match observe(baseline, None) {
        Ok(run) => run,
        Err(reason) => return inconclusive(format!("baseline {reason}")),
    };
    if a.samples.len() < DEMO.readings {
        return inconclusive("baseline too few reading outcomes".into());
    }
    let required = &a.samples[..DEMO.readings];
    let b = match observe(candidate, Some(required)) {
        Ok(run) => run,
        Err(reason) => return inconclusive(format!("candidate {reason}")),
    };

    let startup_delta = b.startup_ms - a.startup_ms;
    let mut findings = b.extras;
    let mut matched_ids = Vec::new();
    if startup_delta.abs() > DEMO.startup_ms {
        findings.push(Finding {
            aligned_ms: 0,
            baseline_ms: Some(a.ready_ms),
            candidate_ms: Some(b.ready_ms),
            issue: Issue::StartupDrift,
        });
    }

    for x in required {
        let reading_id = x.id;
        let Some(baseline_c) = x.celsius else {
            return inconclusive(format!("baseline reading {reading_id} timed out"));
        };
        let expected_ms = x.ms - a.ready_ms;
        let Some(y) = b.samples.iter().find(|s| s.id == reading_id) else {
            // A deadline beyond i64::MAX cannot have been observed.
            let deadline =
                i128::from(b.ready_ms) + i128::from(expected_ms) + i128::from(DEMO.reading_ms);
            if i128::from(b.observed_through) < deadline {
                if b.restarted {
                    continue;
                }
                return inconclusive(format!(
                    "observation ended before reading {reading_id} was due"
                ));
            }
            findings.push(Finding {
                aligned_ms: expected_ms,
                baseline_ms: Some(x.ms),
                candidate_ms: None,
                issue: Issue::Missing { reading_id },
            });
            continue;
        };
        let aligned_ms = y.ms - b.ready_ms;
        let finding = |issue| Finding {
            aligned_ms,
            baseline_ms: Some(x.ms),
            candidate_ms: Some(y.ms),
            issue,
        };
        let Some(candidate_c) = y.celsius else {
            findings.push(finding(Issue::Timeout { reading_id }));
            continue;
        };
        matched_ids.push(reading_id);
        let delta_ms = aligned_ms - expected_ms;
        if delta_ms.abs() > DEMO.reading_ms {
            findings.push(finding(Issue::TimeDrift {
                reading_id,
                delta_ms,
            }));
        }
        let low = baseline_c.min(candidate_c);
        let high = baseline_c.max(candidate_c);
        if high - low > DEMO.celsius + 1e-9 {
            findings.push(finding(Issue::ValueDrift {
                reading_id,
                baseline_c,
                candidate_c,
            }));
        }
    }

    if b.restarted {
        findings.push(Finding {
            aligned_ms: b.observed_through - b.ready_ms,
            baseline_ms: None,
            candidate_ms: None,
            issue: Issue::Restart,
        });
    }
    findings.sort_by_key(|f| f.aligned_ms);
    Report {
        verdict: if findings.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Regression
        },
        reason: None,
        startup_delta_ms: Some(startup_delta),
        matched_ids,
        first_divergence: findings.first().copied(),
        findings,
    }
}

#[cfg(test)]
mod tests;
