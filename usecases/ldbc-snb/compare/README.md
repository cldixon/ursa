# Comparisons

`compare.py` puts every question to Ursa and to up to three others, and checks
each whole answer, in order, against Ursa's. Each cell is its own process with
a time limit, and runs three times on each of two clocks (`--runs`):

- **From files**: a new session that has only the Parquet files, to the answer.
- **Loaded**: the tables in memory or in a database file, and the second run of
  the query in one session. Ursa's result cache is off (this needs 0.18).

- **DuckDB, plain SQL** (`duckdb/`): recursive queries and joins, no graph
  syntax. This is the correctness check. A difference fails the run.
- **NetworkX**: IC13, both versions of IC14 and the five best routes, computed
  a third way. A difference fails the run.
- **DuckPGQ** (`duckpgq/`): the same patterns in DuckDB's graph extension. Its
  cells never fail the run, so that a new version of the extension, or a machine
  that cannot download it, does not either.

`validate.py` is a separate check: IC1 to IC14 against the expected answers LDBC
publishes for its Interactive data set.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  duckdb==2.0.1 networkx==3.7 pyarrow
/tmp/cmp/bin/python usecases/ldbc-snb/compare/compare.py --out /tmp/snb-cmp \
  --python /tmp/cmp/bin/python                          # the sample
/tmp/cmp/bin/python usecases/ldbc-snb/compare/compare.py --out /tmp/snb-cmp-sf1 \
  --python /tmp/cmp/bin/python --data ~/.cache/ursa-usecases/ldbc-snb/sf1 \
  --memory-limit 3GB                                    # scale factor 1

python3 usecases/ldbc-snb/fetch.py --sizes interactive-sf1
python3 usecases/ldbc-snb/prep.py --size interactive
/tmp/cmp/bin/python usecases/ldbc-snb/compare/validate.py --out /tmp/snb-validate \
  --rounds 60 --memory-limit 3GB
```

The sample and scale factor 1 have been run, and every answer agreed. Scale
factor 10 has not. NetworkX holds the graph in Python objects, so expect to raise
the time limit or lose its cells there.

## How the DuckDB answers were checked

The oracle was run next to LDBC's own SQL on the sample, with the same
parameters: IC1 to IC14 v1 from the DuckDB implementation in
`ldbc_snb_interactive_v1_impls`, and the twelve BI reads from LDBC's Umbra
implementation. All agreed, IC14 v1 after the fix described below. Ursa and the
oracle also agreed on 22 sets of random parameters. In those random sets IC3,
BI17 and BI20 never returned a row, so for them only the committed parameters
test a non-empty answer. These checks were done once by hand; their scripts
are not in the repository.

At scale factor 1, `validate.py` compared the oracle with LDBC's answers in 60
rounds of IC1 to IC14 and Ursa in 5 of them. All agreed. LDBC publishes no
answers for the BI queries that we found, so those rest on the oracle. By hand,
Ursa and the oracle were also compared on 15 lines of LDBC's BI parameters:
no answer differed, and 3 of the 195 runs hung (BI10, see
[`../coverage/README.md`](../coverage/README.md)).

## Quirks

- **DuckPGQ installs on DuckDB 2.0.1** from the community repository (build
  `7e300af593`). Its syntax is off until `SET active_grammar_extensions =
  ['duckpgq']`.
- **DuckPGQ, long threads.** Finding the first post of every message
  (`ANY SHORTEST (m)-[reply_of]->*(root)`) pairs every message with every post
  and searches once for each pair. At scale factor 1 that ran out of memory or
  time, so BI3, BI9 and BI17 use a recursive query for that step. BI11's pattern
  ran out of memory with the country tested outside it, and is fast with the
  people of the country chosen first. The forms that failed are in
  [`../coverage/duckpgq-natural`](../coverage/duckpgq-natural).
- **DuckPGQ, no file for a question.** IC14 v1 needs every shortest path: DuckPGQ
  says `ALL SHORTEST has not been implemented yet`. IC14 v2, BI15, BI19, BI20 and
  the five best routes need a cheapest path, which its patterns do not have.
- **DuckPGQ accepts two things Ursa does not**: a searched path followed by more
  edges in one pattern, and a subquery inside the pattern on a table that is
  named only there. It needs a label on every mention of a node, where Ursa
  takes `(a)` the second time.
- **LDBC's DuckDB SQL for IC14 v1 does not work on DuckDB 2.0.1.** It reads
  lists from position 0, and DuckDB's start at 1, so it returned NULL paths
  with weight 0. Read from position 1, it agrees with Ursa.
- **Ties.** IC14 v2 and the five best routes can have several answers of equal
  cost, so costs are compared. Where NetworkX runs, each of Ursa's paths is
  also checked to be made of real edges that add up to its cost. On the sample
  three routes tie at the lowest cost, 116.
- **Times.** From files, Ursa and DuckDB read the Parquet files where they are.
  DuckPGQ refuses a graph over views, so it loads every table first, and that is
  most of its time. Reports up to 25 December 2026 put Ursa's whole process next
  to the others' query alone, so their columns are not a like-for-like race.
