# TraceLab 0a exit check

**Passed on 12 December 2026.** A clean build of [39a45ff](https://github.com/aakrit2005/Tracelab/commit/39a45ff1724d0015a0d408e6a18f8a58d4d736fd) passed 46 Rust tests and 35 separate-process checks. The [headless transcript](headless.txt) includes the test output, in-memory reports and CLI results after reopening.

## Three expected verdicts

Each comparison uses [baseline.mcap](baseline.mcap). All three reports matched their in-memory JSON byte for byte.

| Recording | Expected and observed | Exit | Evidence |
| --- | --- | ---: | --- |
| [delayed.mcap](delayed.mcap) | Pass | 0 | Startup took 120 ms longer. All three readings matched. |
| [candidate.mcap](candidate.mcap) | Regression | 1 | Reading 2 timed out. Readings 1 and 3 matched. |
| [interrupted.mcap](interrupted.mcap) | Inconclusive | 2 | Capture stopped after reading 1. No findings or first divergence. |

### First divergence

| Stage | Kind | Reading | Baseline | Candidate | Time after ready |
| --- | --- | ---: | ---: | ---: | ---: |
| Before writing | Timeout | 2 | 1,000 ms | 1,120 ms | 200 ms |
| After reopening | Timeout | 2 | 1,000 ms | 1,120 ms | 200 ms |

The baseline reported 28.09 °C at 1,000 ms. The candidate timed out at 1,120 ms. Subtracting each run’s ready time (800 ms and 920 ms) places both events at +200 ms. Both runs then reported 28.0 °C for reading 3.

## Portable recordings

The CLI generated the baseline, delay and timeout recordings with seed 42 and 4,096-byte blocks. For the interrupted fixture, a test driver ran the delayed simulation through 1,020 ms and marked the final status `Interrupted` before calling `write_recording`.

A separate control cut a copy of the candidate to 833 bytes. That damaged copy produced exit 65 on inspect and seek, and Inconclusive (exit 2) on compare.

The [independent inspection](inspection.txt) records SHA-256 hashes, headers, indexes and every payload. Python 3.12.16 with `mcap` 1.7.0 read all four files with CRC validation enabled. Indexed and sequential reads agreed. Each file has the `tracelab/v1` profile, two schema-free JSON channels and two uncompressed chunks with message indexes.

Run the following commands separately from the repository root. The last two comparisons intentionally exit 1 and 2.

```sh
cargo test
cargo run --quiet -- compare evidence/0a/baseline.mcap evidence/0a/delayed.mcap
cargo run --quiet -- compare evidence/0a/baseline.mcap evidence/0a/candidate.mcap
cargo run --quiet -- compare evidence/0a/baseline.mcap evidence/0a/interrupted.mcap
```

## Effort and re-estimate

**Actual effort was about 4 focused hours, or 1 focused day.** The roadmap allowed 5–9 focused days (20–36 hours). That puts 0a about 4–8 focused days below the allowance. This comparison uses the reported effort and a four-hour day for this estimate only.

Use one focused day as a reference for a comparable headless simulation and persistence task. This run gives no timing data for hardware integration, so keep that work estimated separately.
