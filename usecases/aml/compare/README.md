# Comparisons

`compare.py` finds four patterns with Ursa, DuckDB, NetworkX and plain Python,
in the pattern of `benchmarks/compare/cell.py`: each cell (engine x question) is
its own process, with a time limit; imports are outside the clock; ingest and
the kernel are timed apart; a failure or an `unsupported` question is a row of
data, not a gap. Every answer must equal Ursa's exactly, match for match.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  duckdb==2.0.1 networkx==3.7 pyarrow numpy
/tmp/cmp/bin/python usecases/aml/compare/compare.py --out /tmp/aml-cmp \
  --python /tmp/cmp/bin/python
```

The Ursa SQL is cut from `queries/02`, `05`, `06` and `07`, before the part
that judges the answers, so what is compared is what the use case runs.

## Quirks

- **DuckPGQ** is only tried with `--duckpgq`. It could not be installed where
  this was written: `INSTALL duckpgq FROM community` on DuckDB 2.0.1 needs
  `community-extensions.duckdb.org`, which the network there does not reach
  (the error is in the sample's compare report). The script has DuckPGQ SQL for
  `cycles` only, and that SQL has never been run. Expect to fix it.
- **DuckDB** answers with joins, and a recursive query for the chains.
- **NetworkX** has no notion of time. `simple_cycles(length_bound=6)` lists
  every ring of accounts, and the script then checks the times of each ring's
  transfers. Almost all of them fail, which is where the time goes. It has
  nothing for the other three patterns: `unsupported`.
- **Python** is a set of plain loops over the definitions, written separately
  from the SQL to check it. It walks forward in time from each transfer, so it
  is also a fair picture of what a purpose-built search costs.
