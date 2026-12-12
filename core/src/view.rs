//! Display points use the same host timestamps and gaps as read_samples_window.
pub type Point = (u64, Option<f64>);

/// Reduce [start_us, end_us) to time-ordered bucket extrema and explicit gaps.
/// If they cannot all fit, keep the global extrema first, then gap starts,
/// other missing samples and finally other extrema. Ties keep input order.
/// Budget zero returns nothing and budget one keeps the minimum if present.
pub fn decimate_minmax(
    samples: &[Point],
    start_us: u64,
    end_us: u64,
    max_points: usize,
) -> Vec<Point> {
    if start_us >= end_us || max_points == 0 {
        return Vec::new();
    }
    let mut data: Vec<_> = samples
        .iter()
        .copied()
        .filter(|p| (start_us..end_us).contains(&p.0))
        .collect();
    if !data.is_sorted_by_key(|p| p.0) {
        data.sort_by_key(|p| p.0);
    }
    if data.len() <= max_points {
        return data;
    }

    let n = (max_points / 2).max(1);
    let mut buckets = vec![None::<(usize, usize)>; n];
    let mut selected = Vec::new();
    for (i, &(time, value)) in data.iter().enumerate() {
        let Some(v) = value else {
            selected.push(i);
            continue;
        };
        let b = u128::from(time - start_us) * n as u128 / u128::from(end_us - start_us);
        let (lo, hi) = buckets[b as usize].get_or_insert((i, i));
        if v < data[*lo].1.unwrap() {
            *lo = i;
        }
        if v >= data[*hi].1.unwrap() {
            *hi = i;
        }
    }
    for (lo, hi) in buckets.into_iter().flatten() {
        selected.push(lo);
        if hi != lo {
            selected.push(hi);
        }
    }
    selected.sort_unstable();
    if selected.len() > max_points {
        let valid = selected.iter().copied().filter(|&i| data[i].1.is_some());
        let cmp = |&i: &usize, &j: &usize| data[i].1.unwrap().total_cmp(&data[j].1.unwrap());
        let lo = valid.clone().min_by(cmp);
        let hi = valid
            .max_by(cmp)
            .filter(|&i| lo.is_some_and(|j| data[i].1 != data[j].1));
        selected.sort_by_key(|&i| {
            if Some(i) == lo {
                0
            } else if Some(i) == hi {
                1
            } else if data[i].1.is_some() {
                4
            } else if i == 0 || data[i - 1].1.is_some() {
                2
            } else {
                3
            }
        });
        selected.truncate(max_points);
        selected.sort_unstable();
    }
    selected.into_iter().map(|i| data[i]).collect()
}
