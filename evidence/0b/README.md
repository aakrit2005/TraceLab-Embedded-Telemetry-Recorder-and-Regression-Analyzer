# TraceLab 0b measurements

## 0b.5 — Exit review

**Both input paths passed integrity checks, and all ten direct recovery trials returned exact prefixes. The laptop chart check remains open.**

> **Cloud VM · provisional.** This label applies to every measured performance figure in this README, including the preserved step sections. It supersedes earlier performance verdicts. **Laptop charts · pending.** Integrity and reproducibility are exact data checks.

### Reference machine

13 December 2026 IST · [6880698ef777](https://github.com/aakrit2005/Tracelab/commit/6880698ef777fac7c01472f8fb25408ba047a03b) · locked release build · Rust and Cargo 1.88.0 · MCAP 0.26.0. The Linux cloud VM exposed 9 AMD EPYC 7763 vCPUs, 9.73 GiB RAM and ext4 on a virtual block device (16.38 GiB free at the direct start). Physical storage and power mode were unavailable. OS was Debian 13 on 6.18.64 x86_64. Linux `/proc` supplied CPU and RSS. WebKitGTK runtime 2.54.3 was present. The desktop dependencies are pinned to Tauri 2.13.0 and its JS API 2.13.0. Node 24.24.0 was available.

### Performance budget

| Measure | Roadmap target | Measured on the cloud VM unless marked laptop | Pass/fail status | Source |
| --- | --- | --- | --- | --- |
| Engine ingest | 50,000 samples/s sustained | 90,000,000 in 1,800 s at 1×, 49,999.14/s including finish | Provisional | [direct](direct-paced-1x-6880698ef777.json) |
| Text ingest | 2,500 lines/s sustained | 4,500,000 in 1,800 s, 2,499.98/s including finish, 4.00 CPU µs/line | Provisional | [text](text-plain-2500lps-1800s-6880698ef777.json) |
| Text byte rate | ≤80,000 B/s | 92,222.28 B/s at the target rate, 36.889 B/line | Provisional | [text](text-plain-2500lps-1800s-6880698ef777.json) |
| Integrity | Zero unexplained losses | Generated and scanned digests, counts and times agree. Zero losses and all 20 text window checks correct | Integrity true | [direct](direct-paced-1x-6880698ef777.json), [text](text-plain-2500lps-1800s-6880698ef777.json) |
| Process-crash loss | Worst ≤500 ms per stream | Direct, 10 SIGKILLs, median 200 ms, p95 300 ms, worst 300 ms. Earlier text worst 1,001.6 ms, low rate 220 ms | Provisional | [10 direct kills](kill-direct-6880698ef777.json), [text](kill-text-964ce7353f13.json), [low](kill-low-964ce7353f13.json) |
| Memory | Bounded, no growth after warm-up | RSS from 60 s to 1,800 s, direct 3,312 → 4,008 KiB (+696), text 3,268 → 2,592 KiB (-676) | Provisional | [direct](direct-paced-1x-6880698ef777.json), [text](text-plain-2500lps-1800s-6880698ef777.json) |
| Warm seek | Four streams, 10 s, p95 <100 ms | Fastest of six, 127.49 ms with 256 KiB LZ4. The defaults with decimation took 144.18 ms at p95 | Provisional | [seek](seek-256k-lz4-7754ae3aaeba.json), [core query](query-window-a9731392cbbf.json) |
| Chart responsiveness | ≥30 fps with four plots, visible-window p95 <100 ms | Laptop pending for one and four plots, including IPC, decode, draw and stalls over 50 ms | Pending | [Desktop runbook](../../app/RUN-ON-LAPTOP.md) |
| Reproducibility | Identical digest across fragmentation | Same 150,000 lines in 6,000 and 22,927 blocks, both `5fcf893cecdc8237` | Identical | [plain](text-plain-2500lps-60s-f34b59382679.json), [fragmented](text-jitter-2500lps-60s-f34b59382679.json) |

**Cloud VM · provisional.** The paced runs used seed 42 and ran sequentially. Capture plus finalization took 1,800.031 s direct and 1,800.016 s text. The rates including finish were 0.86 samples/s and 0.02 lines/s below the respective input rates. RSS at 25/50/75/100% was 3,060 / 3,048 / 3,444 / 4,008 KiB direct and 3,232 / 2,348 / 2,564 / 2,592 KiB text. Digests matched the previous 1,800 s runs for [direct (65ad829298bf4cce)](direct-paced-1x-00ede1c9525e-1800s-1.json) and [text (5f450dc5ebc98b8f)](text-plain-2500lps-1800s-f34b59382679.json).

For the cloud VM recovery spot check, a temporary build of the same revision selected only `direct` and set the trial count to 10 in `kill::run`. The child, trial logic and recovery reader were unchanged. The offsets match the first ten direct trials of 0b.2. The new JSON files retain the harness step and mark this review separately.

### Decisions

- **Keep JSON batches for now.** Rust verified every configuration and Python read each file with CRC checks. The current reader decodes the same chunks once per stream. The cloud VM profile cannot separate the cost of JSON from that repeated work.
- **Retain 1 MiB sample chunks, no compression, 250 ms dirty flushes and 1,000 ms syncs.** The provisional cloud VM matrix gave no basis to select a new default. Zstd produced the smallest files and LZ4 the shortest warm p95. There is no cadence sweep or power-loss evidence to justify a change.
- **Keep the writer queue at 64 batches and the text queue at 64 blocks.** On the cloud VM, the writer queue peaked at 4 batches in both runs. The text queue peaked at 5 blocks. Neither paced rerun stalled.
- **Retain the input limits.** The [event reader](../../core/src/record.rs) keeps `MAX_FILE_BYTES` at 64 MiB, `MAX_EVENTS` at 1,000,000 and records at 1 MiB. The [sample reader](../../core/src/samples.rs) keeps 16 GiB per file and 16 MiB per record. Prefix metadata stays capped at 1 MiB. The direct and text files on the cloud VM were 586,947,462 and 40,286,750 bytes respectively. Both fit the streaming sample limits. Neither exercised the in-memory event limits.
- **Use [recovery row 1](recovery.md).** Stop at the first damaged record, rewrite the CRC-verified prefix with Rust to a new file and verify it with a strict scan. Rust and Python agreed on all 216 matrix cases. No defaults or limit constants need changing.

### Failures and risks

There were no integrity failures. These **cloud VM observations are provisional**.

- The required text rate exceeds the serial budget by 12,222.28 B/s (15.28%). The [field breakdown](profiles/wire-f34b59382679.json) shows the cost of wider decimal fields. The run used simulated bytes.
- In 0b.2, eight of 30 text kills lost 1,001.6 ms, 501.6 ms above the goal. The [flush trace](profiles/text-flush-964ce7353f13.json) identifies a whole unflushed 626-value batch. A direct-only recheck cannot close that text risk. SIGKILL leaves the OS and page cache running, so power loss remains untested.
- Warm seek p95 was at least 27.49 ms above target across the matrix. Four serial core queries with decimation were 44.18 ms above it. [Profiling](profiles/query-window-a9731392cbbf.json) puts 78.1% of executable samples in Serde and serde_json. This is separate from chart performance.
- Flat RSS after warm-up is unproven. Direct rose 696 KiB from 60 s and 960 KiB from halfway. Text finished below its 60 s level but rose 244 KiB from halfway. Earlier [direct](profiles/heap-00ede1c9525e.json) and [text](profiles/heap-text-f34b59382679.json) heap profiles point to MCAP retaining chunk indexes until finish.

### Platform-specific problems

**Laptop · pending.** The cloud VM has no X11 or Wayland display and lacks the WebKitGTK and GTK development packages. There is no Linux WebView result for rendering, IPC or frame rate. Windows (WebView2) and macOS (WKWebView) are deferred.

### Exit evidence

- [x] Both input paths verified counts, times and digests with zero unexplained losses.
- [x] Linux seek results exist on the cloud VM, provisional.
- [ ] Linux WebView measurements are pending on the laptop. The 0b exit check stays open.
- [x] Recovery tests [prefix_preserves_complete_chunks_and_stops_at_damage](../../core/tests/samples.rs) and [rewrite_is_a_new_complete_file_with_provenance](../../bench/src/recovery.rs) passed. Row 1 adds zero recovery days.

### Remaining effort

**Change of 0 focused days.** The 5–10 day recovery contingency applies only to row 3. Keep the other estimates unchanged until laptop evidence justifies a revision.

Actual effort: ______


## 0b.1b — Direct sample capture

**12 December 2026 · [00ede1c9525e](https://github.com/aakrit2005/Tracelab/commit/00ede1c9525ea8cabea8a6cbf8f0f623d6952ca5) · Rust 1.88.0 release**

All five runs passed the streaming scan. Digests, per-stream counts and first and last times matched. There were no missing samples or write errors. Each run links to its full JSON record.

| Run | Samples | Peak queue / 64 | Stalls | Losses | Finish included (samples/s) | Scan (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [1× paced, 60 s](direct-paced-1x-00ede1c9525e.json) | 3,000,000 | 8 | 0 | 0 | 49,995.27 | 0.235 |
| [Flood, 60 s of data](direct-flood-1x-00ede1c9525e.json) | 3,000,000 | 64 | 563 | 0 | 11,539,019.01 | 0.298 |
| [2× paced, 60 s](direct-paced-2x-00ede1c9525e.json) | 6,000,000 | 4 | 0 | 0 | 99,947.21 | 0.548 |
| [4× paced, 60 s](direct-paced-4x-00ede1c9525e.json) | 12,000,000 | 44 | 0 | 0 | 199,969.89 | 0.997 |
| [1× paced, 1,800 s](direct-paced-1x-00ede1c9525e-1800s-1.json) | 90,000,000 | 8 | 0 | 0 | 49,998.90 | 8.284 |
| [Heap profile only, 1× paced, 120 s](direct-paced-1x-00ede1c9525e-120s-1.json) | 6,000,000 | 4 | 0 | 0 | — | — |

### Roadmap targets

- **50,000 samples/s sustained and zero unexplained losses.** The long run accepted the last batch at 1,799.900 s and verified 22,500,000 samples per stream. The full input rate was sustained with zero loss. Including drain and file finalization took 1,800.039 s, or 1.10 samples/s below 50,000 on that measure. The 60 s run was 4.73 samples/s below with finalization.
- **Overload.** No paced run stalled through 4×. Flood first blocked at 164.185 ms. Its 563 stalls totaled 17.211 ms, with a 0.200 ms maximum. The producer waited for space, so the recording retained all samples.
- **Bounded memory with no growth after warm-up — missed.** RSS grew from 2,896 KiB at 60 s to 3,688 KiB at 1,800 s, up 792 KiB (27.35%). At 25%, 50%, 75% and 100% it was 2,580, 2,860, 3,308 and 3,688 KiB. There was an early dip followed by sustained growth.

**Leading suspect.** MCAP 0.26 keeps a chunk index and channel offset maps until finalization. The long run flushed 7,200 times. In a separate [jemalloc heap profile](profiles/heap-00ede1c9525e.json), sampled live bytes at the vector and map allocation sites under `Writer::finish_chunk` rose from 21,065 near 30 s to 81,803 near 119 s. The profile changed the allocator, so it supports attribution only. No tuning was applied.

### Conditions

Runs were serial on a quiet nine-vCPU Linux VM. Physical storage and power mode were unavailable. Linux `/proc/self/smaps_rollup` and `/proc/self/stat` supplied RSS and CPU at five-second intervals during capture, with start and end samples. CPU is relative to one core. The long run averaged 1.22% CPU. The 586,947,462-byte file used 6.522 bytes/sample.

Seed 42 drove four streams at 12,500 samples/s each, 1,250 values per batch. Each paced group was due at the start of its slot. Multipliers shortened wall-clock slots while preserving 80 µs sample timestamps. Settings were 1 MiB uncompressed chunks, dirty flushes every 250 ms, data sync every 1,000 ms and 64 queued batches. Finalization includes the final file sync. Scans are timed separately.

Run from the repository root with `cargo run --locked --release -p tracelab-bench -- direct --seconds 60`. Use `--mode flood`, `--rate-multiplier 2`, `--rate-multiplier 4` or `--seconds 1800` for the other cases.

## 0b.1c — Paced text capture

**12 December 2026 · [f34b59382679](https://github.com/aakrit2005/Tracelab/commit/f34b593826796f15a23bd2fabf76fcec11c8faca) · Rust 1.88.0 release**

All runs passed the integrity checks. The source and scan matched on digest, counts and first and last times for all four streams. Every run passed 20 seeded window checks against the original line numbers. There were zero sequence gaps, diagnostics, dropped diagnostics, writer stalls or losses.

| Run | Lines | B/line | Wire B/s at 2,500 lines/s | Elapsed B/s | CPU µs/line | Peak blocks / batches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Plain, 60 s](text-plain-2500lps-60s-f34b59382679.json) | 150,000 | 32.334 | 80,835 | 80,791 | 4.73 | 1 / 4 |
| [Jitter, 60 s](text-jitter-2500lps-60s-f34b59382679.json) | 150,000 | 32.334 | 80,835 | 80,834 | 7.73 | 21 / 4 |
| [Plain, 1,800 s](text-plain-2500lps-1800s-f34b59382679.json) | 4,500,000 | 36.889 | 92,222 | 92,222 | 6.32 | 16 / 4 |
| [Heap profile only, 120 s](text-plain-2500lps-120s-f34b59382679.json) | 300,000 | 33.334 | 83,334 | 83,334 | 15.93 | 11 / 4 |

### Roadmap targets

- **Serial budget missed.** At 2,500 lines/s, 80,000 B/s allows 32 bytes per line. The short runs required 835 B/s extra (1.04%). The long run emitted 166,000,110 bytes, exceeding the budget by 12,222 B/s (15.28%). The [field sizes](profiles/wire-f34b59382679.json) account for every byte. The decimal sequence, tick and value grew by 4.55 bytes per line on average between the short and long runs. No serial link limited the source.
- **Integrity and CPU.** Jitter split 6,000 emissions into 22,927 blocks without changing the digest or any window result. The long run verified 1,125,000 samples per stream, using 28.44 CPU seconds (1.58% of one core). Both the text and [direct](direct-paced-1x-00ede1c9525e-1800s-1.json) paths had zero losses. Direct used 0.245 µs per sample at 50,000 samples/s. The workloads include different generators, so this comparison cannot isolate parser cost.
- **Sampled RSS stayed below 3 MiB in the long run.** RSS at 25%, 50%, 75% and 100% was 2,420, 2,240, 2,444 and 2,564 KiB. It ended 332 KiB below the 60 s reading (2,896 KiB), but rose 324 KiB from halfway. Flat memory after warm-up remains unproven. The [separate heap profile](profiles/heap-text-f34b59382679.json) points to MCAP retaining chunk indexes and channel offsets until finish. Sampled live bytes at those allocation sites rose from 5,008 near 30 s to 20,418 near 120 s. Profiling used jemalloc, so its timings and RSS are excluded from the comparison.

### Conditions

Runs were sequential on a quiet nine-vCPU Linux VM. Linux `/proc/self/stat` and `/proc/self/smaps_rollup` supplied process CPU and RSS every five seconds during capture. CPU includes generation, parsing and writing through submission. Finalization and scan are separate. The VM did not expose the physical storage medium or power mode.

Seed 42 controls jitter and window selection. Each 10 ms emission contains 25 unpadded lines. Jitter splits it into blocks of 1–512 bytes. Delivery rate can vary while device ticks stay 400 µs apart. The 1,600 µs per-stream grid fits 626 values within the one-second batch limit. Both queues hold 64 items. Chunks are 1 MiB uncompressed, with dirty flushes every 250 ms and data sync every 1,000 ms.

Run `cargo run --locked --release -p tracelab-bench -- text --seconds 60` from the repository root. Add `--block-jitter` for split blocks or use `--seconds 1800` for the long run.

## 0b.2 — Interrupted recordings

**12 December 2026 · [964ce7353f13](https://github.com/aakrit2005/Tracelab/commit/964ce7353f13112fec30b29cfe4dc6c183789b8f) · [Matrix, per-stream losses and decision](recovery.md)**

**Row 1 applies.** Rust and Python matched all 216 expected prefixes across uncompressed, LZ4 and Zstandard recordings. Rewrite the verified prefix with Rust. Keep the 5–10 day recovery contingency unused. Every rewrite passed a strict scan.

| Scenario | Trials | Median ms | p95 ms | Worst ms | Worst samples | Above 500 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Direct 1×](kill-direct-964ce7353f13.json) | 30 | 100 | 300 | 300 | 3,750 | 0 |
| [Text](kill-text-964ce7353f13.json) | 30 | 0 | 1,001.6 | 1,001.6 | 626 | 8 |
| [Low rate](kill-low-964ce7353f13.json) | 30 | 100 | 210 | 220 | 22 | 0 |
| [Before flush](kill-before-flush-964ce7353f13.json) | 5 | 300 | 300 | 300 | 3,750 | 0 |
| [After flush](kill-after-flush-964ce7353f13.json) | 5 | 0 | 100 | 100 | 1,250 | 0 |
| [Mid-batch](kill-mid-batch-964ce7353f13.json) | 5 | 200 | 300 | 300 | 3,750 | 0 |

The first three rows are seeded SIGKILL trials. The remaining rows are direct-capture aborts. Loss is the largest per-stream loss of accepted samples in each trial. **Text missed the 500 ms goal by 501.6 ms** in eight trials. The [timing profile](profiles/text-flush-964ce7353f13.json) shows the unflushed 626-sample batch in each miss. Process termination does not test power loss.

## 0b.3 — Chunk size, compression and flush cadence

**13 December 2026 IST · [7754ae3aaeba](https://github.com/aakrit2005/Tracelab/commit/7754ae3aaebaf117dc9f7c71a4f73fb8404e1bb0) · Rust 1.88.0 release · [Decision and margins](matrix-7754ae3aaeba.json)**

**No configuration qualified.** Every warm four-stream p95 exceeded the 100 ms target. The closest was 256 KiB LZ4 at 127.49 ms, **27.49 ms over**. The smallest file, 2 MiB Zstd, missed by 167.46 ms. The matrix exited 1. The writers keep 1 MiB uncompressed chunks and capture keeps a 250 ms flush. With no winner, the 100/250/1,000 ms comparison did not run. JSON is unchanged.

| Chunk and codec | Flood samples/s | CPU s/M | File bytes | B/sample | Scan s | Four streams ms | Stream 0 ms | Visits | Open µs / read ms | Worst loss ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [256 KiB plain](matrix-256k-none-7754ae3aaeba.json) | 12,999,861 | 0.1340 | 97,683,559 | 6.512 | 1.319 | [101.97 / 143.88 / 176.31](seek-256k-none-7754ae3aaeba.json) | 24.37 / 34.95 / 55.39 | 61.68 | 8.43 / 28.49 | [300](crash-256k-none-7754ae3aaeba.json) |
| [256 KiB LZ4](matrix-256k-lz4-7754ae3aaeba.json) | 13,593,783 | 0.1327 | 48,200,077 | 3.213 | 1.253 | [112.13 / 127.49 / 142.66](seek-256k-lz4-7754ae3aaeba.json) | 27.68 / 33.18 / 46.54 | 61.60 | 6.69 / 24.03 | [300](crash-256k-lz4-7754ae3aaeba.json) |
| [256 KiB Zstd](matrix-256k-zstd-7754ae3aaeba.json) | 10,654,874 | 0.1547 | 28,825,194 | 1.922 | 1.359 | [118.63 / 139.43 / 317.20](seek-256k-zstd-7754ae3aaeba.json) | 29.29 / 34.97 / 59.69 | 62.08 | 7.82 / 25.70 | [300](crash-256k-zstd-7754ae3aaeba.json) |
| [2 MiB plain](matrix-2048k-none-7754ae3aaeba.json) | 15,655,051 | 0.1200 | 97,636,666 | 6.509 | 1.121 | [192.01 / 223.75 / 247.36](seek-2048k-none-7754ae3aaeba.json) | 48.14 / 57.74 / 68.29 | 14.36 | 8.55 / 30.01 | [300](crash-2048k-none-7754ae3aaeba.json) |
| [2 MiB LZ4](matrix-2048k-lz4-7754ae3aaeba.json) | 14,109,546 | 0.1327 | 47,900,816 | 3.193 | 1.274 | [214.73 / 252.52 / 268.41](seek-2048k-lz4-7754ae3aaeba.json) | 53.01 / 63.89 / 105.69 | 14.64 | 9.71 / 29.19 | [300](crash-2048k-lz4-7754ae3aaeba.json) |
| [2 MiB Zstd](matrix-2048k-zstd-7754ae3aaeba.json) | 10,490,137 | 0.1513 | 28,520,540 | 1.901 | 1.342 | [233.74 / 267.46 / 301.25](seek-2048k-zstd-7754ae3aaeba.json) | 58.11 / 70.04 / 86.44 | 14.96 | 7.33 / 31.89 | [300](crash-2048k-zstd-7754ae3aaeba.json) |

**Integrity passed in all six runs.** Each flood wrote 300 s of source data in 12,000 batches. Scans matched all 15,000,000 samples, stream counts, timestamps and digest `2b8410f1b5fc343a`. Python `mcap` 1.7.0 read 12,001 messages per file with CRC validation enabled. The slowest flood ran at 209.8 times the 50,000 samples/s target. Flood measures throughput headroom. The [1,800 s paced run](direct-paced-1x-00ede1c9525e-1800s-1.json) tested sustained capture with the existing defaults.

**Crash loss.** Each configuration used the same 20 seeded SIGKILL offsets at 50,000 samples/s. Every recovered prefix matched its generator. Across all six groups the median, p95 and worst per-trial maximum stream losses were 100, 200 and 300 ms. The worst loss was 3,750 accepted samples on one stream, 200 ms inside the 500 ms goal. Process termination does not test power loss.

**Seek method.** Both latency columns show warm p50 / p95 / max for 100 seeded 10 s windows. After an initial pass and full scan, the same windows were read again, calling `read_samples_window` serially for streams 0–3. Visits count mean chunk reads per whole seek, including repeat visits to the session chunk. Open and read show the first file open and first indexed stream read. The file may already be cached. The tool prints the manual cold-cache command. We left the caches alone.

**Leading suspect for the miss.** In a [separate profiling run](seek-7754ae3aaeba.json) of 256 KiB LZ4, Serde and serde_json accounted for 1,644 of 2,038 [CPU samples](profiles/seek-7754ae3aaeba.json) inside the executable (80.7%). Each call decodes the selected JSON batches before filtering by stream. The MCAP indexes show 2,522,750 values decoded on average for 500,000 returned. The profile includes the scan and both passes and is excluded from the table.

**Conditions.** Runs were sequential on a quiet nine-vCPU AMD EPYC 7763 Linux VM. Physical storage type and power mode were unavailable. Linux `/proc/self/stat` supplied CPU time. Flood rate and CPU seconds per million samples include generation, digesting, writing and finalization. The scan is separate. Seed 42, four streams at 12,500 samples/s, 1,250 values per batch, 64 queued batches, 250 ms flush and 1,000 ms sync were fixed.

Run `cargo run --locked --release -p tracelab-bench --features lz4,zstd -- matrix` from the repository root with Python `mcap`, `lz4` and `zstandard` available. For a retained recording, replace `matrix` with `seek <file> --windows 100 --seed 42`. Both codec features are off by default.

## 0b.4 — Core queries and chart frames

**WebView measurement pending: needs a desktop machine**

**13 December 2026 IST · [a9731392cbbf](https://github.com/aakrit2005/Tracelab/commit/a9731392cbbfab616bc556c41dd79aeb9f04fdce) · Rust 1.88.0 release · [Raw query timings](query-window-a9731392cbbf.json) · [Ubuntu instructions](../../app/RUN-ON-LAPTOP.md)**

| Measurement | Count | p50 ms | p95 ms | Max ms | Output bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| One stream, indexed read and decimation | 400 | 26.26 | 35.23 | 84.34 | 39,032 |
| Four serial streams, sum of core times | 100 | 106.95 | 144.18 | 185.37 | 156,128 |
| Four serial streams, elapsed including packing | 100 | 108.15 | 145.29 | 186.82 | 156,128 |

**The four-stream core p95 exceeded the 0b.3 warm seek target by 44.18 ms.** Of 100 windows, 77 took at least 100 ms in core alone. Each request read 125,000 samples and produced 3,000 points. A binary frame contains a 32-byte header, 32-bit relative microseconds, 64-bit values and one validity byte per point.

**Leading suspect.** Repeated JSON decoding accounted for most sampled CPU activity. In a [separate run](query-window-a9731392cbbf-1.json), Serde and serde_json took 804 of 1,030 [CPU samples inside the executable](profiles/query-window-a9731392cbbf.json) (78.1%). Decimation accounted for 34 (3.3%). This profile includes the warm-up scan. The index counts imply 2,287,950 values decoded per four-stream window on average because each read filters streams after decoding. Profile timings are excluded from the table.

**Input and method.** A [300 s paced capture](direct-paced-1x-7de805722994.json) on 7de805722994 retained 15,000,000 samples with zero losses or stalls. Both warm-up scans produced the same digest as the capture (`2b8410f1b5fc343a`). With no qualifying 0b.3 winner, the capture used 1 MiB uncompressed chunks, 250 ms flush, 1,000 ms sync and 64 queued batches. Seed 42 selected the same 100 ten-second windows as 0b.3. Percentiles use nearest rank. A quiet nine-vCPU Linux VM ran the release queries. Rust `Instant` measured elapsed time and Linux `/proc` supplied machine and capture counters. Physical storage and power mode were unavailable.

**Desktop work remaining.** The app requests plots concurrently and replays the recording as a live-view proxy. IPC, frontend decode, canvas draw, visible-window latency, stalls and the 30 fps four-plot target remain unmeasured. Run one plot, then four plots for 60 seconds each on Ubuntu. Windows (WebView2) and macOS (WKWebView) are deferred.
