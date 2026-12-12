# TraceLab 0b measurements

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
