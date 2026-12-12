import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { decode } from "./frame";

const fixture = () => Uint8Array.from(readFileSync(new URL("./v1.bin", import.meta.url))).buffer;

test("decodes the Rust encoder fixture including an odd count and a gap", () => {
  const f = decode(fixture());
  expect(f).toMatchObject({ id: 7, stream: 2, origin: 100n, coreMs: 1.5 });
  expect(f.times).toEqual(new Uint32Array([0, 10, 20]));
  expect(f.values).toEqual(new Float64Array([1.5, 0, -2]));
  expect(f.valid).toEqual(new Uint8Array([1, 0, 1]));
});

test.each([[0, 0, "magic"], [4, 2, "version"], [12, 9, "length"], [73, 2, "flag"]])
  ("rejects a corrupt byte at %i", (offset, value, reason) => {
    const bytes = fixture();
    new DataView(bytes).setUint8(offset, value);
    expect(() => decode(bytes)).toThrow(reason);
  });

test("rejects short headers, incomplete frames and trailing bytes", () => {
  const bytes = fixture();
  for (const n of [0, 31, bytes.byteLength - 1]) {
    expect(() => decode(bytes.slice(0, n))).toThrow("length");
  }
  const extra = new Uint8Array(bytes.byteLength + 1);
  extra.set(new Uint8Array(bytes));
  expect(() => decode(extra.buffer)).toThrow("length");
});
