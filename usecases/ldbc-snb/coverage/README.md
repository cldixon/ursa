# Coverage: which LDBC SNB reads Ursa runs

Measured on the committed sample, which is LDBC's own synthetic test data (222
persons, 8,142 messages), and at scale factor 1 (10,295 persons, 2,860,664
messages). `gaps.toml` and the scale factor 1 figures are from `ursa 0.17.0-dev
(579b96504)`; the figures in the two tables are from the sample, with
`e00425e16`.

"Runs" is strict here. The query in [`../queries`](../queries) returns, in
order, the same rows as a plain-SQL version run in DuckDB, and that version
was itself checked against LDBC's reference SQL. IC14 v2 is the exception to
both halves: LDBC lets it return any one of several equally cheap paths, so
its cost is what is compared, and we did not find reference SQL we could run,
so it is checked against our own SQL and NetworkX.

- **Yes**: the first form we wrote, close to how the query reads in LDBC's
  specification, runs and is right.
- **Rewritten**: the first form fails or runs out of memory. The committed
  query gets the right answer by splitting the pattern or moving a
  condition out of it. The first form is in [`natural/`](natural).
- **Function only**: SQL/PGQ in Ursa cannot say it. The committed query calls
  a graph algorithm as a table function instead.

Of the fourteen interactive reads, counting IC14 in its first version, six
are "yes" and eight "rewritten". IC14's second version is "function only". Of
the twelve BI reads chosen, seven are "yes", two "rewritten" and three
"function only".

## Interactive complex reads

| Read | Runs | What stands in the way of the first form | Error, or what happened |
|---|---|---|---|
| IC1 friends by name | Yes | | |
| IC2 recent messages by friends | Yes | | |
| IC3 friends in two countries | Rewritten | A searched path followed by more patterns: node tables are joined before edges (gap 2) | Killed at 14.2 GB after 7.7 s |
| IC4 new topics | Rewritten | A chain that starts at a bound key: the same join order (gap 1) | Right answer, but 2.0 s and 2.9 GB. The committed form takes 0.02 GB |
| IC5 new groups | Yes | | |
| IC6 tags together | Rewritten | Gap 2 | Killed at 14.2 GB after 12.9 s |
| IC7 recent likers | Rewritten | A subquery in the pattern on a table named only there (URSA-34, item 2); then `NOT IN` as a SELECT value (URSA-179) | `a subquery inside the pattern reads table 'params', which the statement does not name outside the GRAPH_TABLE` |
| IC8 recent replies | Rewritten | URSA-34, item 2 | The same error as IC7 |
| IC9 recent messages by circle | Yes | | |
| IC10 friend recommendation | Yes | | |
| IC11 job referral | Yes | | |
| IC12 expert search | Rewritten | Gap 1. A path over `has_type` or `subclass_of` in one quantified edge is also missing (GitHub 412) | Killed at 14.2 GB after 4.1 s |
| IC13 shortest path | Rewritten | URSA-34, item 2, on a searched path. Naming `params` outside is the whole rewrite | `table 'datafusion.public.params' not found; did you mean 'params'?` |
| IC14 v1 trusted paths | Rewritten | The same as IC13. The weight of each path also needs its vertices unnested and joined back, for want of URSA-34, items 3 and 4 | The same error as IC13 |
| IC14 v2 cheapest path | Function only | None since 0.20: `ANY CHEAPEST (a)-[k COST k.weight]->*(b)` is matched in the pattern. The query file still calls the function | |

## Business intelligence reads

Chosen because each has a graph pattern or a path at its centre.

| Read | Runs | What stands in the way of the first form | Error, or what happened |
|---|---|---|---|
| BI3 topics in a country | Yes | | |
| BI5 active posters | Yes | | |
| BI7 related topics | Yes | | |
| BI9 thread starters | Yes | | |
| BI10 experts | Rewritten | Gap 2 | Killed at 13.8 GB after 28.3 s |
| BI11 friend triangles | Yes | | |
| BI14 international dialogue | Yes | | |
| BI15 paths through forums | Function only | No cheapest path in a pattern | As IC14 v2 |
| BI17 information spread | Rewritten | Gap 2 | Finished in 9.1 s with 9.7 GB; its answer was not checked. The committed form takes 0.06 GB |
| BI18 friends to suggest | Yes | | |
| BI19 path between cities | Function only | No cheapest path in a pattern | As IC14 v2 |
| BI20 recruitment | Function only | No cheapest path in a pattern | As IC14 v2 |

A "yes" means the first form gave the right answer on this sample. The
committed queries for seven of the thirteen (IC2, IC5, IC9, IC10, IC11, BI3 and
BI9) are nevertheless changed from it, to use less time or memory on larger
data. Their first forms are not committed.

BI1, 2, 4, 6, 8, 12, 13 and 16 were not tried, so nothing is claimed about
them.

The memory figures for first forms are from one run without a memory limit on
a machine with 4 CPUs and 16.87 GB, shared with other jobs. "Killed" means the
operating system stopped the process for lack of memory. Run them only under a
limit, for example `ulimit -d 5000000` in the shell. Under that limit the first
forms of IC3, IC4, IC6, IC12, BI10 and BI17 all stop with `memory allocation
of ... bytes failed`.

## The gaps

[`gaps.toml`](gaps.toml) has the smallest SQL for each, and `check.py` runs
them all and says which still behave as recorded.

| # | Gap | Kind | Issue | Reads it touches |
|---:|---|---|---|---|
| 1 | A chain that starts at a bound key joins the node tables with each other before the edges | planning | related to URSA-79 | IC2, IC3, IC4, IC6, IC12, BI10 |
| 2 | So does a searched path followed by a second path pattern | planning | related to URSA-79 | IC3, IC6, BI10, BI17 |
| 3 | A view over a `GRAPH_TABLE` is unavailable once the database is opened again | bug | none found | BI15 |
| 4 | A path variable or selector on a path of several edges | missing | URSA-34, item 1 | IC1, IC3, IC5, IC6, IC9, IC10, IC11, BI10 |
| 5 | A subquery inside the pattern reads only tables also named outside it | missing | URSA-34, item 2 | IC7, IC8 |
| 6 | The same on a searched path gives a misleading error | bug | URSA-34, item 2 | IC13, IC14 |
| 7 | A `GRAPH_TABLE` cannot refer to a table beside it | missing | URSA-141; URSA-34, item 2 | every read with a parameter |
| 8 | An aggregate over the edges of a path | missing | URSA-34, item 3 | IC14 |
| 9 | One row per step of a path | missing | URSA-34, item 4 | IC14 v1 |
| 10 | A cheapest path in the pattern | missing | URSA-34, out of scope there | IC14 v2, BI15, BI19, BI20 |
| 11 | A quantified edge over two edge labels | missing | GitHub 412 | IC12 |
| 12 | `IN` or `EXISTS` as a value in the SELECT list | missing | URSA-179 | IC7 |
| 13 | A join of joins waits for ever when some partitions of its small side are empty | bug | none found | BI10 |
| 14 | `IN (SELECT ...)` on the start of a pattern joins node tables first; `= (SELECT ...)` does not | planning | related to URSA-79 | IC4, IC6, IC7, IC12, BI10 |

**Closed since.** On `ursa 0.17.0-dev (3337baceb)`, which has the fixes of 24
and 25 December 2026, eight of the fourteen no longer behave as recorded and
are out of `gaps.toml`, which now holds the other six. Gaps 3, 5, 6 and 12 run.
Gap 13 is fixed: its plain SQL answered five times out of five, and BI10
answered and matched DuckDB on all three lines of LDBC's parameters that hung
(3, 10 and 14) at scale factor 1. For gaps 1, 2 and 14 the plan no longer has
a cross join; the times and memory in this file were not measured again, and
the committed queries still carry their rewrites.

A read can touch a gap and still be a "yes" above: its first form was already
written around the gap (gap 4), or the gap costs little at this size (IC2).

## What scale factor 1 showed

Every process had 4.5 GB. Times are rough, from a shared machine.

**Queries that passed on the sample and failed here.** The forms are in
[`sample-only/`](sample-only); [`../queries`](../queries) has what replaced them.

| Read | Passed form at scale factor 1 | Committed form now |
|---|---|---|
| IC3 | 47 to 52 s, 1.8 s before the graph's index is stored (below) | 1.4 s, 0.5 GB |
| IC4 | Out of memory | 0.8 s, 0.3 GB |
| IC12 | Out of memory | 1.6 s, 0.5 GB |
| BI10 | Out of memory | 1.3 s, 0.4 GB, when it does not hang (below) |
| BI17 | Out of memory | 6.0 s, 0.7 GB |

IC4, IC12, BI10 and BI17 each had a pattern that visits messages and tags, and
gap 1 or 2 pairs whole node tables. IC3 kept a one-row table of dates and
countries outside the pattern, so 1.3 million rows met it in a nested loop.

**One word decides (gap 14).** The first forms of IC4, IC6, IC12 and BI10 run
out of memory. With `= (SELECT ...)` in place of `IN (SELECT ...)` on the start
person they run, with the right answers: see [`scalar-form/`](scalar-form).

| Read | First form, `IN` | First form, `=` | Committed form |
|---|---|---|---|
| IC4 | Out of memory | 0.3 s | 0.8 s |
| IC6 | Out of memory | 0.5 s | 1.2 s |
| IC7, start in the pattern | Out of memory | 0.4 s | 8 to 10 s |
| IC12 | Out of memory | 0.4 s | 2.0 s |
| BI10 | Out of memory | 12.5 s | 1.3 s |
| IC3 | Out of memory | Out of memory | 1.4 s |

IC7's committed form joins `params` outside the pattern. The pattern then makes
1.87 million rows, with their text, of which the join keeps 60.

**A deadlock (gap 13).** BI10 with LDBC's parameter lines 3, 10 and 14 never
finishes. On line 3 it hung in 5 of 6 runs and answered in 2.5 s once. The plan
is the same as for line 1, which always answered. It never hung with
`SET datafusion.optimizer.enable_join_dynamic_filter_pushdown = false`, nor with
one or two partitions.

**A stored index can slow a query.** Once Ursa has stored the graph's index, the
same query is planned with other joins: most build one whole side in memory
instead of splitting both. Over the 29 queries most got a little faster. IC7 went
from 2.6 s to 8.7 s, and the old form of IC3 from 1.8 s to 47 s.

## Ursa, DuckPGQ and plain SQL

Every form that ran gave the same answer in all engines, on the sample and at
scale factor 1. Times are in
[`../reports`](../reports/2026-12-25-cloud-4cpu-16gb-mid-0.17.0-dev-compare.md).

| Read | Ursa | DuckPGQ | DuckDB, plain SQL |
|---|---|---|---|
| IC1, 2, 5, 9, 10, 11 | Pattern | Pattern | Yes |
| IC3, 4, 6, 7, 8, 12, 13 | Pattern, rewritten | Pattern | Yes |
| IC14 v1 | Pattern, rewritten | No: `ALL SHORTEST has not been implemented yet` | Yes, recursive |
| IC14 v2 | Function | No cheapest path | Yes, recursive |
| BI5, 7, 14, 18 | Pattern | Pattern | Yes |
| BI11 | Pattern | Pattern; the first form runs out of memory at scale factor 1 | Yes |
| BI3, 9 | Pattern | Pattern, threads in plain SQL | Yes, recursive |
| BI10 | Pattern, rewritten; can hang | Pattern | Yes, recursive |
| BI17 | Pattern, rewritten | Pattern, threads in plain SQL | Yes, recursive |
| BI15, 19, 20 | Function | No cheapest path | Yes, recursive |

DuckPGQ's queries started from Ursa's rewritten ones, so its column does not say
which of its first forms would have run.

## Check it again

```bash
python3 usecases/ldbc-snb/coverage/check.py
```
