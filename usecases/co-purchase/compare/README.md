# Comparisons

`compare.py` answers eight questions with Ursa, NetworkX 3.7 and igraph 1.0.0.
Each cell is its own process with a time limit: `ursa` measured end to end by
the shared runner, a library as `compare.py --cell`, with ingest (Parquet to
graph) and the kernel timed apart and imports outside the clock. A failure or
a timeout is a row of data. Every answer is checked against Ursa's.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  networkx==3.7 igraph==1.0.0 pyarrow numpy scipy
/tmp/cmp/bin/python usecases/co-purchase/compare/compare.py --out /tmp/co-purchase-cmp \
  --python /tmp/cmp/bin/python --ursa target/release/ursa
/tmp/cmp/bin/python usecases/co-purchase/compare/verify.py --ursa target/release/ursa
```

| Question | What it is | Check |
|---|---|---|
| `pagerank` | directed, damping 0.85 | 1e-6 relative |
| `clustering` | local clustering coefficient of every product | 1e-9 relative |
| `jaccard` | Jaccard similarity of the first 5,000 linked pairs | 1e-9 relative |
| `between` | pairs of best sellers (100 books, 100 music) whose shortest paths run through each product | 1e-6 relative |
| `assortativity` | by shelf | 1e-9 relative |
| `louvain`, `leiden` | by modularity | modularity within 0.02, computed here with numpy |
| `walk` | 20,000 walks of eight steps from one product | visits against the exact expected shares, Ursa's too: no further off than 1.2 times what the same number of walks drawn with numpy are |

`verify.py` checks `expected/` without trusting Ursa: against the truth planted
in the sample, and by recomputing the rest in plain Python and NetworkX. That
includes the node2vec walks, against their exact distribution.

The walk check used to allow a fixed distance of 0.05. On the real catalogue all
three engines failed it, by the same 0.001 to 0.002: more products are in reach
there, so 20,000 walks land further from the exact shares. The bar is now
measured on the same graph. Walks with the wrong direction, `q` or a 5% restart
still fail it on both sizes.

## Quirks

- **Links both ways.** For communities and walks Ursa counts a link each way as
  two edges. igraph gets both rows; NetworkX gets weight 2, since its Leiden
  and `random_walk` read weights. The other undirected questions use each pair
  once, as Ursa does: `Graph.simplify()` in igraph, `nx.Graph` in NetworkX.
- **PageRank.** NetworkX stops when the L1 change is below `n * tol`, Ursa
  below `tol`; the cell passes `tol / n`. igraph solves it directly.
- **Betweenness between two sets.** All three count a pair of an undirected
  graph one half. The cells double it, so a score is a number of pairs.
- **NetworkX's Leiden** optimizes `metric='cpm'` by default. With its default
  resolution of 1.0 that finds next to nothing here (modularity 0.0977 in our
  first run); the cell passes `metric='modularity'`.
- **igraph's clustering** is NaN for a product with fewer than two neighbours
  unless `mode="zero"`.
- **igraph's walks** draw from Python's `random` module, one walk a call, and
  that is most of their time.
