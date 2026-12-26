# Shared comparison engines

The tools people already use for graph questions, each wrapped once so that every use case can compare against them the same way. The pattern is `benchmarks/compare/`'s: each cell (one engine, one question) is its own process with a time and a memory limit, a failure is a row of data, and every answer is checked against Ursa's.

| Engine | What it stands for |
|---|---|
| `networkx`, `igraph`, `rustworkx` | The Python graph libraries. Their first six algorithms are run by `benchmarks/compare/cell.py`, imported from there |
| `networkit` | A parallel C++ library, called from Python |
| `duckdb` | "You already have DuckDB": joins and recursive CTEs, nothing installed |
| `duckpgq` | DuckDB's SQL/PGQ extension: `GRAPH_TABLE` patterns and its graph functions |
| `gap` | The GAP Benchmark Suite, compiled from source. The reference for raw kernel speed |

## What each one runs

| Algorithm | networkx | igraph | rustworkx | networkit | duckdb | duckpgq | gap |
|---|---|---|---|---|---|---|---|
| `degree` (out) | yes | yes | yes | yes | yes | | |
| `pagerank` | yes | yes | yes | yes | | yes | yes |
| `wcc` | yes | yes | yes | yes | yes | yes | yes |
| `scc` | yes | yes | yes | yes | | | |
| `triangles` (per node) | yes | | | yes | yes | | |
| `triangle_count` (total) | yes | | | yes | yes | yes | yes |
| `louvain` | yes | yes | | yes (PLM) | | | |
| `bfs` (hops from the source) | yes | yes | yes | yes | yes | yes | yes |
| `reach` (what the source reaches) | yes | yes | yes | | yes | yes | |
| `sssp` (weighted) | yes | yes | yes | yes | yes | | yes |
| `betweenness` (exact) | yes | yes | yes | yes | | | |
| `chains` (a → b → c, by a) | | | | | yes | yes | |
| `hierarchy` (layer in a DAG) | yes | | yes | | yes | | |

An empty cell is `unsupported`, with the reason in `results.json`.

**The `duckpgq` column has not been run.** The machine these adapters were written on cannot reach DuckDB's extension host, so the queries are untested against DuckPGQ. Its answers go through the same check as everyone else's when it does install.

Every other cell marked yes agrees with Ursa on the karate club (directed, and with `--undirected`), and on generated graphs of 20,000 and 1,000,000 edges (`synth.py`), except that `betweenness` was not run at 1,000,000. `hierarchy` needs Ursa 0.17.

## Install

Every version is pinned in [`pins.toml`](pins.toml), and nowhere else.

```bash
uv venv /tmp/eng -p 3.12
uv pip install -p /tmp/eng/bin/python $(python3 usecases/_engines/pins.py)
sh usecases/_engines/gap/build.sh          # GAP, into ~/.cache/ursa-usecases/_engines/gapbs
```

- NetworKit 11.3 has wheels for x86-64 Linux, for arm64 Linux from Python 3.14, and for macOS 26. Elsewhere leave it out: its cells are then `unsupported`.
- GAP needs a C++ compiler with OpenMP. Apple's has none, so on a Mac set `CXX=g++-15` or whichever GCC is installed. `GAPBS_DIR` puts the build somewhere else; set it for `engines.py` too.
- DuckPGQ is downloaded by DuckDB itself, once per run. If that fails, its cells are `unsupported` and carry DuckDB's error.

## Run every engine on a graph

```bash
py=/tmp/eng/bin/python
$py usecases/_engines/prep.py --edges usecases/karate/sample/edges.parquet \
    --nodes usecases/karate/sample/nodes.parquet --undirected --weights synthetic \
    --out /tmp/engines/karate
$py usecases/_engines/engines.py --graph /tmp/engines/karate --out /tmp/engines/karate-out \
    --python $py --ursa target/release/ursa
```

`prep.py` cleans the edge list and writes the Parquet files that every engine starts from. Its time is charged to none of them. `engines.py` runs one cell at a time, writes `results.json` and `summary.md`, and exits 1 if an engine failed or disagreed with Ursa. `synth.py` makes a graph of any size to test with. Limits: `--timeout`, `--mem-limit-gb`, `--threads`. `--runs 3` for times to compare.

## The two clocks

- **End to end**: the Parquet files on disk to the answer in memory.
- **Loaded**: the same question again in the same process, with the graph in memory.

Every engine reads the same `edges.parquet` and `nodes.parquet`. What each clock covers:

| Engine | End to end | Loaded |
|---|---|---|
| Python libraries, NetworKit | read the Parquet files, number the nodes from 0, build the graph, run, answer as NumPy arrays | run, answer as NumPy arrays |
| DuckDB, DuckPGQ | load the files into tables, run the query, fetch | run the query, fetch |
| GAP | empty: it reads files of its own, made by our converter (`convert_s`) | the kernel's own call, nothing else |
| Ursa | define the graph over the files and answer, index build included, answer written to Parquet | the same statement again, answer written to Parquet |

What keeps them fair:

- **Loaded is the second run, for every engine.** Ursa's first run builds its index, and the others' first run starts their threads. `kernel_s` has the first run and `warm_s` the second; `loaded_s` picks by this rule. A first run of more than `--warm-limit` seconds (60) stands in for the second, except in Ursa, which always runs twice.
- **Ursa's result cache is off** (`SET ursa.result_cache = false`, so Ursa 0.18 or later). With it, the second run would read the first one's answer back and compute nothing.
- **`--runs 3`** runs each cell three times, each in a new process, the engines taking turns, and reports the middle time of each clock. One failure or one wrong answer is the cell's result.
- Imports and process start are in neither clock; `process_s` has them. Ursa's clocks come from its `.timer`, which counts in milliseconds, so on very small graphs its loaded times are only roughly right.

## Use it from a use case's `compare.py`

```python
sys.path.insert(0, str(USECASE.parent / "_engines"))
import engines

limits = engines.Limits(python=a.python, ursa=a.ursa, timeout=a.timeout)
```

**A standard algorithm.** Prepare the graph, then compare. `engines.compare` runs Ursa too and checks each answer:

```python
rows = engines.compare(graph_dir, ["networkit", "gap"], ["pagerank", "wcc"], limits, runs=3)
```

`engines.algorithm(engine, algo, graph_dir, limits)` runs one cell and returns `(record, (ids, values))`.

**Your own SQL**, in DuckDB or DuckPGQ. `{data}` is the data directory; `setup` is on the ingest clock:

```python
rec, rows = engines.sql("duckdb", BLAST_RADIUS, data, limits, setup=VIEWS)
```

**Your own Python**, for a question no shared algorithm covers. `questions.py` defines `ingest(data, question)` and `kernel(handle, question)`; put its imports at the top, where they are not timed:

```python
rec, rows = engines.call("networkx", HERE / "questions.py", "blast_radius", data, limits)
```

`rows` is a list of `[id, value]`, or whatever rows the query returned. `rec` has `status` (`ok`, `unsupported`, `error`, `timeout`, `memory`), the clocks, `version` and `peak_rss_bytes`. With `sql` and `call`, checking against Ursa's answer is the use case's job.

## How answers are checked

| Algorithm | Rule |
|---|---|
| `degree`, `triangles`, `triangle_count`, `bfs`, `reach`, `chains`, `hierarchy` | exactly equal |
| `wcc`, `scc` | the same partition |
| `pagerank` | within 1e-3 of the top score |
| `louvain` | modularity no more than 0.05 below Ursa's |
| `sssp`, `betweenness` | within 1e-9 and 1e-6, relative |

## Where engines differ

- **PageRank, stopping.** All stop when the total change is below 1e-6, or after 100 rounds, except igraph, which solves to its own precision. NetworkX and rustworkx multiply the tolerance by the node count, so they are given it divided by that. NetworKit defaults to the L2 norm and is set to L1.
- **PageRank, nodes without out-edges.** Ursa and the libraries spread their score over all nodes. NetworKit does so only when asked, and is. GAP never does. That scales all of GAP's scores by one factor, so they are rescaled to sum to 1, outside the clock.
- **GAP's answers.** GAP prints times, not results. `gap/gap_cell.cc` includes each kernel's unmodified source, times the call and writes the answer. BFS returns parents, which are turned into hops outside the clock. SSSP takes integer weights only.
- **Undirected graphs.** `prep.py --undirected` writes each edge both ways and the directed algorithms run on that. Betweenness is then twice the undirected value, for every engine.
- **Betweenness is exact**, so its cost is nodes times edges. Leave it out of large graphs (`--skip betweenness`).
- **`hierarchy` needs a graph without cycles.** By default it uses only the edges with `src < dst`. For data that has no cycles, prepare with `--acyclic` to use them all; on a cycle, DuckDB's query runs until its time limit.
- **Integer ids only.** Number string ids first.
- **Synthetic weights** (`--weights synthetic`) exist to test `sssp` and mean nothing.

## Add an engine

Write `adapters/<name>_.py` with the names described in `adapters/__init__.py`, add it to `MODULES` there, and pin its version in `pins.toml`.
