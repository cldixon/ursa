# Comparisons

`compare.py` runs Ursa and NetworkX 3.7 on five questions. Each cell is its
own process: `ursa` measured end to end by the shared runner, NetworkX as
`compare.py --cell`, with ingest (Parquet to `nx.Graph`) and the kernel timed
apart and imports outside the clock. Every answer is checked against Ursa's.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python networkx==3.7 pyarrow scipy
/tmp/cmp/bin/python usecases/karate/compare/compare.py --out /tmp/karate-cmp --python /tmp/cmp/bin/python
```

Quirks:

- **Direction.** The edges are stored once each. Ursa reads them both ways
  (`direction => 'both'`); NetworkX loads them into an undirected `nx.Graph`.
  Undirected betweenness in NetworkX (`normalized=False`) counts each pair
  once, as Ursa's `direction => 'both'` does.
- **PageRank.** NetworkX stops when the L1 change is below `n * tol`, Ursa
  below `tol`; both are given `tol = 1e-12` to compare converged scores.
- **Louvain.** Randomised in both, and seeded differently, so the partitions
  may differ: the check is modularity, on the same undirected graph, within
  0.02 of Ursa's.
- **Imports.** `nx.pagerank` imports SciPy lazily; the cell imports it before
  the clock starts.
