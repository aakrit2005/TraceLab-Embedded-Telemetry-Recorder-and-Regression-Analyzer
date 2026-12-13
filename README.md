# TraceLab

TraceLab is a tool for recording embedded-device runs, replaying them and finding the first divergence between two runs. The CLI saves simulated runs as MCAP files and compares readings relative to each run's `SensorReady` event.

## Status

**Phase 0a is done.** The comparison engine, simulator, MCAP recording and indexed seek are in place. Reopening the recordings preserved all three verdicts and the first divergence.

**Phase 0b remains open.** The direct and text capture paths passed integrity checks with zero unexplained losses. Splitting the same text into different blocks produced identical digests. Rust and Python recovered exactly the expected data in all 216 recovery cases.

The [performance measurements](evidence/0b/README.md#performance-budget) are **provisional** because they came from a cloud VM. The rates for both 1,800 s runs include file finalization.

| Measure | Target | Cloud VM result (provisional) |
| --- | --- | --- |
| [Direct ingest](evidence/0b/direct-paced-1x-6880698ef777.json) | 50,000 samples/s | 49,999.14 samples/s |
| [Text ingest](evidence/0b/text-plain-2500lps-1800s-6880698ef777.json) | 2,500 lines/s | 2,499.98 lines/s |
| [Text bandwidth](evidence/0b/text-plain-2500lps-1800s-6880698ef777.json) | At most 80,000 B/s | 92,222.28 B/s at the target line rate |
| [Worst loss per stream after a process kill](evidence/0b/recovery.md#sigkill-results) | At most 500 ms | 300 ms direct, 1,001.6 ms text, 220 ms at low rate |
| Memory after warm-up | No growth | From 60 to 1,800 s, RSS rose 696 KiB for direct capture and fell 676 KiB for text |
| Warm seek across four streams | p95 under 100 ms | [Best of six](evidence/0b/seek-256k-lz4-7754ae3aaeba.json) was 127.49 ms. [Core queries with decimation](evidence/0b/query-window-a9731392cbbf.json) took 144.18 ms at p95 with default settings. |

Text bandwidth, data loss after a text capture crash and warm seek latency exceeded their targets. The runs did not establish that memory use stays flat after warm-up.

**The Linux WebView measurement is still pending on a desktop machine.** The targets are at least 30 frames/s with four plots and a visible-window p95 under 100 ms.

## What works today

The `tracelab` CLI prints its results as JSON.

| Command | What it does | Exit codes |
| --- | --- | --- |
| `simulate` | Writes a new MCAP file using `--seed` and `--out`. Optional flags are `--fault` (repeatable) and `--horizon-us`. | 0 on success, 74 on write failure or an existing target |
| `inspect` | Shows session details, event counts, diagnostics and host times. | 0 on success, 65 for an invalid recording or a directory |
| `seek` | Reads events in file order from `--start-us` inclusive to `--end-us` exclusive, in host microseconds. | 0 on success, 65 for an invalid recording or a directory |
| `compare` | Compares a baseline with a candidate and reports the first divergence. | 0 Pass, 1 Regression, 2 Inconclusive, 74 if the report cannot be serialized |

Help exits 0 and invalid arguments exit 64. A missing input file or a permission error when opening it gives exit 66.
For damaged, truncated or unsupported recordings and directories, `compare` returns Inconclusive (2).

Try the bundled timeout example from the repository root. The expected exit code is 1.

```sh
cargo run --locked --quiet -- compare evidence/0a/baseline.mcap evidence/0a/candidate.mcap
```

Reading 2 times out 200 ms after `SensorReady`. The report lists this as the first divergence and shows that readings 1 and 3 match.

## Build and test

The default workspace members are `core` and `cli`. Both require Rust 1.88 or newer. Run these commands from the repository root.

```sh
cargo build --locked
cargo test --locked
```

On Rust 1.88.0, the default run passed 76 Rust tests and 35 separate-process checks.

The desktop app requires Rust 1.92 or newer and system libraries including WebKitGTK and GTK on Linux. See [app/RUN-ON-LAPTOP.md](app/RUN-ON-LAPTOP.md) for Ubuntu setup.

## Repo layout

- [core](core/) contains the simulator, parser, clock resolver, comparator and MCAP readers and writers.
- [cli](cli/) contains the `tracelab` command-line tool.
- [bench](bench/) contains the capture, recovery and query benchmarks.
- [app](app/) contains the Tauri chart measurement harness.
- [evidence](evidence/) contains recordings, test transcripts and measurement results.

## Evidence

- [Phase 0a recordings and verdicts](evidence/0a/)
- [Phase 0b measurements and decisions](evidence/0b/README.md)
- [Recovery tests and process-kill results](evidence/0b/recovery.md)

## Plan

These plans may change.

- **Phase 1** — A usable desktop shell with a terminal, simulated devices and connection management.
- **Phase 2** — Live graphs and session recording.
- **Phase 3** — Replay, side-by-side comparison and CI automation.

## License

A license has not been chosen yet.
