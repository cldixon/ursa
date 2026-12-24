# Comparisons

`compare.py` puts every question to Ursa and to up to three others, and checks
each whole answer, in order, against Ursa's. Each cell is its own process with
a time limit.

- **DuckDB, plain SQL** (`duckdb/`): recursive queries and joins, no graph
  syntax. This is the correctness check. A difference fails the run.
- **NetworkX**: IC13, both versions of IC14 and the five best routes, computed
  a third way. A difference fails the run.
- **DuckPGQ** (`duckpgq/`): the same patterns in DuckDB's graph extension. Its
  cells never fail the run, because nobody has run these files on DuckPGQ yet.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  duckdb==2.0.1 networkx==3.7 pyarrow
/tmp/cmp/bin/python usecases/ldbc-snb/compare/compare.py --out /tmp/snb-cmp \
  --python /tmp/cmp/bin/python                          # the sample
/tmp/cmp/bin/python usecases/ldbc-snb/compare/compare.py --out /tmp/snb-cmp-mid \
  --python /tmp/cmp/bin/python --data ~/.cache/ursa-usecases/ldbc-snb/mid \
  --timeout 1800 --memory-limit 24GB
```

Only the sample has been run. NetworkX holds the graph in Python objects, so
expect to raise the time limit or lose its cells at scale factor 10.

## How the DuckDB answers were checked

The oracle was run next to LDBC's own SQL on the sample, with the same
parameters: IC1 to IC14 v1 from the DuckDB implementation in
`ldbc_snb_interactive_v1_impls`, and the twelve BI reads from LDBC's Umbra
implementation. All agreed, IC14 v1 after the fix described below. Ursa and the
oracle also agreed on 22 sets of random parameters. In those random sets IC3,
BI17 and BI20 never returned a row, so for them only the committed parameters
test a non-empty answer. These checks were done once by hand; their scripts
are not in the repository.

## Quirks

- **DuckPGQ could not be installed here.** `INSTALL duckpgq FROM community`
  on DuckDB 2.0.1 failed with:

  ```text
  IO Error: Failed to download extension "duckpgq" at URL "http://community-extensions.duckdb.org/v2.0.1/linux_amd64/duckpgq.duckdb_extension.gz"
  (ERROR Could not establish connection)
  ```

  The network this was written on does not allow that host. We do not know
  whether a build for DuckDB 2.0.1 exists.
- **DuckPGQ, no file for a question.** IC14 v1 needs every shortest path.
  IC14 v2, BI15, BI19, BI20 and the five best routes need weighted paths. We
  wrote no DuckPGQ form for these.
- **LDBC's DuckDB SQL for IC14 v1 does not work on DuckDB 2.0.1.** It reads
  lists from position 0, and DuckDB's start at 1, so it returned NULL paths
  with weight 0. Read from position 1, it agrees with Ursa.
- **Ties.** IC14 v2 and the five best routes can have several answers of equal
  cost, so costs are compared. Where NetworkX runs, each of Ursa's paths is
  also checked to be made of real edges that add up to its cost. On the sample
  three routes tie at the lowest cost, 116.
- **Times.** Ursa's time is a whole process, including its start. The others
  exclude Python's start and imports but include reading the files. On a
  sample this small the times say nothing about either engine at size.
