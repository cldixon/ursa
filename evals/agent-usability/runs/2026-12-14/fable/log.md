# Run log

Ursa version: `ursa 0.16.0-dev (41ebbf142)`. Before the tasks I ran `ursa --help` and `ursa --version` (not counted below) and read all of `docs/`. I did not run `ursa --skill`; the docs were enough. In-memory sessions throughout except persist-db; each graph was defined in the same invocation as the query. All queries used `--format json`.

## count-nodes-edges

- Attempts (ursa invocations): 1 (describe(full => true, direction => 'both'), plus count(*) over k.nodes and k.edges as a cross-check)
- Errors hit: none
- Docs used (file and section): README.md "A first query"; sql.md "CREATE PROPERTY GRAPH" (g.nodes / g.edges); reference/functions.md "describe"
- Docs that misled or were missing: nothing
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## top-degree

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md "Run an algorithm" and "Direction"; reference/functions.md "degree"
- Docs that misled or were missing: nothing. The default direction 'out' would give a wrong answer here without any warning; the docs say so clearly, but it is the easiest mistake to make.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## string-ids-betweenness

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): reference/functions.md "betweenness"; sql.md "CREATE PROPERTY GRAPH" (keys may be strings)
- Docs that misled or were missing: nothing
- Where I got stuck: nowhere. Note: the graph has no vertex table, so a family with no marriage tie would not be a node; that does not change the top three.
- Confidence (low/medium/high): high

## graph-stats

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md list of statistics, "Direction"; reference/functions.md "triangle_count", "diameter", "avg_path_length", "density"
- Docs that misled or were missing: there is no whole-graph triangle total, and no doc sentence says "sum the per-node counts and divide by 3". I did that myself (135 / 3 = 45). `describe` does not report triangles, diameter or path length either, so this took four functions.
- Where I got stuck: nowhere, but the triangle total is a likely place for an agent to report 135.
- Confidence (low/medium/high): high

## pagerank-by-club

- Attempts (ursa invocations): 1 (two queries: default tol, and tol => 1e-12 to see how much the answer moves)
- Errors hit: none
- Docs used (file and section): get-started.mdx "Run an algorithm" (the join to karate.nodes is nearly this task); algorithms.md "Converged and exact answers"
- Docs that misled or were missing: the tol description is inconsistent. algorithms.md says pagerank stops when an iteration changes the scores by less than `tol` in total and that NetworkX's node count x tol rule is different; reference/functions.md says "Converged once an iteration changes the scores by less than node count x tol in total (L1), as NetworkX". One of the two is wrong. The difference shows up from the 7th decimal place here.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high (to about 1e-7; I reported the default-settings values)

## cross-club-ties

- Attempts (ursa invocations): 1 (plain SQL joins, plus a GRAPH_TABLE count as a cross-check; both gave 11)
- Errors hit: none
- Docs used (file and section): sql.md "Pattern matching" (the cross-club example); algorithms.md "Aggregate over neighbours" (read, not used)
- Docs that misled or were missing: nothing wrong. neighbors_agg looked like the intended tool, but a "share of neighbours with a different value from mine" is not one of its aggregations, so plain SQL over the edge view was simpler.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## weak-points

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md "Weak points"
- Docs that misled or were missing: nothing; this section is very good.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## brokers

- Attempts (ursa invocations): 1 (unweighted betweenness with articulation_points inside algorithms(), a 1/weight-weighted betweenness, and the articulation point list)
- Errors hit: none
- Docs used (file and section): algorithms.md "Several algorithms at once", "Weights", "Weak points"; reference/functions.md "betweenness"
- Docs that misled or were missing: the docs do not say which way a betweenness weight is read (as a distance/cost, I assumed, as in NetworkX). For a co-appearance count that matters: passing weight => weight would treat strong ties as long. A sentence in "Weights" would help.
- Where I got stuck: a judgment call only: unweighted gives Valjean, Myriel, Gavroche; weighted by 1/weight gives Valjean, Marius, Myriel. I reported unweighted, which articulation_points also supports, and put the other in the note.
- Confidence (low/medium/high): medium-high (top one certain; 2nd and 3rd depend on the measure)

## dense-core

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md "Weak points" (core_number)
- Docs that misled or were missing: nothing. Nodes with the maximum core number are exactly the main core, so no extra step was needed.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## common-friends-pgq

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): sql.md "Pattern matching" (undirected `-[e]-`, conditions inside a node)
- Docs that misled or were missing: nothing
- Where I got stuck: nowhere. I added DISTINCT as a guard; it was not needed.
- Confidence (low/medium/high): high

## weighted-path

- Attempts (ursa invocations): 1 (unweighted shortest_path, weighted shortest_path with weight => 1.0/weight, and distances as a cross-check)
- Errors hit: none
- Docs used (file and section): algorithms.md "shortest_path", "distances", "Weights"
- Docs that misled or were missing: nothing. shortest_path returns edge rows with a running cost, so the node list and the total have to be assembled by the reader (first src, then each dst; last cost). A vertices-list column would save a step. I wrote 1.0/weight on purpose because weight is an integer column; the docs do not say whether 1/weight would do integer division.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## max-flow

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md "max_flow and min_cut" (the doc example is this exact query)
- Docs that misled or were missing: nothing. The sentence "the flow is the number of paths from source to target that share no edge" maps the question to the function directly.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## duckpgq-port

- Attempts (ursa invocations): 3 (the file as written; the file without INSTALL and LOAD; `LOAD duckpgq` alone to see whether it also had to go)
- Errors hit:
  - `{"error":{"message":"INSTALL is not supported: Ursa has no extensions; Parquet, CSV, JSON and object storage are built in"}}`
  - `Error: LOAD is not supported: Ursa has no extensions; Parquet, CSV, JSON and object storage are built in`
- Docs used (file and section): sql.md "Coming from SQL/PGQ or DuckPGQ" and "Coming from DuckDB"; reference/functions.md "weakly_connected_component", "local_clustering_coefficient"
- Docs that misled or were missing: README says "DuckPGQ graph definitions and queries run as written", and sql.md's list of differences does not mention that INSTALL / LOAD are refused, although every DuckPGQ script starts with them. The error is clear, but it stops the script at line 1 (exit 1), so the claim "runs as written" fails on the first statement. The docs also do not mention the FROM-first `FROM GRAPH_TABLE (...)` form or the `Tie` / `Member` label case handling; both worked.
- Where I got stuck: nowhere; one edit fixed it. Not explained anywhere: the script uses CREATE TABLE AS, which works only because I ran in memory ("refused in a database session").
- Confidence (low/medium/high): high

## persist-db

- Attempts (ursa invocations): 3 (create views and graph in club.ursa; the count(*) check in a fresh process; `ursa club.ursa -f top_pagerank.sql`)
- Errors hit: none
- Docs used (file and section): get-started.mdx "Open a database", "Define a graph"; files.md "The database file"; sql.md "Coming from DuckDB" (CREATE TABLE AS is refused in a database, so use views)
- Docs that misled or were missing: nothing. Worth knowing: the views hold relative paths, so club.ursa works only when run from the directory with the CSV files (files.md says a relative path is relative to the current directory, but does not connect that to stored views). A `club.ursa.d/` directory appears next to the database; files.md says the index is written "next to the database" without naming it.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## export-parquet

- Attempts (ursa invocations): 1 (COPY, then a read-back of row count, distinct ids, sum of pagerank and the schema)
- Errors hit: none
- Docs used (file and section): files.md "Write a file with COPY"; algorithms.md "Several algorithms at once"
- Docs that misled or were missing: nothing. Louvain was run with its default seed, which the reference says is a fixed default, so the file is reproducible; it found 7 communities. The id column is written as Utf8View, which some older Parquet readers may not expect; not documented.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## messy-routes

- Attempts (ursa invocations): 2 (read the file with read_csv(delim => ';') to look at it; then the three queries)
- Errors hit: none
- Docs used (file and section): files.md "read_parquet, read_csv and read_json"; algorithms.md "distances", "shortest_path", "Weights"
- Docs that misled or were missing: nothing. The file turned out not to be messy beyond the semicolon (I also checked it with `cat -A` for stray spaces).
- Where I got stuck: nowhere. "Unreachable" is nodes of rt.nodes with no row in distances(rt, source => 'DEN'); the docs state that unreached nodes have no row, which made this an anti-join.
- Confidence (low/medium/high): high
