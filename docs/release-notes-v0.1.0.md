# TraceLab v0.1.0 (pre-release)

## Summary

TraceLab records simulated embedded-device runs in MCAP files and compares them from the command line.
It aligns readings to each run’s `SensorReady` event so you can distinguish a startup delay from a late reading.
Phase 0a is complete, and Phase 0b remains open pending a Linux WebView measurement on a desktop machine.

## What works today

- `simulate` creates a seeded recording with optional startup delay, timeouts or silence.
- `inspect` reports session details, event counts and diagnostics. `seek` reads events in file order for a host-time window.
- `compare` reports the first divergence in JSON and returns Pass (0), Regression (1) or Inconclusive (2).
- The Rust core writes numeric samples in batches, scans whole recordings for integrity and reads indexed time windows.

## What Phase 0 proved

- **Comparison.** All three [example reports](https://github.com/aakrit2005/TraceLab-Embedded-Telemetry-Recorder-and-Regression-Analyzer/blob/fe04f0115e40870171bd04e9b693c341079c0cc0/evidence/0a/README.md) matched byte for byte before and after storage. The first divergence in the regression case was a timeout on reading 2, 200 ms after `SensorReady`.
- **Integrity.** The cloud VM runs preserved all 90,000,000 direct samples and 4,500,000 text readings. Scans matched the generators’ digests, per-stream counts and first and last timestamps.
- **Recovery.** Rust and Python returned exactly the expected data in all 216 [recovery cases](https://github.com/aakrit2005/TraceLab-Embedded-Telemetry-Recorder-and-Regression-Analyzer/blob/fe04f0115e40870171bd04e9b693c341079c0cc0/evidence/0b/recovery.md). The Rust recovery tool copies complete, CRC-verified chunks up to the first damaged record into a new file and checks the result.
- **Reproducibility.** Feeding the same 150,000 lines in 6,000 or 22,927 blocks produced the same digest, `5fcf893cecdc8237`.

## Measured results

The [Phase 0b measurements](https://github.com/aakrit2005/TraceLab-Embedded-Telemetry-Recorder-and-Regression-Analyzer/blob/fe04f0115e40870171bd04e9b693c341079c0cc0/evidence/0b/README.md#performance-budget) are provisional because they ran on a cloud VM. Both ingest rates include file finalization.

| Measure | Target | Result | Machine and status |
| --- | --- | --- | --- |
| Direct ingest | 50,000 samples/s | 49,999.14 samples/s | Cloud VM · provisional |
| Text ingest | 2,500 lines/s | 2,499.98 lines/s | Cloud VM · provisional |
| Text byte rate | ≤80,000 B/s | 92,222.28 B/s at the target line rate | Cloud VM · provisional |
| Worst loss per stream after process termination | ≤500 ms | Direct 300 ms, text 1,001.6 ms, low rate 220 ms | Cloud VM · provisional |
| Resident memory from 60 to 1,800 s | No growth after warm-up | Direct +696 KiB, text −676 KiB | Cloud VM · provisional |
| Warm seek, four streams, 10 s | p95 under 100 ms | 127.49 ms at best, 144.18 ms with default settings and decimation | Cloud VM · provisional |
| Four-plot WebView | ≥30 fps, visible-window p95 under 100 ms | Awaiting a desktop run | Linux laptop · pending |

## Known gaps and deferred fixes

- On the cloud VM, simulated text exceeded the serial byte budget. In 8 of 30 forced stops, each text stream lost one unflushed batch. Power loss remains untested.
- All six seek configurations exceeded the latency target on the cloud VM. The reader decodes the same chunks separately for each stream.
- Memory use rose in the second half of both cloud VM runs. Stable memory use after warm-up remains unproven.
- Windows (WebView2) and macOS (WKWebView) measurements are deferred.

## How to build

With Rust 1.88 or newer, build the default core and CLI crates from the repository root.

```sh
cargo build --locked
```

The [desktop chart harness](https://github.com/aakrit2005/TraceLab-Embedded-Telemetry-Recorder-and-Regression-Analyzer/blob/fe04f0115e40870171bd04e9b693c341079c0cc0/app/RUN-ON-LAPTOP.md) requires Rust 1.92 or newer and additional system libraries. It replays a recording to measure chart performance.

## Not included yet

This pre-release does not include live serial capture, device connection management, a desktop terminal, live graphs, side-by-side replay or CI automation.
