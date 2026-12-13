# TraceLab

TraceLab is a tool for recording embedded-device runs, replaying them and finding the first divergence between two runs. The CLI saves simulated runs as MCAP files and compares readings relative to each run's `SensorReady` event.

## Status

**Phase 0 is complete.** The [v0.1.0 pre-release](https://github.com/aakrit2005/TraceLab-Embedded-Telemetry-Recorder-and-Regression-Analyzer/releases/tag/v0.1.0) includes the simulator, MCAP recording, indexed seek and run comparison.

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

Compare two bundled recordings from the repository root.

```sh
cargo run --locked --quiet -- compare evidence/0a/baseline.mcap evidence/0a/candidate.mcap
```

The command returns `Regression` (exit 1). Reading 2 timed out 200 ms after `SensorReady`, while readings 1 and 3 matched.

## Build

The default crates, `core` and `cli`, require Rust 1.88 or newer. Build them from the repository root.

```sh
cargo build --locked
```

The desktop app requires Rust 1.92 or newer and system libraries including WebKitGTK and GTK on Linux. See [app/RUN-ON-LAPTOP.md](app/RUN-ON-LAPTOP.md) for Ubuntu setup.

## Repo layout

- [core](core/) contains the simulator, parser, clock resolver, comparator and MCAP readers and writers.
- [cli](cli/) contains the `tracelab` command-line tool.
- [bench](bench/) provides tools to generate telemetry, recover interrupted recordings and query time windows.
- [app](app/) contains the Tauri app for plotting recorded data.
- [evidence](evidence/) includes the sample MCAP recordings used in the CLI example.

## Plan

These plans may change.

- **Phase 1** — A usable desktop shell with a terminal, simulated devices and connection management.
- **Phase 2** — Live graphs and session recording.
- **Phase 3** — Replay, side-by-side comparison and CI automation.

## License

A license has not been chosen yet.
