"""Fetch the Bluesky follow graph before 2024-01-01 (the benchmark's
`bsky23`, 95,744,886 edges) from the benchmark bucket, as little-endian
(i64 from, i64 to) pairs for `measure --edges-bin`.

    pip install pyarrow numpy
    python3 fetch-bsky23.py BUCKET /tmp/bsky23.bin

BUCKET is the bench stack's bucket (`benchmarks/bluesky_cloud/bench-cloud.sh
outputs`). It reads every row group's `from`, `to` and `date_followed`
columns: about 11.7 GB from S3, about 10 minutes from outside AWS.
"""

import datetime
import sys
import time

import numpy as np
import pyarrow as pa
import pyarrow.compute as pc
import pyarrow.fs as fs
import pyarrow.parquet as pq

bucket, out_path = sys.argv[1], sys.argv[2]
s3 = fs.S3FileSystem(region="us-east-1")
f = pq.ParquetFile(
    s3.open_input_file(f"{bucket}/data/deidentified_follows_edgelist.parquet"),
    pre_buffer=True,
)
cutoff = datetime.date(2024, 1, 1)
meta = f.metadata
n, t0 = 0, time.time()
with open(out_path, "wb") as out:
    for r in range(meta.num_row_groups):
        if meta.row_group(r).column(2).statistics.min >= cutoff:
            continue
        t = f.read_row_group(r, columns=["from", "to", "date_followed"])
        t = t.filter(pc.less(t["date_followed"], pa.scalar(cutoff)))
        pairs = np.empty((t.num_rows, 2), dtype="<i8")
        pairs[:, 0] = t["from"].to_numpy()
        pairs[:, 1] = t["to"].to_numpy()
        out.write(pairs.tobytes())
        n += t.num_rows
        if r % 500 == 0:
            print(f"row group {r}: {n} edges, {time.time() - t0:.0f}s", flush=True)
print(f"{n} edges in {time.time() - t0:.0f}s")
