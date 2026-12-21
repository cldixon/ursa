# Comparisons

`compare.py` answers four questions with Ursa, DuckDB and NetworkX, in the
pattern of `benchmarks/compare/cell.py`: each cell (engine x question) is its
own process, with a time limit; imports are outside the clock; ingest (file
to graph or views) and the kernel are timed apart; a failure or an
`unsupported` question is a row of data, not a gap. Every answer is checked
against `ursa`'s: the same set of crates and the same hops for the two walks,
`1e-6` relative for PageRank, modularity within 0.02 for Louvain.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  duckdb==2.0.1 networkx==3.7 pyarrow numpy scipy
/tmp/cmp/bin/python usecases/crates/compare/compare.py --out /tmp/crates-cmp \
  --python /tmp/cmp/bin/python                          # the sample
/tmp/cmp/bin/python usecases/crates/compare/compare.py --out /tmp/crates-cmp-mid \
  --python /tmp/cmp/bin/python --data ~/.cache/ursa-usecases/crates/mid --timeout 1800
```

## Quirks

- **DuckDB, version-aware blast radius.** A plain recursive CTE keeps one row
  per path, so a crate reached many ways is many rows. `USING KEY (id)`
  (DuckDB 1.3 and later) keeps one row per crate, and the recursive step
  reads the rows so far as `recurring.up` to keep each crate's fewest hops.
- **DuckDB, reach.** `UNION` (not `UNION ALL`) removes duplicates each round,
  so the CTE stops when no new crate turns up.
- **DuckDB, PageRank and Louvain.** No built-in; `unsupported`.
- **NetworkX, PageRank.** NetworkX stops when the L1 change is below
  `n * tol`, Ursa below `tol`. The cell passes `tol / n`. With the same
  `tol = 1e-12` on `mid` (418k nodes), NetworkX stops early and its smallest
  scores are 0.7% off the converged ones.
- **NetworkX, Louvain.** On the graph read as undirected, `seed=1`. Its
  partition differs from Ursa's (both are randomised); the check is
  modularity.
- **NetworkX, ingest.** Building a `DiGraph` from 2.9M Parquet rows takes
  most of each NetworkX cell's time on `mid`; the kernel is in brackets.
