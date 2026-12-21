# ursa-format

A **Labs prototype** of the Ursa graph index format: a graph index file that
is read by byte range (`.ugi`), and a snapshot table of such files. The spec
is [`design/graph-index-format.md`](../design/graph-index-format.md). The
format is a draft and is not frozen. Nothing in the engine's query path uses
this crate, and it is not published.

## What is here

| Path | What |
|---|---|
| `src/header.rs`, `meta.rs` | The header, section directory, footer and JSON metadata. |
| `src/paged.rs`, `varint.rs`, `keys.rs` | Pages and their two-level directory; the adjacency codec; the key index. |
| `src/writer.rs` | Writes a base or a delta segment. |
| `src/io.rs` | The reader's driver: a cache of byte ranges and a loop that fetches what an operation missed, one round at a time. No I/O of its own. |
| `src/segment.rs`, `view.rs` | Reads of one segment; reads of a snapshot (a base and its deltas, merged). |
| `src/table.rs`, `store.rs` | Manifests, commit, compaction, time travel, diff, garbage collection; a directory store with put-if-absent. |
| `src/graph.rs` | Node orders and a reference graph for tests and the harness. |
| `src/bridge.rs` | To and from `ursa_core::Topology` and `IdMap` (feature `ursa-core`). |
| `src/remote.rs` | `RemoteSource`: S3 and HTTP(S) range reads through `object_store` (feature `remote`). |
| `tests/spec.rs` | The spec's worked example, byte for byte. |
| `tests/hostile.rs` | Truncated, bit-flipped and mutated files. |
| `tests/remote.rs` | The remote source against a local HTTP server. |
| `examples/inspect.rs` | Writes and prints the worked example. |
| `examples/measure.rs` | The measurement harness (the network counted, not timed). |
| `examples/remote.rs` | The same reads timed over a real network. |
| `results/` | Its output for the runs the spec quotes. |

## Checks

```bash
cargo test -p ursa-format
cargo test -p ursa-format --features ursa-core
cargo test -p ursa-format --features remote
cargo check -p ursa-format --target wasm32-unknown-unknown
cargo run -p ursa-format --example inspect
```

## Reproducing the measurements

```bash
cargo build --release -p ursa-format --example measure
M=./target/release/examples/measure
$M --nodes 2000000 --degree 32 --mu 0.4 --out ursa-format/results/sbm-2m-mu04.json
$M --nodes 2000000 --degree 32 --mu 0.7 --out ursa-format/results/sbm-2m-mu07.json
$M --nodes 6000000 --degree 32 --mu 0.4 --out ursa-format/results/sbm-6m-mu04.json
```

The 6M run needs about 12 GiB of memory and several minutes. `--quick` runs
one configuration. The graphs are synthetic (seed 7), so the counts
reproduce exactly; timings do not.

The airline run uses the engine's example data. Build the CLI, export the
routes, then measure:

```bash
cargo build -p ursa-cli
mkdir -p /tmp/airlines
./target/debug/ursa -f ursa-format/results/airlines-export.sql   # reads data.ursagraph.dev, writes /tmp/airlines/routes.csv
$M --edges /tmp/airlines/routes.csv --hot 64 --out ursa-format/results/airlines-t100.json
```

`measure` simulates the network: files are in memory and the session counts
rounds, requests and bytes. See section 12.1 of the spec for the method and
section 14 for what has not been measured.

## Over S3: Bluesky 2023

Section 12.9 of the spec. The graph is the benchmark's `bsky23` (Bluesky
follows before 2024, 95.7M edges), fetched from the benchmark bucket:

```bash
python3 ursa-format/results/fetch-bsky23.py BUCKET /tmp/bsky23.bin    # about 11.7 GB read from S3
$M --edges-bin /tmp/bsky23.bin --main-only --write-dir /tmp/ugi --out ursa-format/results/bsky23.json
# copy /tmp/ugi/*.ugi to s3://BUCKET/results/labs-graph-index/bsky23/
cargo run --release -p ursa-format --features remote --example remote -- \
    --url s3://BUCKET/results/labs-graph-index/bsky23 --seeds /tmp/ugi/seeds.json \
    --queries 400 --out ursa-format/results/bsky23-s3.json
```

`--write-dir` writes the default configuration's base, eight deltas and the
seeds' keys. `remote` takes credentials and the region from the usual `AWS_*`
variables; `--url` may also be an `https://` prefix, or a local directory to
check that the counts match the network run.
