# Comparisons

| File | What it does |
|---|---|
| `compare.py` | Runs Ursa, GAP, NetworKit, igraph and NetworkX on one graph through the shared engines in [`usecases/_engines/`](../../_engines/), checks every answer against Ursa's, and writes a leaderboard |
| `verify.py` | Works out every answer in `expected/` again with NetworkX and plain Python, from the text files and not from Ursa's Parquet |

```bash
python3 usecases/_engines/pins.py                        # the pinned versions
uv venv /tmp/eng -p 3.12
uv pip install -p /tmp/eng/bin/python $(python3 usecases/_engines/pins.py)
sh usecases/_engines/gap/build.sh                        # a Mac needs CXX=g++-15 or so
/tmp/eng/bin/python usecases/standard-graphs/compare/compare.py \
    --size com-Orkut --threads 1,all --out /tmp/com-Orkut --report
```

An engine that is not installed is reported as `not installed` and is not a
failure. Each cell runs three times, each in a new process, and the middle time
counts (`--runs`). `--report` writes `reports/<date>-<machine>-<graph>-<release>-compare.md`.
Use it on a quiet machine only.

## Read the numbers with these in mind

The parameters, the two clocks and the rules for "the same answer" are in
[`usecases/_engines/README.md`](../../_engines/README.md). What matters most here:

- **GAP is the ceiling, not a product.** Its loaded clock covers the kernel
  alone. Ursa's covers a whole SQL statement on a loaded graph, with the answer
  written to a Parquet file, and counts in milliseconds.
- **Per core.** `--threads 1,all` runs everything twice. The one-thread rows say
  who does more with one core; the others say who uses the machine.
- **PageRank** here runs until the total change is under 1e-6. That is not
  Graphalytics' definition, which is a fixed ten rounds: `02-pagerank-ldbc.sql`
  and `validate.py` use that one.
- **Louvain on a directed graph is not like for like.** Ursa counts a pair
  linked both ways as two edges. The shared engines give the libraries one edge
  per pair, and score everybody on that graph, so Ursa is scored on something it
  was not maximizing. On the made-up sample that costs it: 0.328 where igraph
  scores 0.357, and 0.350 to 0.351 when Ursa is given one edge per pair. On the
  real graphs it hardly matters:

  | Graph | Pairs linked both ways | Ursa on the edges as given | Ursa on one edge per pair |
  |---|---:|---:|---:|
  | `email-Eu-core`, 5 seeds | 55.2% | 0.4104 to 0.4141 | 0.4134 to 0.4148 |
  | `web-Google`, 5 seeds | 18.1% | 0.9775 to 0.9777 | 0.9777 |
  | `wiki-Talk`, 3 seeds | 7.8% | 0.5763 to 0.5808 | 0.5768 to 0.5799 |

  Both columns are scored on one edge per pair. On an undirected graph
  (LiveJournal, Orkut, `ca-GrQc`) every pair is stored both ways, so there is no
  difference.
- **GAP's PageRank on `wiki-Talk`** is about 0.1% off the top score, the furthest
  of any engine, and within the rule: see "What the real graphs show" in
  [`../README.md`](../README.md).
- **Memory.** Preparing the graph and checking answers happen in NumPy, outside
  the engines. If that runs out of memory the cell says `memory`; if the graph
  cannot be prepared at all, nothing runs.
- **Triangles** are counted for the whole graph, because GAP does nothing else.
  igraph only lists triangles, so it has no cell.
- **Betweenness** on an undirected graph is twice the usual value, in every engine.

## What is left out

- NetworkX above 20,000,000 stored edges. Below that it runs, and a cell that
  passes the time or memory limit says `timeout` or `memory`.
- Exact betweenness where nodes times stored edges is above 2,000,000,000.
- Shortest weighted paths where the graph has no weights.
- Neo4j GDS, which the issue calls optional.
