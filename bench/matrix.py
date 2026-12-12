"""Independent MCAP stream reads and an offset oracle for the generated fixture."""
import io
import json
from pathlib import Path
import struct
import sys

import mcap
from mcap.records import Message
from mcap.stream_reader import StreamReader
from mcap.writer import CompressionType, Writer

path, codec = Path(sys.argv[1]), sys.argv[2]


def read(blob):
    records = StreamReader(io.BytesIO(blob), validate_crcs=True, record_size_limit=16 << 20)
    return (m for m in records.records if isinstance(m, Message))


original = list(read(path.read_bytes()))
assert len(original) == 201 and original[0].channel_id == 2
if codec != "none":
    writer = Writer(str(path), 16384, compression=CompressionType[codec.upper()], enable_data_crcs=True)
    writer.start(profile="tracelab/v1")
    for topic in ("events", "session", "samples"):
        writer.register_channel("tracelab/" + topic, "json", 0)
    for m in original:
        writer.add_message(m.channel_id, m.log_time, m.data, m.publish_time, m.sequence)
    writer.finish()

# Use the intact file's message indexes, independently of either prefix reader.
blob = path.read_bytes()
pos = 8
chunks, records = [], {}
while pos < len(blob) - 8:
    op, size = struct.unpack_from("<BQ", blob, pos)
    end = pos + 9 + size
    assert end <= len(blob) - 8
    records.setdefault(op, []).append((pos, end))
    if op == 6:
        chunks.append([pos, end, 0])
    if op == 7:
        channel, length = struct.unpack_from("<HI", blob, pos + 9)
        if channel == 3:
            assert length % 16 == 0
            chunks[-1][2] += length // 16
    pos = end
assert pos == len(blob) - 8 and sum(c[2] for c in chunks) == 200


def inside(op):
    start, end = records[op][len(records[op]) // 2]
    return (start + 9 + end) // 2


cuts = [("chunk body", inside(6)), ("after chunk", chunks[len(chunks)//2][1]),
        ("message index", inside(7)), ("chunk index", inside(8)),
        ("summary start", records[15][0][1]), ("footer", inside(2)),
        ("before end magic", pos)]
cuts.extend((f"{i}/64", len(blob) * i // 64) for i in range(65))
rows = []
for label, cut in cuts:
    expected = sum(count for _, end, count in chunks if end <= cut)
    seen, stop = [], "complete"
    try:
        seen.extend(read(blob[:cut]))
    except Exception as e:  # EOF, a partial struct, a short compressed frame or a failed CRC.
        stop = type(e).__name__
    count = sum(m.channel_id == 3 for m in seen)
    exact = seen == original[:len(seen)]
    rows.append(dict(cut=label, offset=cut, expected=expected, python=count,
                     python_original=exact, python_equal=exact and count == expected, python_stop=stop))
print(json.dumps(dict(chunks=chunks, cuts=rows, reader=f"Python mcap {mcap.__version__} StreamReader, CRCs enabled")))
