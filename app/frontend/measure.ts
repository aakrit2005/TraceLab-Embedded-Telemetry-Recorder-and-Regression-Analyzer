import { invoke } from "@tauri-apps/api/core";
import { version } from "@tauri-apps/api/package.json";
import type uPlot from "uplot";
import { decode } from "./frame";

function stats(values: number[]) {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const at = (p: number) => sorted[Math.ceil(sorted.length * p) - 1];
  return { p50: at(.5), p95: at(.95), max: at(1) };
}

let nextId = 0;

export function measure(plots: uPlot[], update: (s: string) => void, saved: (s: string) => void) {
  const started = new Date().toISOString();
  const requests: Record<string, number>[] = [];
  const gaps: number[] = [], groups: number[] = [];
  const fps = Array<number>(60).fill(0);
  let start = 0, last = 0, tick = 0, frames = 0, skipped = 0, stale = 0, second = 0;
  let running = true, ready = false, raf = 0, pending: Promise<void> | null = null;

  async function read(plot: uPlot, stream: number, startUs: number) {
    const requestId = ++nextId;
    const before = performance.now();
    const raw = await invoke<ArrayBuffer>("query_window", {
      requestId, stream, startUs, endUs: startUs + 10_000_000, maxPoints: 3000,
    });
    const received = performance.now();
    if (!running) return false;
    const f = decode(raw);
    if (f.id !== requestId || f.stream !== stream || f.origin !== BigInt(startUs)) {
      stale++;
      return false;
    }
    // uPlot uses null for gaps. Keep the typed value array on gap-free frames.
    const y = f.valid.includes(0) ? Array.from(f.values, (v, i) => f.valid[i] ? v : null) : f.values;
    const decoded = performance.now();
    // batch commits the canvas draw synchronously instead of queuing a microtask.
    plot.batch(() => plot.setData([f.times, y]));
    const drawn = performance.now();
    const decodeMs = decoded - received;
    requests.push({
      request_id: requestId, stream, start_us: startUs, bytes: raw.byteLength,
      core_query_ms: f.coreMs, ipc_ms: decoded - before - decodeMs - f.coreMs,
      decode_ms: decodeMs, draw_ms: drawn - decoded, visible_ms: drawn - before,
    });
    return true;
  }

  async function finish(reason: string) {
    if (!running) return;
    running = false;
    cancelAnimationFrame(raf);
    const elapsed = tick ? performance.now() - start : 0;
    update("Saving…");
    await pending;
    const stalls = gaps.filter(ms => ms > 50);
    const stages = ["core_query_ms", "ipc_ms", "decode_ms", "draw_ms", "visible_ms"];
    const measured = fps.slice(0, Math.ceil(elapsed / 1000));
    const report = {
      started_utc: started, plots: plots.length, reason, elapsed_ms: elapsed,
      complete: reason === "complete" && frames > 0, tauri_api: version, user_agent: navigator.userAgent,
      screen: [screen.width, screen.height], viewport: [innerWidth, innerHeight],
      device_pixel_ratio: devicePixelRatio,
      settings: { width_px: 1500, max_points: 3000, window_us: 10_000_000, step_s: 1/30, duration_s: 60 },
      frames, presented_fps: elapsed ? frames * 1000 / elapsed : 0,
      fps_by_second: measured, fps: stats(measured), coalesced_windows: skipped, stale,
      raf_gaps_ms: stats(gaps), stalls: { count: stalls.length, max_ms: stats(stalls)?.max ?? 0, gaps_ms: stalls },
      stages: Object.fromEntries(stages.map(key => [key, stats(requests.map(r => r[key]))])),
      all_plots_ms: stats(groups), requests,
    };
    try {
      const path = await invoke<string>("save_results", { report });
      saved(`${reason} · ${report.presented_fps.toFixed(1)} fps · ${stalls.length} stalls · ${path}`);
    } catch (e) { saved(`Save failed · ${e}`); }
  }

  function frame(now: number) {
    if (!tick) start = last = now;
    const elapsed = now - start;
    if (tick) gaps.push(now - last);
    last = now;
    // Count only a fresh, complete plot set at the next presentation opportunity.
    if (ready && elapsed < 60_000) {
      frames++;
      fps[Math.floor(elapsed / 1000)]++;
      ready = false;
    }
    if (elapsed >= 60_000) { void finish("complete"); return; }
    if (Math.floor(elapsed / 1000) > second) {
      second = Math.floor(elapsed / 1000);
      update(`${second} / 60 s · ${(frames*1000/elapsed).toFixed(1)} fps · ${gaps.filter(ms => ms > 50).length} stalls`);
    }
    // A busy plot set skips intermediate windows. The next free tick uses the latest.
    const startUs = Math.round((tick++ % (290 * 30 + 1)) * 1_000_000 / 30);
    if (pending) skipped++;
    else {
      const before = performance.now();
      pending = Promise.all(plots.map((p, i) => read(p, i, startUs)))
        .then(ok => {
          if (running && ok.every(Boolean)) {
            groups.push(performance.now() - before);
            ready = true;
          }
        })
        .catch(error => { void finish(String(error)); })
        .finally(() => { pending = null; });
    }
    raf = requestAnimationFrame(frame);
  }
  raf = requestAnimationFrame(frame);
  return () => { void finish("stopped"); };
}
