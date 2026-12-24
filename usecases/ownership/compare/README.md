# Comparisons

`compare.py` answers four questions with Ursa, DuckDB (recursive CTEs, the usual
way to do this) and NetworkX. Each cell is its own process with a time limit.
Imports are outside the clock, and ingest and the kernel are timed apart. Every
answer must be the same set of rows as Ursa's.

**The DuckDB and NetworkX cells have not been run.** Neither library could be
installed in the session that wrote this, so there are no timings and no report.
Ursa's four cells ran. The first three DuckDB queries were run unchanged in
SQLite on the sample and gave Ursa's answers; the fourth uses DuckDB's own
`USING KEY`, so SQLite checked that answer with a different query.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  duckdb==2.0.1 networkx==3.7 pyarrow numpy scipy
/tmp/cmp/bin/python usecases/ownership/compare/compare.py --out /tmp/ownership-cmp \
  --python /tmp/cmp/bin/python --ursa target/release/ursa
```

## Quirks

- **Cycles in a recursive CTE.** `UNION` stops when no new row turns up, but a
  row that carries a level count is always new on a cycle. The ultimate-parent
  query avoids this by starting at the tops and walking down: a ring has no top,
  so the walk never enters one.
- **DuckDB, cycles.** There is no strong-components function, so the query
  builds every (entity, owner at any depth) pair. That may not finish on `mid`.
- **DuckDB, hidden groups.** Components are label propagation in a recursive
  CTE with `USING KEY`, one row per node.
- **NetworkX, exposure.** `multi_source_dijkstra_path_length` with
  `weight=None`, where every edge counts 1.
