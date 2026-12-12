// TLVW v1 is little endian. Only the validity bytes distinguish gaps from zeroes.
export function decode(buffer: ArrayBuffer) {
  if (!(buffer instanceof ArrayBuffer) || buffer.byteLength < 32) throw Error("bad frame length");
  const h = new DataView(buffer);
  if (h.getUint32(0) !== 0x544c5657) throw Error("bad frame magic");
  if (h.getUint16(4, true) !== 1) throw Error("bad frame version");
  const id = h.getUint32(6, true);
  const stream = h.getUint16(10, true);
  const count = h.getUint32(12, true);
  const origin = h.getBigUint64(16, true);
  const coreMs = Number(h.getBigUint64(24, true)) / 1e6;
  const valuesAt = 32 + 4 * (count + count % 2);
  if (count > 3000 || buffer.byteLength !== valuesAt + 9 * count) throw Error("bad frame length");
  const times = new Uint32Array(buffer, 32, count);
  const values = new Float64Array(buffer, valuesAt, count);
  const valid = new Uint8Array(buffer, valuesAt + 8 * count, count);
  for (let i = 0; i < count; i++) {
    if (valid[i] > 1) throw Error("bad validity flag");
    if (times[i] >= 10_000_000 || (i > 0 && times[i] < times[i - 1])) throw Error("bad timestamp");
    if (!Number.isFinite(values[i])) throw Error("bad sample");
  }
  return { id, stream, origin, coreMs, times, values, valid };
}
