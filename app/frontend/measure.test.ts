import { readFileSync } from "node:fs";
import { expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import type uPlot from "uplot";
import { measure } from "./measure";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

test("a busy plot skips ahead, counts only fresh frames and ignores stale replies", async () => {
  let frame: FrameRequestCallback;
  vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { frame = f; return 1; });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("screen", { width: 1920, height: 1080 });
  for (const key of ["innerWidth", "innerHeight", "devicePixelRatio"]) vi.stubGlobal(key, 1);
  const mock = vi.mocked(invoke);
  const plot = { batch: (f: () => void) => f(), setData: vi.fn() };
  const fixture = () => Uint8Array.from(readFileSync(new URL("./v1.bin", import.meta.url))).buffer;
  const first = Promise.withResolvers<ArrayBuffer>();
  mock.mockReturnValueOnce(first.promise).mockResolvedValueOnce(fixture()).mockResolvedValueOnce("saved");
  const saved = Promise.withResolvers<string>();
  try {
    const stop = measure([plot as unknown as uPlot], vi.fn(), saved.resolve);
    frame!(10);
    frame!(30);
    frame!(90);
    expect(mock).toHaveBeenCalledTimes(1);
    const bytes = fixture();
    const header = new DataView(bytes);
    header.setUint32(6, (mock.mock.calls[0][1] as {requestId: number}).requestId, true);
    header.setUint16(10, 0, true);
    header.setBigUint64(16, 0n, true);
    first.resolve(bytes);
    await new Promise(resolve => setTimeout(resolve, 0));
    frame!(110);
    expect(mock.mock.calls[1][1]).toMatchObject({startUs: 100_000, endUs: 10_100_000});
    await new Promise(resolve => setTimeout(resolve, 0));
    stop();
    await saved.promise;
    expect(plot.setData).toHaveBeenCalledTimes(1);
    expect(plot.setData.mock.calls[0][0][1]).toEqual([1.5, null, -2]);
    expect(mock.mock.calls[2][1]).toMatchObject({report: {
      frames: 1, coalesced_windows: 2, stale: 1, complete: false,
      stalls: { count: 1, max_ms: 60 },
    }});
  } finally { vi.unstubAllGlobals(); }
});
