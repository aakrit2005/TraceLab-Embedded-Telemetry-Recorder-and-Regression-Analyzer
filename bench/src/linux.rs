use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs, io,
    path::Path,
    process::Command,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

pub fn command(name: &str, args: &[&str]) -> String {
    Command::new(name)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "unavailable".into())
}

fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|s| {
        s.split_once(':')
            .filter(|(k, _)| k.trim() == name)
            .map(|(_, v)| v.trim())
    })
}

pub fn machine(dir: &Path) -> Value {
    let cpu = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let os = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let storage = command(
        "df",
        &[
            "-B1",
            "--output=source,fstype,avail",
            "--",
            &dir.to_string_lossy(),
        ],
    );
    let mut disk = storage.lines().nth(1).unwrap_or("").split_whitespace();
    let device = disk.next().unwrap_or("unknown");
    let governor = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").ok();
    json!({
        "cpu_model":field(&cpu,"model name"),
        "cores_per_socket":field(&cpu,"cpu cores").and_then(|x|x.parse::<u64>().ok()),
        "available_cpus":std::thread::available_parallelism().ok().map(|v|v.get()),
        "ram":field(&mem,"MemTotal"),
        "storage":{"device":device,"filesystem":disk.next(),"free_bytes":disk.next().and_then(|s|s.parse::<u64>().ok()),
            "type":if device.starts_with("/dev/vd") { "virtual block device, backing medium unavailable" } else { "unknown" }},
        "os":os.lines().find_map(|s|s.strip_prefix("PRETTY_NAME=")).map(|s|s.trim_matches('"')),
        "kernel":command("uname",&["-rm"]), "rustc":command("rustc",&["-V"]),
        "power_mode":governor.as_deref().unwrap_or("unavailable").trim(),
        "load_average_at_start":fs::read_to_string("/proc/loadavg").ok().and_then(|s|s.split_whitespace().next()?.parse::<f64>().ok())
    })
}

#[derive(Serialize)]
pub struct Point {
    elapsed_s: f64,
    rss_kib: u64,
    cpu_percent: Option<f64>,
}

pub fn monitor(
    start: Instant,
    stop: Receiver<()>,
    hz: f64,
    seconds: u64,
) -> io::Result<Vec<Point>> {
    let mut points = Vec::new();
    let mut previous: Option<(f64, u64)> = None;
    let mut deadline = start;
    let mut quarter = 1;
    loop {
        let done = !matches!(
            stop.recv_timeout(deadline.saturating_duration_since(Instant::now())),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        let elapsed = start.elapsed().as_secs_f64();
        // The stop signal and the final five-second deadline can coincide.
        if done && points.len() > 1 && elapsed - previous.unwrap().0 < 0.01 {
            break;
        }
        let rss = fs::read_to_string("/proc/self/smaps_rollup")?;
        let rss_kib = field(&rss, "Rss")
            .and_then(|s| s.split_whitespace().next()?.parse().ok())
            .ok_or_else(|| io::Error::other("invalid RSS"))?;
        let total = cpu_ticks()?;
        let cpu_percent =
            previous.map(|(last, n)| 100.0 * (total - n) as f64 / hz / (elapsed - last));
        previous = Some((elapsed, total));
        points.push(Point {
            elapsed_s: elapsed,
            rss_kib,
            cpu_percent,
        });
        if elapsed * 4.0 >= (seconds * quarter) as f64 {
            eprintln!("{elapsed:.3} s  RSS {rss_kib} KiB");
            quarter += 1;
        }
        if done {
            break;
        }
        deadline += Duration::from_secs(5);
    }
    Ok(points)
}

pub fn cpu_seconds(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|p| (p[1].elapsed_s - p[0].elapsed_s) * p[1].cpu_percent.unwrap_or(0.0) / 100.0)
        .sum()
}

pub fn cpu_ticks() -> io::Result<u64> {
    let stat = fs::read_to_string("/proc/self/stat")?;
    // Fields 14 and 15, after the closing parenthesis of the process name.
    let mut fields = stat
        .rsplit_once(") ")
        .ok_or_else(|| io::Error::other("invalid stat"))?
        .1
        .split_whitespace()
        .skip(11);
    let mut ticks = || {
        fields
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(|| io::Error::other("invalid CPU ticks"))
    };
    Ok(ticks()? + ticks()?)
}
