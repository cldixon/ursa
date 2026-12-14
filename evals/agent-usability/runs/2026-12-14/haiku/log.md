# Run log

Docs read before starting: docs/README.md, docs/get-started.mdx, docs/index.mdx, docs/algorithms.md, docs/sql.md. I did not read docs/files.md or docs/reference/functions.md. For function parameters I used `SELECT * FROM ursa_functions()` (with `--format json`) and `ursa --help`.

## count-nodes-edges

- Attempts (ursa invocations): 3. One query for the counts, plus two exploratory `ursa_functions()` listings. The first listing printed about 111 KB of wide table, so I re-ran it with `--format csv` and selected only the name, family and duckpgq columns.
- Errors hit: none.
- Docs used (file and section): get-started.mdx, "A first query" (views and `CREATE PROPERTY GRAPH`); algorithms.md, "Run an algorithm".
- Docs that misled or were missing: nothing misled. Ursa's `ursa_functions()` is easy to find from algorithms.md, but its output is very wide, so the doc could suggest a narrow column selection.
- Where I got stuck: nowhere. Counting nodes needed care: the node count comes from the edge endpoints, since the edge file has no node list.
- Confidence (low/medium/high): high

## top-degree

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md, "Run an algorithm" and "Direction". The degree example uses the default direction, which I did not want for an undirected count, so I took `direction => 'both'` from the Direction section.
- Docs that misled or were missing: the Direction table says `'out'` is the default but does not say what `degree` gives with it. With the default, the top node would be different on a directed reading. The doc could say what the default direction gives when each friendship is stored once, which is the case this question describes.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## string-ids-betweenness

- Attempts (ursa invocations): 2. One betweenness query, then one `ursa_functions()` lookup to check its parameters.
- Errors hit: none
- Docs used (file and section): algorithms.md, "Centrality" list and "Direction"; the parameter list came from `ursa_functions()`.
- Docs that misled or were missing: betweenness has no worked example in algorithms.md, so I had to read its signature from `ursa_functions()`. The `'out'` default matters here and the doc does not say which way betweenness follows edges by default. Results match the known Florentine values (Medici 47.5, Guadagni 23.17, Albizzi 19.33).
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## graph-stats

- Attempts (ursa invocations): 3. (1) First run of triangles, density, diameter and avg_path_length with defaults. (2) `ursa_functions()` lookup of the parameters. (3) Re-run of density, diameter and avg_path_length with `direction => 'both'`, plus the triangle total.
- Errors hit: none, but the first run gave silently wrong numbers for an undirected question: density 0.0695157..., avg_path_length 1.2735849056603774, diameter 3. No error or notice was printed. The correct undirected values are density 0.13903743315508021, avg_path_length 2.408199643493761 and diameter 5.
- Docs used (file and section): algorithms.md, "Direction" and the "Statistics" bullet in "What there is".
- Docs that misled or were missing: The Direction section says some algorithms "read the graph as undirected" and lists triangle_count, clustering_coefficient, louvain, label_propagation, articulation_points, bridges and core_number. It does not list density, avg_path_length or diameter, so with the default `'out'` they follow directed edges. Nothing warns about this. The doc should say which statistics default to `'out'` and that they need `direction => 'both'` for an undirected graph. The triangle total needed a cast, since `sum(triangle_count) / 3` returned a Decimal128, so I used `::BIGINT`.
- Where I got stuck: the directed-versus-undirected defaults above. I found them only by checking against the expected undirected values.
- Confidence (low/medium/high): high

## pagerank-by-club

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md, "Run an algorithm" and "Direction"; get-started.mdx, "Run an algorithm" (joining the node table on `id`); sql.md, "CREATE PROPERTY GRAPH" (the `karate.nodes` table).
- Docs that misled or were missing: nothing. Note that the join on `karate.nodes` worked as the get-started guide says.
- Where I got stuck: nowhere. I passed `direction => 'both'` because the question asks for undirected PageRank.
- Confidence (low/medium/high): high

## cross-club-ties

- Attempts (ursa invocations): 2
- Errors hit:
  ```text
  Error: No field named m.club. Did you mean 'n.club'?
   --> <command>:1:461
  ```
  The error was my own mistake: I referenced a column alias that was not in scope inside a CTE. The message was clear and named the valid fields.
- Docs used (file and section): sql.md, "Pattern matching" (the `GRAPH_TABLE` syntax and `COLUMNS`), and the "MATCH (a)-[]->(b)" examples.
- Docs that misled or were missing: nothing misled. I could not tell from the docs whether `-[e]-` returns each undirected edge in both orientations. The result had 156 rows for 78 edges, so it does, and the doc could say so, because counting neighbours depends on it.
- Where I got stuck: the bad CTE above. The fix was to alias the columns from the pattern directly in `COLUMNS`.
- Confidence (low/medium/high): high

## weak-points

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md, "Weak points" (`articulation_points` and `bridges`, with their output columns).
- Docs that misled or were missing: nothing. The output columns (`pieces`, `stranded`, `src`, `dst`, `edge`) are documented.
- Where I got stuck: nowhere. I used a graph with a bare edge table and no vertex table, which the docs allow.
- Confidence (low/medium/high): high

## brokers

- Attempts (ursa invocations): 1. One invocation ran both the unweighted and the weighted betweenness queries.
- Errors hit: none
- Docs used (file and section): algorithms.md, "Centrality" and "Weights"; the `weight => 1.0 / weight` expression came from the Weights section ("the weight can be any expression over the edge columns").
- Docs that misled or were missing: the doc does not say which measure to use for "connecting separate parts". I chose unweighted betweenness and noted that the weighted version gives a different top three. The docs could compare the two measures.
- Where I got stuck: the choice of measure, not the tool. Both measures ran fine.
- Confidence (low/medium/high): medium (the measure choice is a judgement, and the answer records the alternative)

## dense-core

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md, "Weak points" (`core_number`, "the largest part of the graph in which every node has at least k neighbours").
- Docs that misled or were missing: nothing. The doc does not give a one-line way to list the members of the top core, so I filtered `core_number` on its maximum value.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## common-friends-pgq

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): sql.md, "Pattern matching": the comma-separated multi-path `MATCH` example, `-[e]-`, and `WHERE` inside a node.
- Docs that misled or were missing: nothing. The doc's triangle example (`MATCH (a)-[]->(b)-[]->(c), (a)-[]->(c)`) was the model I used for two paths sharing a variable.
- Where I got stuck: nowhere. I checked the result by hand against the edge list: 8, 13, 19 and 31 are the common friends of 0 and 33.
- Confidence (low/medium/high): high

## weighted-path

- Attempts (ursa invocations): 1. One invocation ran the hop count, the weighted `shortest_path` and a `GRAPH_TABLE` cross-check.
- Errors hit: none
- Docs used (file and section): algorithms.md, "shortest_path" (the output columns `src`, `dst`, `step`, `cost`) and "Weights"; sql.md, "Paths of any length" (`ANY SHORTEST`, `path_length`, `vertices`) for the cross-check.
- Docs that misled or were missing: the `shortest_path` section shows no `weight` example, and its parameter list is not in the prose. I used `weight => 1.0 / weight`, which worked. The doc could say that `shortest_path` takes `weight` the way `distances` does. The hop path and the strong path are different (3 hops and 4 hops), and the doc does not say which one `ANY SHORTEST` returns when there are ties.
- Where I got stuck: nowhere. I checked the cost by hand: 1 + 0.2 + 1/19 + 0.25 = 1.5026.
- Confidence (low/medium/high): high

## max-flow

- Attempts (ursa invocations): 1 (a second query with `direction => 'out'` was in the same run, and gave 6.0, which I did not use).
- Errors hit: none
- Docs used (file and section): algorithms.md, "max_flow and min_cut" (the undirected karate example gave 10.0, matching the doc's example).
- Docs that misled or were missing: nothing. The doc's own example answers this question directly.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## duckpgq-port

- Attempts (ursa invocations): 3. (1) The original file unchanged: refused at the first line. (2) A copy with the two extension lines removed, run in memory: it worked. (3) The saved file `duckpgq_karate_ursa.sql`, run to confirm.
- Errors hit:
  ```text
  Error: INSTALL is not supported: Ursa has no extensions; Parquet, CSV, JSON and object storage are built in
  ```
  The message was clear and named the fix. Removing the two extension lines (`INSTALL` and `LOAD`) was the only change needed to run the script.
- Docs used (file and section): sql.md, "Coming from SQL/PGQ or DuckPGQ" (which says DuckPGQ graph definitions and queries run as written, and that the `weakly_connected_component` and `pagerank(pg, ...)` calls are supported); sql.md, "Coming from DuckDB" (for `CREATE TABLE ... AS`).
- Docs that misled or were missing: the DuckPGQ section says DuckPGQ code runs "as it is", but it does not mention that `INSTALL` and `LOAD` are refused. The README says DuckPGQ graph definitions and queries run as written, which is true apart from the extension lines. The "Coming from DuckDB" section says `CREATE TABLE ... AS` is refused in a database session. It did not hit me because I ran in memory, but it is a trap for this script.
- Where I got stuck: the `INSTALL` line, which the error message explained.
- Confidence (low/medium/high): high. The three results match known karate values (one component, clustering 0.15 for member 0, two hops from 0 to 33 along the edge direction).

## persist-db

- Attempts (ursa invocations): 3. (1) Create `club.ursa` with the view and graph. (2) Count the nodes from a fresh process. (3) Run `top_pagerank.sql` from a fresh process.
- Errors hit: none
- Docs used (file and section): get-started.mdx, "Open a database" and "Define a graph"; algorithms.md, "Run an algorithm" (for the PageRank query); sql.md, "Coming from DuckDB" (`CREATE TABLE` is refused in a database file, so I used views).
- Docs that misled or were missing: I did not read docs/files.md, which has a "The database file" section, so I worked from get-started instead. The docs say views and graphs are kept in the file, and that held. I did not check how a view's relative file path resolves when the database is opened from another directory. The docs could say so, since the views store the path as written.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## export-parquet

- Attempts (ursa invocations): 2. (1) `COPY` with `algorithms(...)`. (2) Re-read the Parquet file to count rows and check the columns.
- Errors hit: none
- Docs used (file and section): sql.md, "Statements Ursa adds" (`COPY … TO`); algorithms.md, "Several algorithms at once" (the `community => louvain(seed => 1)` naming form).
- Docs that misled or were missing: the `COPY` row in the table links to files.md#write-a-file-with-copy, which I did not read. The `COPY` output prints a `count` table, which is not mentioned anywhere I read. It is harmless but could confuse a script that reads stdout.
- Where I got stuck: nowhere
- Confidence (low/medium/high): high

## messy-routes

- Attempts (ursa invocations): 2. (1) Read the file with `read_csv(..., delim => ';')` and count departures. (2) Reachability, shortest path and distances from DEN, with `weight => miles`. I also ran `cat -A` on the file, which is not an ursa run.
- Errors hit: none
- Docs used (file and section): sql.md, "Coming from DuckDB" (CSV reads a comma by default, unless `delim` says otherwise); algorithms.md, "shortest_path" and "distances" (the `weight` parameter and the note that unreached nodes have no row); sql.md, "Pattern matching".
- Docs that misled or were missing: the `delim` option was documented, which made this easy. The reachability question needed a set difference: `distances` gives reached nodes only, so I took the nodes from the file and removed the reached ones. The doc could show this pattern, since "which nodes cannot be reached" comes up often.
- Where I got stuck: nowhere. Ursa's `distances` with the default `direction => 'out'` was the right semantics for "following the routes in their direction".
- Confidence (low/medium/high): high
