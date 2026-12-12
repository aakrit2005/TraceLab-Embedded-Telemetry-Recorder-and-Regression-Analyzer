# Recovering interrupted recordings

**0b.2 · 12 December 2026 · [964ce7353f13](https://github.com/aakrit2005/Tracelab/commit/964ce7353f13112fec30b29cfe4dc6c183789b8f) · Rust 1.88.0 release**

| Roadmap row | Observation | Decision | Budget |
| --- | --- | --- | --- |
| 1 | Rust returned the exact verified prefix in 216 of 216 cases. | Rewrite complete, CRC-verified chunks to a new file and scan it. | Leave the 5–10 day recovery contingency unused. |

Recovery stops at the first invalid record. The reader requires a complete chunk with a nonzero, valid CRC before delivering any of its samples. It checks message order and per-stream continuity. An open MCAP chunk has an unfinished length field until flush. The reader stops there, even when some payload bytes look readable. A missing footer, summary or data-section CRC cannot erase previously verified batches.

The original stays untouched. The first pass discovers the session, stop reason and last good sequence. The second streams the same prefix to a new uncompressed file. A strict full scan checks the counts and digest. If the first session has not survived, the command refuses to invent a source. All three mid-chunk rewrites verified 94 batches and 11,750 samples each.

**Process kills do not test power loss.** The OS and its page cache survive SIGKILL and abort. These measurements say how much submitted data the reader could reopen. They cannot establish a power-loss bound.

## Truncation matrix

[Plain](recover-matrix-none-964ce7353f13.json) · [LZ4](recover-matrix-lz4-964ce7353f13.json) · [Zstandard](recover-matrix-zstd-964ce7353f13.json)

Each file had 200 batches of 125 values across four streams, a 16 KiB chunk target and 11 chunks. The Rust sample writer created the plain recording. Python re-encoded its messages with LZ4 and Zstandard. Both codecs built successfully. The MCAP CLI was absent, so the independent reader was Python `mcap` 1.7.0 `StreamReader` with CRC validation and no index lookup.

The expected count comes from walking the intact file by opcode and little-endian 64-bit length, then counting channel 3 entries in each chunk's message index. Only chunks ending at or before the cut count. Rust compared each batch to the generated sequence. Python compared each message, including its payload, to the original. Neither reader introduced a message or returned data from a torn chunk.

Each cell gives **expected / Rust / Python** in batches. The JSON files include byte offsets, per-reader equality and stop reasons. There are 71 truncations and one intact control per codec.

| Cut | Plain | LZ4 | Zstandard | Both exact for all three? |
| --- | ---: | ---: | ---: | ---: |
| chunk body | 94 / 94 / 94 | 94 / 94 / 94 | 94 / 94 / 94 | Yes |
| after chunk | 112 / 112 / 112 | 112 / 112 / 112 | 112 / 112 / 112 | Yes |
| message index | 112 / 112 / 112 | 112 / 112 / 112 | 112 / 112 / 112 | Yes |
| chunk index | 200 / 200 / 200 | 200 / 200 / 200 | 200 / 200 / 200 | Yes |
| summary start | 200 / 200 / 200 | 200 / 200 / 200 | 200 / 200 / 200 | Yes |
| footer | 200 / 200 / 200 | 200 / 200 / 200 | 200 / 200 / 200 | Yes |
| before end magic | 200 / 200 / 200 | 200 / 200 / 200 | 200 / 200 / 200 | Yes |

<details>
<summary>All 65 evenly spaced positions, including empty and intact controls</summary>

| Cut | Plain | LZ4 | Zstandard | Both exact for all three? |
| --- | ---: | ---: | ---: | ---: |
| 0/64 | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | Yes |
| 1/64 | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | Yes |
| 2/64 | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | Yes |
| 3/64 | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | Yes |
| 4/64 | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | Yes |
| 5/64 | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | Yes |
| 6/64 | 19 / 19 / 19 | 19 / 19 / 19 | 19 / 19 / 19 | Yes |
| 7/64 | 19 / 19 / 19 | 19 / 19 / 19 | 19 / 19 / 19 | Yes |
| 8/64 | 19 / 19 / 19 | 19 / 19 / 19 | 19 / 19 / 19 | Yes |
| 9/64 | 19 / 19 / 19 | 19 / 19 / 19 | 19 / 19 / 19 | Yes |
| 10/64 | 19 / 19 / 19 | 19 / 19 / 19 | 19 / 19 / 19 | Yes |
| 11/64 | 19 / 19 / 19 | 19 / 19 / 19 | 19 / 19 / 19 | Yes |
| 12/64 | 38 / 38 / 38 | 38 / 38 / 38 | 38 / 38 / 38 | Yes |
| 13/64 | 38 / 38 / 38 | 38 / 38 / 38 | 38 / 38 / 38 | Yes |
| 14/64 | 38 / 38 / 38 | 38 / 38 / 38 | 38 / 38 / 38 | Yes |
| 15/64 | 38 / 38 / 38 | 38 / 38 / 38 | 38 / 38 / 38 | Yes |
| 16/64 | 38 / 38 / 38 | 38 / 38 / 38 | 38 / 38 / 38 | Yes |
| 17/64 | 38 / 38 / 38 | 38 / 38 / 38 | 38 / 38 / 38 | Yes |
| 18/64 | 57 / 57 / 57 | 57 / 57 / 57 | 57 / 57 / 57 | Yes |
| 19/64 | 57 / 57 / 57 | 57 / 57 / 57 | 57 / 57 / 57 | Yes |
| 20/64 | 57 / 57 / 57 | 57 / 57 / 57 | 57 / 57 / 57 | Yes |
| 21/64 | 57 / 57 / 57 | 57 / 57 / 57 | 57 / 57 / 57 | Yes |
| 22/64 | 57 / 57 / 57 | 57 / 57 / 57 | 57 / 57 / 57 | Yes |
| 23/64 | 57 / 57 / 57 | 57 / 57 / 57 | 76 / 76 / 76 | Yes |
| 24/64 | 76 / 76 / 76 | 76 / 76 / 76 | 76 / 76 / 76 | Yes |
| 25/64 | 76 / 76 / 76 | 76 / 76 / 76 | 76 / 76 / 76 | Yes |
| 26/64 | 76 / 76 / 76 | 76 / 76 / 76 | 76 / 76 / 76 | Yes |
| 27/64 | 76 / 76 / 76 | 76 / 76 / 76 | 76 / 76 / 76 | Yes |
| 28/64 | 76 / 76 / 76 | 76 / 76 / 76 | 76 / 76 / 76 | Yes |
| 29/64 | 76 / 76 / 76 | 94 / 94 / 94 | 94 / 94 / 94 | Yes |
| 30/64 | 94 / 94 / 94 | 94 / 94 / 94 | 94 / 94 / 94 | Yes |
| 31/64 | 94 / 94 / 94 | 94 / 94 / 94 | 94 / 94 / 94 | Yes |
| 32/64 | 94 / 94 / 94 | 94 / 94 / 94 | 94 / 94 / 94 | Yes |
| 33/64 | 94 / 94 / 94 | 94 / 94 / 94 | 94 / 94 / 94 | Yes |
| 34/64 | 94 / 94 / 94 | 94 / 94 / 94 | 94 / 94 / 94 | Yes |
| 35/64 | 94 / 94 / 94 | 112 / 112 / 112 | 112 / 112 / 112 | Yes |
| 36/64 | 112 / 112 / 112 | 112 / 112 / 112 | 112 / 112 / 112 | Yes |
| 37/64 | 112 / 112 / 112 | 112 / 112 / 112 | 112 / 112 / 112 | Yes |
| 38/64 | 112 / 112 / 112 | 112 / 112 / 112 | 112 / 112 / 112 | Yes |
| 39/64 | 112 / 112 / 112 | 112 / 112 / 112 | 112 / 112 / 112 | Yes |
| 40/64 | 112 / 112 / 112 | 112 / 112 / 112 | 130 / 130 / 130 | Yes |
| 41/64 | 130 / 130 / 130 | 130 / 130 / 130 | 130 / 130 / 130 | Yes |
| 42/64 | 130 / 130 / 130 | 130 / 130 / 130 | 130 / 130 / 130 | Yes |
| 43/64 | 130 / 130 / 130 | 130 / 130 / 130 | 130 / 130 / 130 | Yes |
| 44/64 | 130 / 130 / 130 | 130 / 130 / 130 | 130 / 130 / 130 | Yes |
| 45/64 | 130 / 130 / 130 | 130 / 130 / 130 | 130 / 130 / 130 | Yes |
| 46/64 | 130 / 130 / 130 | 130 / 130 / 130 | 149 / 149 / 149 | Yes |
| 47/64 | 149 / 149 / 149 | 149 / 149 / 149 | 149 / 149 / 149 | Yes |
| 48/64 | 149 / 149 / 149 | 149 / 149 / 149 | 149 / 149 / 149 | Yes |
| 49/64 | 149 / 149 / 149 | 149 / 149 / 149 | 149 / 149 / 149 | Yes |
| 50/64 | 149 / 149 / 149 | 149 / 149 / 149 | 149 / 149 / 149 | Yes |
| 51/64 | 149 / 149 / 149 | 149 / 149 / 149 | 149 / 149 / 149 | Yes |
| 52/64 | 149 / 149 / 149 | 149 / 149 / 149 | 167 / 167 / 167 | Yes |
| 53/64 | 167 / 167 / 167 | 167 / 167 / 167 | 167 / 167 / 167 | Yes |
| 54/64 | 167 / 167 / 167 | 167 / 167 / 167 | 167 / 167 / 167 | Yes |
| 55/64 | 167 / 167 / 167 | 167 / 167 / 167 | 167 / 167 / 167 | Yes |
| 56/64 | 167 / 167 / 167 | 167 / 167 / 167 | 167 / 167 / 167 | Yes |
| 57/64 | 167 / 167 / 167 | 167 / 167 / 167 | 167 / 167 / 167 | Yes |
| 58/64 | 167 / 167 / 167 | 167 / 167 / 167 | 185 / 185 / 185 | Yes |
| 59/64 | 185 / 185 / 185 | 185 / 185 / 185 | 185 / 185 / 185 | Yes |
| 60/64 | 185 / 185 / 185 | 185 / 185 / 185 | 185 / 185 / 185 | Yes |
| 61/64 | 185 / 185 / 185 | 185 / 185 / 185 | 185 / 185 / 185 | Yes |
| 62/64 | 185 / 185 / 185 | 185 / 185 / 185 | 185 / 185 / 185 | Yes |
| 63/64 | 185 / 185 / 185 | 200 / 200 / 200 | 200 / 200 / 200 | Yes |
| 64/64 | 200 / 200 / 200 | 200 / 200 / 200 | 200 / 200 / 200 | Yes |

</details>

## SIGKILL results

The parent used the same 30 seed-42 offsets between 3 and 12 seconds for each workload. A separate child ran for each trial. The child reported the last accepted index per stream immediately after successful submission and every 10 ms. The parent drained stdout, confirmed signal 9, then scanned the leftover temporary file. Every recovered batch matched the generator.

Loss is the **last accepted index minus the last recovered index for that stream**. The data duration is that count times the sample interval. The tables exclude input still waiting to be batched. Each trial contributes its largest stream loss to the scenario table. Medians average the two central values for even counts. The p95 uses nearest rank.

| Scenario | Trials | Median ms | p95 ms | Worst ms | Worst samples | Above 500 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Direct 1×](kill-direct-964ce7353f13.json) | 30 | 100 | 300 | 300 | 3,750 | 0 |
| [Text](kill-text-964ce7353f13.json) | 30 | 0 | 1,001.6 | 1,001.6 | 626 | 8 |
| [Low rate](kill-low-964ce7353f13.json) | 30 | 100 | 210 | 220 | 22 | 0 |

### Per-stream results

The two loss columns list **median / p95 / worst**. The linked JSON records include the two last indexes and the loss for every stream in each trial.

| Scenario | Stream | Loss in samples | Loss in ms |
| --- | ---: | ---: | ---: |
| Direct 1× | 0 | 1,250 / 2,500 / 2,500 | 100 / 200 / 200 |
| Direct 1× | 1 | 1,250 / 3,750 / 3,750 | 100 / 300 / 300 |
| Direct 1× | 2 | 1,250 / 3,750 / 3,750 | 100 / 300 / 300 |
| Direct 1× | 3 | 1,250 / 3,750 / 3,750 | 100 / 300 / 300 |
| Text | 1 | 0 / 626 / 626 | 0 / 1,001.6 / 1,001.6 |
| Text | 2 | 0 / 626 / 626 | 0 / 1,001.6 / 1,001.6 |
| Text | 3 | 0 / 626 / 626 | 0 / 1,001.6 / 1,001.6 |
| Text | 4 | 0 / 626 / 626 | 0 / 1,001.6 / 1,001.6 |
| Low rate | 0 | 10 / 21 / 22 | 100 / 210 / 220 |

Direct capture used four 12,500 samples/s streams with 1,250 samples per submission. In 15 trials the loss differed between streams. A flush can fall between the four submissions. Low rate used one 100 samples/s stream, with one sample submitted every 10 ms.

### Why text missed by 501.6 ms

The [timing profile](profiles/text-flush-964ce7353f13.json) compares the last stream 1 submission and the last completed dirty flush on each child's monotonic clock. In all eight misses, submission came later. Every stream lost exactly 626 accepted samples. In all 22 other trials a flush followed submission and no accepted samples were lost.

At 2,500 lines/s across four streams, each stream has one sample every 1,600 µs. A full batch spans 625 intervals, exactly one second, and holds 626 samples. Losing that batch costs **626 × 1.6 = 1,001.6 ms** under the requested count-based measure. The 250 ms timer closes a dirty chunk. It cannot shorten the batch already submitted. This explains the miss without any loss of verified chunks. No settings were tuned.

## Targeted aborts

Five direct-capture children ran per interruption point. The parent confirmed signal 6 in all 15. Flush numbers count dirty flushes from 1. The mid-batch hook writes half the selected JSON payload to the real file and calls `std::process::abort()` before the remaining bytes. These probes are enabled only in the benchmark build.

| Scenario | Trials | Median ms | p95 ms | Worst ms | Worst samples | Above 500 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Before flush](kill-before-flush-964ce7353f13.json) | 5 | 300 | 300 | 300 | 3,750 | 0 |
| [After flush](kill-after-flush-964ce7353f13.json) | 5 | 0 | 100 | 100 | 1,250 | 0 |
| [Mid-batch](kill-mid-batch-964ce7353f13.json) | 5 | 200 | 300 | 300 | 3,750 | 0 |

Two of five after-flush aborts lost 100 ms on at least one stream. A flush closes the writer's active chunk while the producer can still enqueue batches. At flush 6, 64 batches were acknowledged and 63 recovered. At flush 8, the counts were 84 and 82. All five files ended on a record boundary after a completed flush.

Each stream column below gives the number of accepted samples lost in that trial.

| Interruption | Stream 0 | Stream 1 | Stream 2 | Stream 3 | Worst ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| `before-flush:5` | 2,500 | 3,750 | 3,750 | 3,750 | 300 |
| `before-flush:6` | 3,750 | 3,750 | 3,750 | 3,750 | 300 |
| `before-flush:7` | 2,500 | 3,750 | 3,750 | 3,750 | 300 |
| `before-flush:8` | 3,750 | 3,750 | 3,750 | 3,750 | 300 |
| `before-flush:9` | 2,500 | 3,750 | 3,750 | 3,750 | 300 |
| `after-flush:5` | 0 | 0 | 0 | 0 | 0 |
| `after-flush:6` | 0 | 0 | 0 | 1,250 | 100 |
| `after-flush:7` | 0 | 0 | 0 | 0 | 0 |
| `after-flush:8` | 0 | 0 | 1,250 | 1,250 | 100 |
| `after-flush:9` | 0 | 0 | 0 | 0 | 0 |
| `mid-batch:46` | 1,250 | 2,500 | 2,500 | 2,500 | 200 |
| `mid-batch:50` | 2,500 | 3,750 | 3,750 | 3,750 | 300 |
| `mid-batch:54` | 1,250 | 1,250 | 1,250 | 1,250 | 100 |
| `mid-batch:58` | 2,500 | 2,500 | 2,500 | 2,500 | 200 |
| `mid-batch:62` | 3,750 | 3,750 | 3,750 | 3,750 | 300 |

## Conditions and reproduction

The release runs used a quiet nine-vCPU Linux VM. Machine records include CPU and memory from Linux `/proc`, disk space, OS, kernel, Rust version and revision. The VM did not expose the physical backing medium or power mode. Process trials used uncompressed 1 MiB chunks, a 64-batch queue, 250 ms dirty flushes and 1,000 ms data syncs. Matrix files closed normally before truncation and used no periodic timers.

From the repository root, build with `cargo build --locked --release -p tracelab-bench`. Put Python 3 with `mcap==1.7.0` on PATH for the matrix. Run the commands separately on Linux.

```sh
target/release/tracelab-bench recover-matrix
target/release/tracelab-bench kill-run
target/release/tracelab-bench recover source.mcap.tmp recovered.mcap
```
