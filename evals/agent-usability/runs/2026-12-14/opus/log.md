# Run log

Onboarding (not counted against any task): 3 ursa runs, `ursa --version`, `ursa --help`, `ursa --skill`.
`ursa --skill` (the built-in agent guide) was by far the most useful resource; I read it in full first and
then only dipped into `docs/reference/functions.md` for parameter tables. I hit no surprises in most tasks
because the skill guide covers direction, weights, traversals, GRAPH_TABLE and the .ursa file.

## count-nodes-edges

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): `ursa --skill` "Define a graph from files" and the worked example `describe(karate, direction => 'both', full => true)`; docs/reference/functions.md "describe".
- Docs that misled or were missing: nothing misleading. I also checked for duplicate/self-loop rows with plain SQL, since `describe` counts rows as edges.
- Where I got stuck: nowhere.
- Confidence (low/medium/high): high

## top-degree

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): `ursa --skill` "Calling a graph function" (direction => 'both' for an edge list stored once); functions.md "degree".
- Docs that misled or were missing: none.
- Where I got stuck: nowhere. (Ties after rank 5: 3 and 31 both have 6, not needed.)
- Confidence (low/medium/high): high

## string-ids-betweenness

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): `ursa --skill` "Worked examples" (betweenness); functions.md "betweenness". String ids "just worked" as the skill says (source/destination both strings).
- Docs that misled or were missing: none.
- Where I got stuck: nowhere.
- Confidence (low/medium/high): high

## graph-stats

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): functions.md "Statistics" (diameter, avg_path_length, density), "triangle_count".
- Docs that misled or were missing: there is no graph-level triangle statistic; I had to know to compute `sum(triangle_count)/3`. A `triangles` or `transitivity` statistic (or a line in the triangle_count doc saying "total = sum/3") would help. Also `sum(UInt64)/3` came back in JSON as `45.0000` (a decimal), slightly surprising.
- Where I got stuck: nowhere.
- Confidence (low/medium/high): high

## pagerank-by-club

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): `ursa --skill` "Define a graph from files" (VERTEX TABLES with REFERENCES) and "Calling a graph function"; functions.md "pagerank".
- Docs that misled or were missing: the `tol` description contradicts itself across pages. functions.md pagerank says "Converged once an iteration changes the scores by less than node count × tol in total (L1), as NetworkX", while algorithms.md "Converged and exact answers" and the skill say the stop is total L1 change under `tol`, NOT NetworkX's node count × tol. Did not affect this answer (no non-convergence notice), but an agent comparing against NetworkX would be confused.
- Where I got stuck: nowhere.
- Confidence (low/medium/high): high

## cross-club-ties

- Attempts (ursa invocations): 2 (one with GRAPH_TABLE, one plain-SQL cross-check that also showed the exactly-half cases)
- Errors hit: none
- Docs used (file and section): `ursa --skill` "Pattern matching: GRAPH_TABLE" (`-[e]-` matches each edge both ways; edges are directed so `->` counts each friendship once).
- Docs that misled or were missing: none. `neighbors_agg` could also have been used, but GRAPH_TABLE was more direct.
- Where I got stuck: only the interpretation of "more than half" (strict); 9 and 30 are exactly half, noted in answers.json.
- Confidence (low/medium/high): high

## weak-points

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md "Weak points"; skill "Weak points" bullet.
- Docs that misled or were missing: none; output columns (pieces, stranded, edge) were well explained.
- Where I got stuck: nowhere.
- Confidence (low/medium/high): high

## brokers

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): skill "Several algorithms: algorithms()" (betweenness, degree and articulation_points in one call; struct-like outputs come back prefixed `a_articulation_point` etc.); functions.md "betweenness".
- Docs that misled or were missing: none. Noticed `describe(les, direction => 'both')` returns n_components = NULL unless `full => true`; documented in functions.md but easy to trip on.
- Where I got stuck: choosing a measure was a judgment call; betweenness is the standard "broker" measure. Unweighted, since weight here is co-appearance strength, not distance.
- Confidence (low/medium/high): high (for the ranking under betweenness); the explanation's "57%" is my own normalisation, 1624.47 / C(76,2).

## dense-core

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): functions.md "core_number"; skill "Weak points" bullet.
- Docs that misled or were missing: none.
- Where I got stuck: nowhere. Confirmed lesmis_edges has no duplicate pairs.
- Confidence (low/medium/high): high

## common-friends-pgq

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): skill "Pattern matching: GRAPH_TABLE" (undirected `-[e]-`, binding nodes with WHERE); docs/sql.md "Pattern matching".
- Docs that misled or were missing: none. It worked first try on a graph without VERTEX TABLES (`a.id` usable).
- Where I got stuck: nowhere. Used DISTINCT defensively.
- Confidence (low/medium/high): high

## weighted-path

- Attempts (ursa invocations): 2 (shortest_path unweighted and weighted; then a cross-check with distances() and a duplicate-edge check)
- Errors hit: none
- Docs used (file and section): skill "Traversals" (shortest_path, distances, weight => expression); algorithms.md "shortest_path", "distances".
- Docs that misled or were missing: `shortest_path` output gives edges with cumulative `cost`; I had to assemble the node list from src/dst myself. A `vertices` list column or a "path as nodes" example would help.
- Where I got stuck: nowhere. `weight => 1.0 / weight` worked as an expression.
- Confidence (low/medium/high): high

## max-flow

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): skill "Traversals" (max_flow: capacity defaults to 1, which "counts the paths with no edge in common"); algorithms.md "max_flow and min_cut".
- Docs that misled or were missing: none; the doc literally states this use-case.
- Where I got stuck: nowhere. min_cut returned 10 edges, consistent.
- Confidence (low/medium/high): high

## duckpgq-port

- Attempts (ursa invocations): 4 (original file; probe that LOAD alone is also refused; edited file; edited file plus vertices(p) check)
- Errors hit:
  - `Error: INSTALL is not supported: Ursa has no extensions; Parquet, CSV, JSON and object storage are built in`
  - `Error: LOAD is not supported: Ursa has no extensions; Parquet, CSV, JSON and object storage are built in`
- Docs used (file and section): skill "Coming from SQL/PGQ or DuckPGQ"; docs/sql.md "Coming from DuckDB" (CREATE TABLE AS works in memory) and "Coming from SQL/PGQ or DuckPGQ".
- Docs that misled or were missing: the docs say DuckPGQ queries "run as written", but a real DuckPGQ script starts with INSTALL/LOAD, which are hard errors, and since the first error stops a run, nothing runs. Suggest making `INSTALL duckpgq`/`LOAD duckpgq` a no-op with a notice (or documenting "remove INSTALL/LOAD" prominently).
- Where I got stuck: nowhere after removing the two lines.
- Confidence (low/medium/high): high

## persist-db

- Attempts (ursa invocations): 3 (create, count(*) in a fresh process, -f top_pagerank.sql in a fresh process)
- Errors hit: none
- Docs used (file and section): skill "The .ursa database file"; docs/files.md "The database file".
- Docs that misled or were missing: none. Note it creates a sidecar `club.ursa.d/` directory (indexes, lock) next to club.ursa; worth mentioning in the docs so users copy both.
- Where I got stuck: nowhere. Graph named `club` with a vertex table, so `club.nodes` has all 34 members.
- Confidence (low/medium/high): high

## export-parquet

- Attempts (ursa invocations): 2 (COPY; read-back check of rows, schema and pagerank sum)
- Errors hit: none
- Docs used (file and section): docs/files.md "Write a file with COPY"; skill "Several algorithms: algorithms()".
- Docs that misled or were missing: none. COPY printed a `count` table to stdout, fine.
- Where I got stuck: nowhere. Louvain run with `seed => 1` for reproducibility; community ids depend on the seed.
- Confidence (low/medium/high): high

## messy-routes

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): docs/files.md "read_parquet, read_csv and read_json" (`delim`); skill "Traversals" (distances for reachability, shortest_path with weight).
- Docs that misled or were missing: none.
- Where I got stuck: nowhere. Reachability as "nodes not in distances(air, source => 'DEN')".
- Confidence (low/medium/high): high
