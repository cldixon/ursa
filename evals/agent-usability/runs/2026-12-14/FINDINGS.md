# Agent usability test: findings, 14 December 2026

Area: Product & Design (the docs findings also touch Core).

## What we ran

Four sub-agents each got a fresh workspace with the 16 cases in `cases.toml`. Each had
`ursa` 0.16.0-dev (`41ebbf142`, main after the Python library was removed) on its PATH, the
data files, and a Markdown copy of the public docs (the `site/` docs pages and the README).
The sandbox could not reach ursagraph.dev. The agents were told not to read Ursa's source or
use other graph libraries. Their logs show none of them did. The models were Haiku 5.5,
Sonnet 5.5, Opus 5.5 and Fable 5.2. Each agent's answers, log and scorecard are in this
directory.

## Results

| Model | Cases passed | `ursa` runs on tasks | Time |
|---|---|---|---|
| Haiku 5.5 | 16 / 16 | about 28 | 2.9 min |
| Sonnet 5.5 | 16 / 16 | 20 | 1.4 min |
| Opus 5.5 | 16 / 16 | 25 | 2.9 min |
| Fable 5.2 | 16 / 16 | 22 | 1.9 min |

Every model got every case right, and almost every query worked the first time. That is
good news for the docs and for `ursa --skill`. It also means this test set is **too easy to
tell models apart**. See "Next round" below.

## What worked

- **`ursa --skill`.** Opus and Sonnet both called it the most useful single document. Opus
  said it was "far more useful than the web docs".
- **Functions that match the question.** `max_flow`, `articulation_points` and `bridges`,
  `core_number`, `algorithms()`, and `read_csv(delim => ';')` were all found and used
  correctly from the docs.
- **The DuckPGQ port.** After the `INSTALL` and `LOAD` lines were deleted, DuckPGQ's
  function names, vertex tables and `GRAPH_TABLE` path query ran unchanged.
- **Error messages.** The few errors the agents hit named the fix.

## Friction, most important first

1. **The default direction gives wrong answers without any warning.** Haiku's first
   `density`, `diameter` and `avg_path_length` on the karate club came back as 0.0695, 3 and
   1.27; the undirected answers are 0.139, 5 and 2.41. Nothing on stderr said so. The Direction
   section of `algorithms.md` lists the algorithms that read the graph as undirected, but never
   says that the statistics follow `'out'`. Haiku caught the error only because it already knew
   the karate club's values (see "Caveats"). All four agents named direction as the main trap.
2. **The README says DuckPGQ scripts "run as written", but `INSTALL duckpgq` and `LOAD duckpgq`
   are refused.** Every real DuckPGQ script starts with those two lines, and the first error
   stops the run, so nothing in the script runs. Deleting them was the only change needed. All
   four agents flagged this.
3. **The two docs pages disagree about PageRank's `tol`.** `reference/functions.md` says the
   stop is "node count × tol in total (L1), as NetworkX". `algorithms.md` and the skill say it
   is an L1 change under `tol`, *unlike* NetworkX. Opus and Fable both caught this. The
   reference page is the odd one out, so it is probably the one that is wrong.
4. **There is no whole-graph triangle count.** Agents have to know to compute
   `sum(triangle_count) / 3`, and that returns a `Decimal128` (`45.0000`). Fable noted that an
   agent could easily report 135.
5. **`shortest_path` returns edges, not a route.** To get the stops in order and the total cost,
   agents rebuilt the route from `src`, `dst` and the last row's `cost`. Two agents asked for a
   node-list column.
6. **Weights are read as distances, and the docs don't say so for betweenness.** On tie-strength
   data (Les Misérables' co-appearances) the right form is `weight => 1.0 / weight`, and
   `1 / weight` on an integer column is integer division. The agents worked this out, but the
   docs don't warn about it.
7. **Smaller gaps.** The `club.ursa.d/` folder beside a database file is never mentioned. Views
   in a database store relative paths. `describe()` returns `n_components` as NULL without
   `full => true`. `SELECT * FROM ursa_functions()` in table mode printed about 111 KB to Haiku.
   `COPY` prints a row count, and that isn't documented.

## Caveats

- **Famous datasets leak answers.** The karate club, Les Misérables and the Florentine families
  are in every model's training data. Haiku said outright that it caught its direction mistake
  by comparing against "the expected undirected values" it remembered. The scores overstate what
  an agent would manage on a user's own data.
- **The docs were handed over locally.** An agent in the wild has to find ursagraph.dev, or
  `ursa --skill` from the README. It reads rendered pages, not one folder of Markdown.
- **One run per model,** on main, not on the released 0.15.3 that `install.sh` gives users.

## Next round

Add cases that can tell the models apart, and keep these 16 as a regression floor:

- Unfamiliar data: a generated graph with string ids, so there is no answer to remember.
- A larger graph (around 1M edges, for example a slice of Bluesky), where a slow or naive query
  hurts.
- Directed questions that need `'in'` or `'out'`, not only `'both'`.
- Recovering from a wrong first attempt: a file with dirty keys, NULL endpoints and duplicates.
- Questions Ursa cannot answer today, to see whether the agent says so or invents a workaround.
- `prepare.py --docs live` and the released binary, with no docs folder given.

## Proposed Linear issues

Not created yet. They wait for CL's OK.

1. **Warn when a directed default is applied to an edge list stored once** (Core). Print a notice
   for algorithms and statistics that take `direction` when no direction is given, or at least
   for `density`, `diameter` and `avg_path_length`. In the docs, list the statistics in the
   Direction section.
2. **Accept `INSTALL duckpgq` and `LOAD duckpgq` with a notice** (Core, and Product & Design for
   the docs). Turn them into no-ops instead of errors. Until then, say in "Coming from DuckPGQ"
   that the lines must be deleted.
3. **Fix PageRank's `tol` text in the function reference** (Product & Design). Make
   `reference/functions.md` agree with `algorithms.md` and the skill. Add a docs test so the
   parameter text can't drift again.
4. **Add a whole-graph triangle count, or transitivity** (Algorithms). Add it to `describe()` or
   as a statistic, and return an integer, not a `Decimal128`.
5. **Return the route from `shortest_path`** (Algorithms or Core). Add a `nodes` list and
   `total_cost`, or an option that returns one row per path.
6. **Agent docs pass** (Product & Design). Point to `ursa --skill` near the top of the README and
   the docs home. Say that weights are distances for betweenness and paths, with a `1.0 / weight`
   example. Mention the `.ursa.d` folder and relative paths. Show a narrow `ursa_functions()`
   query.
7. **Agent usability test, round 2** (Product & Design). Add the cases under "Next round", and
   run the test against each release.
