# Comparisons

`compare.py` answers six questions with Ursa, DuckDB (recursive CTEs, the usual
way to do this) and NetworkX. Each cell is its own process with a time limit.
Imports are outside the clock, and ingest and the kernel are timed apart. Every
answer must be the same set of rows as Ursa's.

All three agree on every question on both samples, and on the four that GLEIF
alone can answer on [all of GLEIF](../reports/2026-12-24-cloud-4cpu-16gb-mid-0.17.0-dev-compare.md).
The times there are one run on a shared machine, so read them as rough. **DuckDB
was the fastest on all four**, at 0.4 to 0.7 seconds against Ursa's 1.0 to 1.9,
and NetworkX took 14 to 17, most of it loading. Ursa's figure is a whole process
on a new database. Much of it is building an index over 3.5 million nodes, of
which most have no edge at all.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  duckdb==2.0.1 networkx==3.7 pyarrow numpy scipy
/tmp/cmp/bin/python usecases/ownership/compare/compare.py --out /tmp/ownership-cmp \
  --python /tmp/cmp/bin/python --ursa target/release/ursa   # both samples
```

For `mid`, add `--data ~/.cache/ursa-usecases/ownership/mid`.

## Quirks

- **Cycles in a recursive CTE.** `UNION` stops when no new row turns up, but a
  row that carries a level count is always new on a cycle. The ultimate-parent
  query avoids this by starting at the tops and walking down: a ring has no top,
  so the walk never enters one.
- **DuckDB, cycles.** There is no strong-components function, so the query
  builds every (entity, owner at any depth) pair. GLEIF's chains are short, so
  that is quick; a deeper graph would be another matter.
- **DuckDB, hidden groups.** Components are label propagation in a recursive
  CTE with `USING KEY`, one row per node.
- **NetworkX, exposure.** `multi_source_dijkstra_path_length` with
  `weight=None`, where every edge counts 1.
