use super::{Kind::*, Status::*, Verdict::*, *};
use proptest::prelude::*;

const fn r(ms: i64, id: u32, celsius: f64) -> Event {
    Event {
        ms,
        kind: Reading { id, celsius },
    }
}

const A: [Event; 6] = [
    Event { ms: 0, kind: Boot },
    Event {
        ms: 800,
        kind: SensorReady,
    },
    r(900, 1, 27.0),
    r(1000, 2, 28.0),
    r(1100, 3, 28.1),
    Event {
        ms: 1100,
        kind: CaptureStatus(Complete),
    },
];

#[test]
fn inclusive_limits_in_both_directions() {
    for (index, at, over) in [
        (
            0,
            Event {
                ms: 150,
                kind: Boot,
            },
            Event {
                ms: 151,
                kind: Boot,
            },
        ),
        (2, r(910, 1, 27.0), r(911, 1, 27.0)),
        (2, r(900, 1, 27.500000000000004), r(900, 1, 27.500000002)),
    ] {
        let mut b = A;
        b[index] = at;
        assert_eq!(compare(&A, &b).verdict, Pass);
        assert_eq!(compare(&b, &A).verdict, Pass);
        b[index] = over;
        assert_eq!(compare(&A, &b).verdict, Regression);
        assert_eq!(compare(&b, &A).verdict, Regression);
    }
}

#[test]
fn sweep_decimal_value_limit() {
    let (mut a, mut b) = (A, A);
    for scale in [10, 100] {
        for k in -2000..2000 {
            a[2] = r(900, 1, f64::from(k) / f64::from(scale));
            for step in [scale / 2, scale / 2 + 1] {
                b[2] = r(900, 1, f64::from(k + step) / f64::from(scale));
                let expected = if step == scale / 2 { Pass } else { Regression };
                assert_eq!(
                    compare(&a, &b).verdict,
                    expected,
                    "{k}/{scale} + {step}/{scale}"
                );
                assert_eq!(compare(&b, &a).verdict, expected, "{k}/{scale} reversed");
            }
        }
    }
}

#[test]
fn decimal_boundary_is_inclusive() {
    let (mut a, mut b) = (A, A);
    for (low, high) in [(3.9, 4.4), (-4.4, -3.9)] {
        a[2] = r(900, 1, low);
        b[2] = r(900, 1, high);
        assert_eq!(compare(&a, &b).verdict, Pass);
        assert_eq!(compare(&b, &a).verdict, Pass);
    }
}

#[test]
fn inadequate_evidence_suppresses_all_findings() {
    let mut b = A;
    b[2] = Event {
        ms: 900,
        kind: Timeout { id: 1 },
    };
    for (i, event) in [
        (
            5,
            Event {
                ms: 1100,
                kind: CaptureStatus(Interrupted),
            },
        ),
        (
            1,
            Event {
                ms: 800,
                kind: Boot,
            },
        ),
        (3, r(i64::MIN, 2, 28.0)),
    ] {
        let mut bad = b;
        bad[i] = event;
        let report = compare(&A, &bad);
        assert_eq!(report.verdict, Inconclusive);
        assert!(report.findings.is_empty() && report.first_divergence.is_none());
    }
    assert_eq!(compare(&A, &[]).verdict, Inconclusive);
    assert_eq!(compare(&A, &A[..5]).verdict, Inconclusive);
}

#[test]
fn extra_id_does_not_cover_a_missing_outcome() {
    for id in [3, 4] {
        let mut b = A;
        b[2].kind = Timeout { id: 1 };
        b[3] = r(1000, id, 28.0);
        let report = compare(&A, &b);
        assert_eq!(report.verdict, Regression);
        assert_eq!(report.matched_ids, [3]);
        let issues: Vec<_> = report.findings.iter().map(|f| f.issue).collect();
        assert!(issues.contains(&Issue::Timeout { reading_id: 1 }));
        assert!(issues.contains(&Issue::Missing { reading_id: 2 }));
        assert!(issues.contains(&Issue::Extra { reading_id: id }));
    }
}

#[test]
fn only_the_first_eligible_reading_matches() {
    let mut b = A.to_vec();
    b.insert(1, r(790, 1, 17.0));
    b.insert(4, r(910, 1, 18.0));
    let report = compare(&A, &b);
    assert_eq!(report.verdict, Regression);
    assert_eq!(report.matched_ids, [1, 2, 3]);
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.findings[0].aligned_ms, -10);
    assert_eq!(report.findings[1].aligned_ms, 110);
    for finding in report.findings {
        assert_eq!(finding.issue, Issue::Extra { reading_id: 1 });
        assert_eq!(finding.baseline_ms, None);
    }
    assert_eq!(compare(&b, &A).verdict, Inconclusive);
}

#[test]
fn match_by_id_and_order_by_aligned_time() {
    let mut b = A;
    b.swap(2, 4);
    assert_eq!(compare(&A, &b).verdict, Pass);
    b[2] = Event {
        ms: 800,
        kind: Timeout { id: 3 },
    };
    b[4] = Event {
        ms: i64::MAX,
        kind: Timeout { id: 1 },
    };
    let report = compare(&A, &b);
    assert_eq!(report.matched_ids, [2]);
    assert_eq!(report.findings.len(), 2);
    assert_eq!(
        report.first_divergence.unwrap().issue,
        Issue::Timeout { reading_id: 3 }
    );
    assert_eq!(report.findings[1].issue, Issue::Timeout { reading_id: 1 });
}

#[test]
fn latest_complete_controls_silence_regardless_of_event_order() {
    let mut b = [A[0], A[1], A[5], A[2], A[3], A[5]];
    b[5].ms = 799;
    for (end, expected) in [
        (799, Inconclusive),
        (1109, Inconclusive),
        (1110, Regression),
        (1111, Regression),
    ] {
        b[2].ms = end;
        let report = compare(&A, &b);
        assert_eq!(report.verdict, expected);
        if expected == Regression {
            assert_eq!(report.matched_ids, [1, 2]);
            assert_eq!(report.findings.len(), 1);
            assert_eq!(report.findings[0].issue, Issue::Missing { reading_id: 3 });
        } else {
            assert!(report.findings.is_empty());
        }
    }
    assert_eq!(compare(&b, &A).verdict, Inconclusive);
    b[5].kind = CaptureStatus(Interrupted);
    assert_eq!(compare(&A, &b).verdict, Inconclusive);
}

#[test]
fn deadlines_at_and_beyond_i64_max() {
    let mut b = [A[0], A[1], A[5]];
    b[1].ms = i64::MAX - 310;
    b[2].ms = i64::MAX;
    let report = compare(&A, &b);
    assert_eq!(report.verdict, Regression);
    assert_eq!(report.findings.len(), 4); // Startup drift and three missing readings.

    b[1].ms += 1;
    let report = compare(&A, &b);
    assert_eq!(report.verdict, Inconclusive);
    assert_eq!(
        report.reason.as_deref(),
        Some("observation ended before reading 3 was due")
    );
    assert!(report.findings.is_empty());

    let mut a = A;
    a[1].ms = 0;
    a[4].ms = i64::MAX;
    a[5].ms = i64::MAX;
    b[1].ms = 800;
    assert_eq!(compare(&a, &b).verdict, Inconclusive);
    b[1].ms = i64::MIN;
    assert_eq!(compare(&a, &b).verdict, Inconclusive);
}

#[test]
fn boots_before_ready_cannot_be_aligned() {
    for prefix in [vec![A[0]], vec![A[0], r(10, 1, 27.0)]] {
        let mut b = prefix;
        b.extend(A);
        let report = compare(&A, &b);
        assert_eq!(report.verdict, Inconclusive);
        assert!(report.findings.is_empty());
    }
}

#[test]
fn restart_respects_the_inclusive_missing_deadline_and_capture_status() {
    let mut b = [A[0], A[1], A[5], A[0], A[5]];
    for (end, count) in [(909, 1), (910, 2), (911, 2)] {
        b[2].ms = end;
        let report = compare(&A, &b);
        assert_eq!(report.verdict, Regression);
        assert_eq!(report.findings.len(), count);
        assert_eq!(report.findings[count - 1].issue, Issue::Restart);
        if count == 2 {
            assert_eq!(report.findings[0].issue, Issue::Missing { reading_id: 1 });
        }
    }
    b[4].kind = CaptureStatus(Interrupted);
    let report = compare(&A, &b);
    assert_eq!(report.verdict, Inconclusive);
    assert!(report.findings.is_empty());
}

#[test]
fn restart_keeps_overdue_readings_and_stops_matching() {
    let b = [A[0], A[1], A[2], A[4], A[0], A[3], r(1001, 4, 30.0), A[5]];
    let report = compare(&A, &b);
    assert_eq!(report.verdict, Regression);
    assert_eq!(report.matched_ids, [1, 3]);
    assert_eq!(report.findings.len(), 2);
    assert_eq!(
        report.first_divergence.unwrap().issue,
        Issue::Missing { reading_id: 2 }
    );
    assert_eq!(report.findings[1].issue, Issue::Restart);
    assert_eq!(report.findings[1].aligned_ms, 300);
    let invalid = compare(&b, &A);
    assert_eq!(invalid.verdict, Inconclusive);
    assert!(invalid.findings.is_empty());
}

#[test]
fn ten_thousand_events_preserve_every_extra() {
    let mut b = A.to_vec();
    b[5].ms = 12000;
    b.extend((4..=9997).rev().map(|id| r(1100 + i64::from(id), id, 27.0)));
    assert_eq!(b.len(), 10000);
    let report = compare(&A, &b);
    assert_eq!(report.verdict, Regression);
    assert_eq!(report.matched_ids, [1, 2, 3]);
    assert_eq!(report.findings.len(), 9994);
    for (finding, id) in report.findings.iter().zip(4..=9997) {
        assert_eq!(finding.issue, Issue::Extra { reading_id: id });
    }
    assert_eq!(compare(&b, &A).verdict, Pass);
}

fn valid_baseline() -> impl Strategy<Value = [Event; 6]> {
    let ids = any::<[u32; 3]>().prop_filter("distinct IDs", |[a, b, c]| a != b && a != c && b != c);
    // Leave room for a negative shift without moving ready before boot.
    (
        ids,
        any::<[i16; 3]>(),
        any::<[u8; 3]>(),
        0i64..5000,
        500i64..2500,
    )
        .prop_map(|(ids, tenths, gaps, boot, startup)| {
            let mut run = A;
            run[0].ms = boot;
            run[1].ms = boot + startup;
            let mut ms = run[1].ms;
            for i in 0..3 {
                ms += i64::from(gaps[i]);
                run[i + 2] = r(ms, ids[i], f64::from(tenths[i]) / 10.0);
            }
            run[5].ms = ms;
            run
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn starting_tick_does_not_change_resolution(gaps in any::<[u32; 5]>(), offset in any::<u32>()) {
        let mut expected = A;
        let mut raw = Vec::new();
        let mut host_us = 0_u64;
        for (i, event) in expected.iter_mut().enumerate() {
            if i > 0 {
                host_us += u64::from(gaps[i - 1]);
            }
            event.ms = (host_us / 1000) as i64;
            raw.push(Raw::device(i as u32, host_us as u32, host_us, event.kind));
        }
        prop_assert_eq!(resolve(&raw).unwrap(), expected);
        for event in &mut raw {
            event.tick_us = event.tick_us.map(|t| t.wrapping_add(offset));
        }
        prop_assert_eq!(resolve(&raw).unwrap(), expected);
    }

    #[test]
    fn self_compare_passes(a in valid_baseline()) {
        let report = compare(&a, &a);
        prop_assert_eq!(report.verdict, Pass);
        prop_assert!(report.findings.is_empty());
        prop_assert!(report.first_divergence.is_none());
    }

    #[test]
    fn uniform_shift_only_affects_startup(a in valid_baseline(), d in -500i64..=500) {
        let mut b = a;
        for event in &mut b[1..] {
            event.ms += d;
        }
        let report = compare(&a, &b);
        prop_assert_eq!(report.startup_delta_ms, Some(d));
        if d.abs() <= 150 {
            prop_assert_eq!(report.verdict, Pass);
            prop_assert!(report.findings.is_empty());
        } else {
            prop_assert_eq!(report.verdict, Regression);
            prop_assert_eq!(report.findings.len(), 1);
            prop_assert_eq!(report.findings[0].issue, Issue::StartupDrift);
        }
    }
}
