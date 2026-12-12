use proptest::prelude::*;
use tracelab_core::view::{decimate_minmax, Point};

#[test]
fn half_open_time_buckets_and_order() {
    let data = [
        (0, Some(8.)),
        (1, Some(4.)),
        (2, Some(-2.)),
        (3, Some(1.)),
        (5, Some(3.)),
        (9, Some(7.)),
        (10, Some(-10.)),
    ];
    assert_eq!(
        decimate_minmax(&data, 0, 10, 4),
        [data[0], data[2], data[4], data[5]]
    );
    assert_eq!(decimate_minmax(&data, 1, 5, 3), data[1..4]);
    assert_eq!(decimate_minmax(&data, 0, 10, 1), [data[2]]);
    assert!(decimate_minmax(&data, 0, 10, 0).is_empty());
    assert!(decimate_minmax(&data, 5, 5, 4).is_empty());
    let wide = [
        (u64::MAX - 1, Some(1.)),
        (0, Some(3.)),
        (1, Some(4.)),
        (2, None),
        (3, Some(2.)),
    ];
    assert_eq!(
        decimate_minmax(&wide, 0, u64::MAX, 4),
        [wide[2], wide[3], wide[4], wide[0]]
    );
}

#[test]
fn gaps_compete_with_local_extrema_only_when_necessary() {
    let data = [
        (0, Some(8.)),
        (1, None),
        (2, None),
        (3, Some(-1.)),
        (4, None),
        (5, Some(0.)),
    ];
    assert_eq!(decimate_minmax(&data, 0, 6, 6), data);
    assert_eq!(decimate_minmax(&data, 0, 6, 5), data[..5]);
    assert_eq!(
        decimate_minmax(&data, 0, 6, 4),
        [data[0], data[1], data[3], data[4]]
    );
    assert_eq!(decimate_minmax(&data, 0, 6, 2), [data[0], data[3]]);
    assert_eq!(
        decimate_minmax(&[(1, None), (2, None), (3, None)], 0, 4, 2),
        [(1, None), (2, None)]
    );
}

// Brute force: rescan the whole window for each bucket, then reserve slots in priority order.
fn reference(window: &[Point], span: u64, budget: usize) -> Vec<Point> {
    if window.len() <= budget {
        return window.to_vec();
    }
    let buckets = (budget / 2).max(1) as u64;
    let mut chosen = Vec::new();
    let mut take = |i| {
        if chosen.len() < budget && !chosen.contains(&i) {
            chosen.push(i);
        }
    };
    let mut local = vec![];
    for b in 0..buckets {
        let left = (span * b).div_ceil(buckets);
        let right = (span * (b + 1)).div_ceil(buckets);
        let mut points: Vec<_> = window
            .iter()
            .enumerate()
            .filter_map(|(i, &(t, v))| v.filter(|_| (left..right).contains(&t)).map(|v| (i, v)))
            .collect();
        points.sort_by(|a, b| a.1.total_cmp(&b.1));
        if let (Some(lo), Some(hi)) = (points.first(), points.last()) {
            local.extend([lo.0, hi.0]);
        }
    }
    let valid = window
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.1.map(|v| (i, v)));
    if let Some((a, x)) = valid.clone().min_by(|a, b| a.1.total_cmp(&b.1)) {
        take(a);
        let (b, y) = valid.max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        if x != y {
            take(b);
        }
    }
    for heads_only in [true, false] {
        for (i, p) in window.iter().enumerate() {
            if p.1.is_none() && (!heads_only || i == 0 || window[i - 1].1.is_some()) {
                take(i);
            }
        }
    }
    local.sort_unstable();
    for i in local {
        take(i);
    }
    chosen.sort_unstable();
    chosen.into_iter().map(|i| window[i]).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    #[test]
    fn matches_reference(
        samples in prop::collection::vec((0u64..120,prop::option::weighted(0.8, -50i16..=50)), 0..120),
        span in 1u64..=120,
        budget in 0usize..50,
    ) {
        let data: Vec<_> = samples.into_iter().map(|(t, v)| (t, v.map(f64::from))).collect();
        let mut window: Vec<_> = data.iter().copied().filter(|p| p.0 < span).collect();
        window.sort_by_key(|p|p.0);
        let out = decimate_minmax(&data, 0, span, budget);
        prop_assert!(out.len()<=budget);
        prop_assert!(out.is_sorted_by_key(|p|p.0));
        prop_assert_eq!(&out,&reference(&window,span,budget));
        let values=window.iter().filter_map(|p|p.1);
        if budget>=2 {
            for v in [values.clone().reduce(f64::min),values.reduce(f64::max)].into_iter().flatten() {
                prop_assert!(out.iter().any(|p|p.1==Some(v)));
            }
        }
        let gaps: Vec<_> = window.iter().enumerate()
            .filter(|&(i, p)| p.1.is_none() && (i == 0 || window[i - 1].1.is_some())).collect();
        if gaps.len()+2<=budget {
            for (_,gap) in gaps {prop_assert!(out.contains(gap));}
        }
    }
}
