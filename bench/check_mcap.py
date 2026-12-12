"""Read a direct matrix recording independently, including chunk and data CRCs."""
import importlib
import json
import sys

import mcap
from mcap.reader import NonSeekingReader

path, codec = sys.argv[1:]
try:
    if codec != "none":
        importlib.import_module({"lz4": "lz4.frame", "zstd": "zstandard"}[codec])
except ImportError as error:
    print(json.dumps({"status": "not tested", "reason": str(error)}))
    sys.exit()

counts = [0] * 4
with open(path, "rb") as f:
    reader = NonSeekingReader(f, validate_crcs=True)
    for seq, (_, channel, msg) in enumerate(reader.iter_messages(log_time_order=False)):
        assert msg.sequence == seq
        if seq == 0:
            assert channel.id == 2
            continue
        b = json.loads(msg.data)
        stream = (seq - 1) % 4
        assert channel.id == 3 and b["t"] == "batch" and b["stream"] == stream
        assert b["first"] == counts[stream] and b["start_us"] == b["first"] * 80
        assert msg.log_time == msg.publish_time == b["start_us"] * 1000
        assert b["interval_us"] == 80 and len(b["values"]) == 1250 and not b["missing"]
        counts[stream] += len(b["values"])
assert counts == [3_750_000] * 4
print(json.dumps({"status": "passed", "mcap": mcap.__version__, "validate_crcs": True,
                  "messages": seq + 1, "stream_samples": counts}))
