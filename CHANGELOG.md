# Changelog

All notable changes to this project are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Two packages are recorded here, versioned apart. The `ursa` command-line
tool is the crate `ursa-cli`; its releases, 0.6.0 onward, come first. The
Python package `ursa-graph` (import name `ursa`) was retired in 0.16.0; its
versions, 0.1.0 to 0.5.0, are kept at the bottom under
[Python package `ursa-graph`](#python-package-ursa-graph).

## [Unreleased]

### Added

- **The cheapest path in `GRAPH_TABLE`: `ANY CHEAPEST` with a `COST`.**
  `MATCH p = ANY CHEAPEST (a WHERE a.id = 1)-[e COST e.weight]->*(b)` keeps,
  per pair of end nodes, one path whose edges' costs add up to the least. The
  cost is any number read of the edge (`COST e.minutes + 5`), above 0 for
  every edge the search meets; a condition can leave edges out first, as
  `-[e WHERE e.open COST e.minutes]->*`. The path's cost is `sum(e.weight)`
  in `COLUMNS`, beside `vertices(p)`, `edges(p)` and `path_length(p)`. The
  edge repeats without an upper bound, `*` or `+`, in any direction. The
  syntax is PGQL's, as SQL/PGQ has none for it; before, `CHEAPEST` was a
  syntax error and the `shortest_path` and `distances` functions were the
  only way. It closes the last gap recorded against the LDBC reads (IC14 v2,
  BI15, BI19, BI20). Not yet: `ALL CHEAPEST` and the k cheapest, and a path
  of several edges.
- **A cheapest path of at most so many edges, over several edge tables, and
  `path_cost(p)`.** `ANY CHEAPEST (a)-[e COST e.weight]->{1,3}(b)` keeps the
  cheapest path of at most three edges; a lower bound above 1 takes an upper
  bound with it. The edge can be of several edge tables and join several
  vertex tables, as `-[e:road|rail COST e.minutes]->*`: the cost is read of
  each table's rows, and a property a table lacks is NULL there. The new
  path function `path_cost(p)` gives what a cheapest path's edges cost
  together, as a `DOUBLE`. All three were refused with a message before.

## [0.19.0] — 2026-12-31

### Added

- **Keys of several columns in a property graph** (URSA-143). `VERTEX TABLES
  (account KEY (bank, number))`, with `SOURCE KEY (from_bank, from_number)
  REFERENCES account (bank, number)` on the edges, defines a graph whose
  nodes are named by more than one column; before, the definition was
  refused. A node's id is then a struct with a field for each key column,
  `{bank: north, number: 1}`: in every algorithm's and traversal's result, in
  `bank.nodes`, and as `element_id(a)` and `vertices(p)` in `GRAPH_TABLE`. A
  node is given the same way, `source => {bank: 'north', number: 1}`. A
  vertex `KEY` left out is the table's primary key or the columns the edges
  reference, of any number. Each key column is an integer or a string. The
  functions over two vertex tables (`bipartite_projection`,
  `bipartite_sets`, `max_matching`) do not take such keys yet, and say so.
- **`read_csv` takes `names`, `all_varchar`, `nullstr` and `skip`**, as DuckDB
  does (URSA-35). `names => ['src', 'dst']` names the first columns and leaves
  their types inferred; `all_varchar => true` reads every column as text;
  `nullstr => 'NA'`, or a list, is what the file writes for NULL, in a column
  of any type; `skip => 2` leaves out the lines before the data, a title or a
  note, and a header is then the line after them. `skip` does not read
  compressed files yet, and says so.
- **`CREATE TABLE … AS` in a database file** (URSA-36). `CREATE TABLE users
  AS SELECT * FROM 'users.csv'` stores the query's rows once, as a Parquet
  file in the database's own directory (`club.ursa.d/tables/`), so a graph
  over a large CSV no longer reads the CSV again on every query. `CREATE OR
  REPLACE TABLE` writes the new rows and removes the old, and `DROP TABLE`
  removes them. The rows do not change otherwise: `CREATE TABLE` without
  `AS`, `INSERT`, `UPDATE` and `DELETE` are still refused in a database, and
  say so. The catalog file keeps an external table over the rows' file, so
  earlier versions of Ursa open the database too.
- **A path mode over a path of several edges in `GRAPH_TABLE`** (URSA-34).
  `TRAIL`, `SIMPLE` and `ACYCLIC` go on a path of more than one edge:
  `p = TRAIL (a)-[k:knows]->*(b)-[s:studies_at]->(c)`, or `ACYCLIC
  (a)-[:knows]->(b)-[:knows]->+(c)`. Before, a mode needed a path that was one
  edge between two nodes. The mode is of the whole path, so it also ends a
  search without an upper bound. `TRAIL` needs each edge to be of one edge
  table, and `SIMPLE` and `ACYCLIC` need the path's nodes to be of one vertex
  table; otherwise they are refused with a message. A mode together with
  `ANY SHORTEST` or `ALL SHORTEST` still needs a path of one edge.
- **A repeated edge over several edge tables in `GRAPH_TABLE`** (URSA-225). A
  quantified edge, or the edge of a path with a selector or a mode, that can
  be a row of several edge tables is searched over them together:
  `ANY SHORTEST (t:tag)-[:has_type|subclass_of]->+(c:tagclass)`, or
  `(a:person)-[e]->{1,2}(b)` without a label. Before, it was refused with
  "a path search runs over one edge table for now". Each step may follow any
  of the tables, and nodes of different vertex tables stay apart when their
  keys are equal. A condition in the edge reads the edge's own properties,
  where one that a table lacks is NULL: `-[e WHERE e.since > 2020]->+`.
  `path_length(p)`, `vertices(p)` (the nodes' keys) and the nodes at the two
  ends are read; `edges(p)`, `element_id(p)`, the edge's properties in
  `COLUMNS` and `ONE ROW PER` are refused for now, as is a vertex table with a
  key of several columns. Each edge table must name its vertex tables with
  `REFERENCES`. A quantified or undirected edge of one edge table that joins
  two vertex tables, `(a:person)-[:studies_at]-{2,2}(b:person)`, is searched
  the same way; before, it was refused with "it cannot repeat".
- **`ONE ROW PER VERTEX` and `ONE ROW PER STEP` in `GRAPH_TABLE`** (URSA-34).
  After the pattern, `ONE ROW PER STEP (x, e, y)` returns a row for each step
  of a match's path in place of one row for the match: a vertex, the edge
  followed from it and the vertex it leads to, under the names given, which
  `COLUMNS` reads like the pattern's variables (`x.name`, `e.amount`, `y.*`).
  `ONE ROW PER VERTEX (x)` returns a row for each vertex. `element_number(x)`
  is the element's place in the path (vertices 1, 3, 5, the edges between
  them 2, 4) and `element_id(x)` its key or edge row. `COLUMNS` still reads
  the pattern's own variables, path functions, aggregates over a path's edges
  and `MATCHNUM()`. A path of no edges has one step, with a NULL edge and
  second vertex. With several paths in the `MATCH`, `IN (p)` names the one.
  The path's vertices must be rows of one table, and for steps its edges too;
  otherwise the clause is refused with a pointer to `vertices(p)` and
  `edges(p)`. Before, both clauses were refused.
- **Aggregates over the edges of a path** (URSA-34). In `COLUMNS`, an
  aggregate that reads a quantified edge is over the edges of each path:
  `MATCH p = ALL SHORTEST (a)-[e]->*(b) COLUMNS (vertices(p), sum(e.weight) AS
  cost)`. Any aggregate function works, in an expression too, and it reads
  that one edge's properties. A path of no edges has a `count` of 0 and
  NULL for any other aggregate. Before, an edge's property could not be read
  from a quantified edge at all.
- **`LATERAL GRAPH_TABLE` reads the tables before it** (URSA-34,
  URSA-141). `FROM params, LATERAL GRAPH_TABLE (g MATCH (a WHERE a.id =
  params.person)-[e]->(b) COLUMNS (b.id))` matches the pattern once for each
  distinct row of `params`, in conditions and in `COLUMNS`, so a query can
  take its parameters from a table; a search then starts from that row's
  node. `LEFT JOIN LATERAL GRAPH_TABLE (…) ON true` keeps a row without a
  match, and a `LATERAL (FROM GRAPH_TABLE (…))` subquery works the same
  way. Before, each was refused. Without the word `LATERAL`, a name from
  outside the pattern is still refused, and the message now says to add it.
- **Selectors and path variables on a path of several edges** (URSA-34).
  `MATCH p = ANY SHORTEST (a)-[k:knows]->*(b)-[s:studies_at]->(c)` keeps,
  for each `a` and `c`, one shortest path of the whole pattern; `ALL
  SHORTEST`, `SHORTEST k` and `ANY` work the same way, with any number of
  quantified and single edges. A path variable alone goes on such a path
  too, `p = (a)-[k]->{1,2}(b)-[s]->(c)`: `path_length(p)`, `vertices(p)` and
  `edges(p)` are of the whole path. `KEEP` after several paths is the
  selector before each of them. Still refused: a selector on such a path
  beside other paths in the `MATCH`, and a condition after the pattern that
  reads a node inside one.
- **A path variable over several edges** (URSA-34): `MATCH p =
  (a)-[e]->(b)-[f]->(c) COLUMNS (vertices(p), edges(p), path_length(p))`, when
  each edge is a single edge. `vertices(p)` is the nodes' keys and `edges(p)`
  each edge's row in its own table, as a searched path numbers them.
  `element_id(p)` of a path of several edges is refused.
- **`MATCHNUM()` in `GRAPH_TABLE`'s `COLUMNS`** (SQL/PGQ feature G803, part of
  URSA-144), as DuckPGQ has it: `COLUMNS (MATCHNUM() AS n, a.id)` numbers the
  matches of the pattern from 1, as a `BIGINT`, whatever the pattern is:
  joined edges, an undirected edge, a path search, or a variable that can be a
  row of several tables. It is a column of its own; the query around
  `GRAPH_TABLE` computes with the number or filters on it.
- **The graph view draws dense graphs as a field of dots.** Past a few
  thousand edges, lines are a blot. Where edges crowd they are now dots on a
  lattice, larger where more edges cross, with the largest nodes standing over
  them; zoom in, or draw a small graph, and they are lines as before. A graph
  of a million edges is drawn whole this way instead of as groups of nodes,
  which `a` or `.graph detail off` still draws.
- **The graph view colours a graph by its communities** where the query says
  no `COLOR BY`: on a drawing of 200 nodes or more, each of the eight largest
  communities (Louvain) has a colour, and a node's tooltip names its
  community by the largest node in it. A graph with no communities to speak
  of, or with most of it outside those eight, keeps one colour.
- **`layout_fa2(g, compact => true)`** draws in what lies far out, as the
  graph view now does, so that a few long arms do not leave the rest of the
  picture in a corner. Positions saved with it are the graph view's own; the
  default is `false`, and returns the positions it did.
- **`element_id(e)` of an edge in a plain pattern** (SQL/PGQ feature G100, the
  rest of URSA-144): `MATCH (a)-[e]->(b) COLUMNS (element_id(e))` is the edge's
  row in its table, from 0, the number `edges(p)` lists for a searched path.
  It was refused unless the path had a variable. It works in `COLUMNS` and in
  `WHERE`, for several edges of a pattern and for an undirected edge. The
  edge's table is then read on one thread, in its own order, so that the
  numbers are the graph index's.

### Changed

- **The Console's graph stays where it is when a panel opens.** It rests in the
  middle of the window, and the SQL editor, the data, the history and the
  selection float over it. The editor collapses to one small line and opens
  again with Ctrl+E (⌘E), its cursor where it was; Ctrl+\ (⌘\) clears
  everything over the graph, and brings it back. The captions that explained
  the drawing and the empty page are gone; the colours keep their names.
- **`describe(g)` counts the components** (URSA-37): `n_components` was NULL
  unless the call said `full => true`, which read as a fault. `full` is now
  `true` unless you say otherwise; `full => false` leaves the count out, and
  the column NULL, for a graph so large that the count is worth saving.
- **A CSV file without a header has DuckDB's column names** (URSA-133):
  `read_csv(path, header => false)` names its columns `column0`, `column1`, …
  where it named them `column_1`, `column_2`, …, and `column00` to `column11`
  for twelve columns, as DuckDB pads them. A query that names `column_1` must
  be changed to `column0` (the error names the new column), or name the
  columns itself with `names => [...]`. A table made by `CREATE EXTERNAL TABLE`
  without columns keeps the old names.
- **The graph view's layout is about 1.2 times faster in the browser.** Its
  kernels are now compiled for speed and not for size: a graph of a million
  edges is laid out in 6.0 s where it took 7.5 (Chromium, 4 cores), to the
  same positions, for 25 KB more to download.
- **Graph functions in a `LATERAL` join run several calls at a time**
  (URSA-231). Quick calls now use every core, and the inputs they share are
  planned once per statement instead of once per row. 986 `temporal_reach`
  searches over 332,000 emails take 1.3 s instead of 3.3 s, and `distances`
  from the same nodes 0.4 s instead of 1.2 s, on 4 cores. Calls that take
  longer than 100 ms still run one at a time, to keep memory down. Results and
  their order are unchanged.
- **The first query on a graph with a large vertex table starts sooner**
  (URSA-231). Ursa checks once that a vertex table's keys are unique. For a
  table stored in the order of its key it now does so in one pass, without a
  hash table: 0.03 s instead of 0.43 s, and 92 MB instead of 510 MB, on 3.5
  million string keys. Other tables are checked as before.
- **Louvain and Leiden no longer double their memory when two nodes share more
  than 255 edges** (URSA-249). One such pair made an unweighted run store every
  edge weight in eight bytes instead of one. Larger counts now take several
  one-byte entries, and the levels above are stored the same way. On a
  40-million-edge R-MAT graph with one edge repeated 300 times, Louvain's peak
  heap goes from 1,010 to 488 MB. Communities are unchanged.
- **Serial `louvain` uses more than one core** (URSA-249): `parallel => false`,
  and the default below 10 million edges. On three threads or more, most of
  each node visit is done ahead in parallel and settled in the same order as
  before, so the communities are the same on any thread count. On 40 million
  edges and 4 cores it takes 5.5 s instead of 7.7. It uses more CPU in total,
  and can be slower on a machine that is already fully busy.
- **`louvain(g, initial => ...)` numbers its communities faster** (URSA-249),
  with tables and a parallel sort instead of hash maps: 2.1 s instead of 3.3 on
  20 million edges, with the same result.
- **`local_efficiency` keeps all cores busy on graphs with hubs** (URSA-208).
  Hubs are taken first and the largest are shared out among all threads. On an
  R-MAT graph of 40 million edges it takes 34 to 38 s instead of 68 s on 4
  cores. `constraint` and weighted `effective_size` gain from the same change
  (16.6 s to 10.4 s and 45.5 s to 31.2 s). Results are identical.
- **`local_bridges` no longer waits for a serial search of the whole graph**
  (URSA-208). It finds the bridges in parallel from two spanning forests, and
  finds the spans of edges beside hubs with far less reading. On 4 cores and 40
  million edges it takes 2.6 s instead of 10.8 s on an R-MAT graph. Graphs with
  uniform degrees take as long as before. Results are identical.

### Fixed

- **A field of a struct read from a subquery that redefines the struct's
  column** (URSA-143). `SELECT id['x'] FROM (SELECT named_struct('x', id) AS
  id, n FROM t) WHERE n < 2` was refused with "Cannot access field at
  argument 1: type Utf8 is not Struct": DataFusion's optimizer read the field
  of the table's `id` instead of the subquery's. The field is now read from
  the column the query names.
- **A chain of joins over whole tables is no longer built on one core**
  (URSA-231). DataFusion estimated the rows of `person JOIN message ON
  message.creator_id = person.id` at the rows of `person`, and the join above
  then collected millions of rows into a single hash table. It showed in a
  database with a stored graph index: the seventh LDBC interactive query at
  scale factor 1 took 7.5 s there and 1 s without the index, and now takes
  0.7 s. Of the use case's 29 queries none is slower, and their total goes
  from 40.6 s to 29.3 s.

## [0.18.0] — 2026-12-27

### Added

- **The Console, stripped to its core: version 0.1.** The page at `/console/`,
  on console.ursagraph.dev and from `ursa serve`, now has four things and one
  loop: the session's graphs and tables, one SQL box with Run, the result as a
  graph or a table, and what is selected in either, with its values. It is the
  same for any data. The result has the whole window. The SQL box lies over it
  at the upper left and minimizes to one line; the data and the query history
  open under it, and what is selected at the right; one button clears all of
  it down to the graph. A query in the history goes back in the box, to run
  again. A menu in the header, a layer around the Console, opens
  one of six example datasets; under `ursa serve` an example has a session of
  its own, so it never touches your tables or your database file. The full Console, with its panels, layouts, Record and agents,
  is unchanged at `/console/full/`. In the protocol, `hello {session: "new",
  database: false}` (capability `detach`) asks for a session without the
  server's database.

- **A null model that shuffles reciprocated pairs: `rewire(g,
  shuffle_reciprocal => true)`** (URSA-242). Pairs of nodes with an edge each
  way are swapped with each other, and the other edges with each other, so
  every node keeps its out-degree, its in-degree and its number of such pairs,
  but not whom they join: the usual null model for a `triad_census`. With
  `keep_reciprocal => true` the pairs stay where they are, and with them every
  triangle made of them. The mode also turns directed cycles of three, and the
  middle of directed paths, round, which swaps alone cannot. What `rewire`
  returns without it is unchanged (`ursa-engine/tests/round18_rewire.rs`).
- **Two-mode graphs declared with two vertex tables** (URSA-243), the
  ad-chains study's gap. `bipartite_projection`, `bipartite_sets` and
  `max_matching` now run on an edge table between two vertex tables, which was
  refused: the sides are the two tables, and naming one chooses the side to
  project onto, `bipartite_projection(fleet, model, applies_to)` (`direction`
  still does). A node is a row of one table, so customer 7 and product 7 stay
  two nodes, an edge end is looked up in its own table, and the two keys may
  have different types. Output columns of one side carry its vertex table and
  key type. `exclude =>` refuses an id that is in both tables; `exclude_edges`
  takes it. Every other function still needs edges within one vertex table, and
  its error now says what to do. Results on every other graph are unchanged
  (`ursa-engine/tests/round18_bipartite.rs`).
- **What chance would give `brokerage_roles`: `expected => true`** (URSA-244).
  Ten more columns, `<role>_expected` and `<role>_z`: the mean of each count
  over every way to deal the groups out among the other nodes, and how many
  standard deviations the count is above it. The graph, the sizes of the groups
  and the broker's own group stay as they are, and both numbers are exact, not
  simulated. R's `sna::brokerage` compares with a random graph of the same
  density instead: the shares of the roles are the same, the counts are not.
- **`ursa_functions()` says which outputs are conditional** (URSA-244). Each of
  `outputs` has a fourth field, `condition`: NULL for a column every call has,
  else what a call must be given to have it. `personalized_pagerank` now lists
  `seed` (`with per_seed => true`), and `rewire`'s `copy` (`with copies`) and
  `articulation_points`' `stranded_weight` (`with values or attribute`) no longer
  look like columns of every call. The function reference and `.functions
  <name>` show it.
- **Capacity within any number of steps: `max_steps => 4` and more on
  `max_flow` and `max_flow_edges`** (URSA-241), the airlines study's open gap.
  From four edges on, an edge can sit at two places on different paths, so the
  flow is a linear program over the paths, not an ordinary maximum flow: the
  fractional length-bounded maximum flow, which continues what 1, 2 and 3
  return (unchanged). It is solved exactly, with a proof from the program's
  dual, and can be a fraction when every capacity is whole; with `direction =>
  'both'`, `max_flow_edges` lists an edge that paths use both ways twice. A
  limit of the number of nodes less 1 or more gives the unlimited flow. A
  problem that needs more than a few minutes' work is an error with the range
  the flow is known to lie in. `min_cut` still takes at most 3, and says why:
  the least cut of such paths is a different, NP-hard problem that can weigh
  more than the flow. Checked against the path linear program in exact
  rationals and scipy's HiGHS (`ursa-engine/tests/round17_flow.rs`).
- **LDBC Graphalytics' community detection and clustering, and NetworkX's
  directed clustering** (URSA-232). `label_propagation(g, synchronous => true,
  max_iter => n)` is Graphalytics' CDLP: in each round every node takes, all at
  once, the label most of its neighbours held after the round before, and the
  smallest of several tied. The column then holds node ids, in their own type.
  `clustering_coefficient(g, mode => 'graphalytics')` is Graphalytics' LCC on a
  directed graph, and `mode => 'fagiolo'` is `nx.clustering` of a `DiGraph`.
  The defaults, and what they return, are unchanged.
- **Brokerage roles: `brokerage_roles(g, groups => (SELECT id, team FROM
  ...))`** (URSA-232). For each node, the chains `a -> b -> c` through it that
  no edge `a -> c` closes, counted by the groups of the three as Gould and
  Fernandez do: `coordinator`, `itinerant`, `gatekeeper`, `representative`,
  `liaison`, and their `total`. A node without a group has NULL, with a notice.
- **A time window from the data, and many null models in one call**
  (URSA-232), two gaps the use cases on real data found
  (`ursa-engine/tests/round16_temporal_rewire.rs`):
  - `temporal_reach` and `earliest_arrival` take a query of one value for
    `start`, `end` and `min_transfer`, alone or in an expression: `start =>
    (SELECT median(second) FROM emails)`. It runs each time the statement
    does, so a view over the call follows the data. In a `LATERAL` join they
    can read a column of the row, for a window of its own per row. `now()` and
    `random()` are still refused.
  - `rewire(g, copies => 20, seed => 1)` returns 20 rewired graphs, made in
    parallel, with their number in a first column `copy`. Copy i is the graph
    that `seed + i - 1` gives. Without `copies` the columns and the rows are as
    before.
  - `rewire(g, keep_reciprocal => true)` leaves every pair of nodes with an
    edge each way as it is and makes no other, so a directed null model keeps
    the reciprocity too.
- **Harmonic centrality on a large graph: `harmonic(g, sample => 0.001, seed
  => 1)`** (URSA-226). It searches from that share of the nodes, those
  `closeness` would pick, and scales their sum by the number of nodes over the
  number sampled, so each node's estimate is right on average, directed or not.
  A notice states the error at 95% confidence, as for `closeness`; `sample =>
  1.0` is exact and has none (`ursa-engine/tests/round16_centrality.rs`).
- **A sample as a number of nodes: `sample_size => 1000`** (URSA-226), instead
  of `sample`'s fraction, on `betweenness`, `edge_betweenness`, `closeness` and
  `harmonic`. The two together are an error. A number no smaller than the
  graph's nodes gives the exact scores.
- **`personalized_pagerank(per_seed => true)`** (URSA-232): a ranking from each
  seed on its own, in one call, as `(seed, id, personalized_pagerank)`, with a
  row for every seed and node. The scores are those of a call for that seed
  alone. Without it the seeds are one starting point, as before.
- **`random_walk` says where each walk started** (URSA-232), in a new last
  column, `start`: the seed's id, on every row of the walk.
- **A notice when no seed was given.** `seeds => NULL`, an empty list or a query
  that returns no ids still gives the result it did, and now says that no seed
  was given: `hop`, `random_walk`, `personalized_pagerank`, `temporal_reach`,
  `cascade`, `cascade_size` and `sir`.
- **The Console's stage layout: the graph has the page.** One panel beside it
  has two tabs: Ask, the conversation with an agent, and SQL, the editor with
  what you ran. Each thing an agent ran is a line of words that opens to its
  exact SQL. Sources, Catalog, the Inspector and the whole Record are drawers
  behind a rail. On a phone the panel is a sheet that opens from a bar. The
  hosted Console opens in it at every width, and `ursa serve` in windows under
  1024px; `?layout=stage` or the header's button opens it anywhere, and
  `?layout=workspace` has every panel at once, as before.

- **The ownership use case runs with OpenSanctions on real data** (queries 07
  to 10, `usecases/ownership`), and its README says how to take that source
  out. It no longer keeps a person's OpenSanctions id: a person's key is a
  keyed hash, as for the UK register.

- **The most central nodes of a large graph: `closeness_top_k` and
  `harmonic_top_k`** (URSA-218). The first k rows of `closeness` and
  `harmonic`, ordered by score, without scoring every node: a node's search
  stops once its score cannot be among the k best. The scores are the exact
  functions' to the bit, ties go to the first in the graph's node order, and
  the result is the same on any number of threads
  (`ursa-engine/tests/round15_top_closeness.rs`):
  - `closeness_top_k(g, k => 10, weight => ..., direction => 'out',
    wf_improved => true)`: `(rank, id, closeness)`.
  - `harmonic_top_k(g, k => 10, weight => ..., direction => 'out')`: `(rank,
    id, harmonic)`.

- **Five use cases on real data** (URSA-115, 116, 118, 119, 221), under
  `usecases/`: LDBC's social network reads at scale factor 1 with a DuckPGQ
  comparison (`ldbc-snb`), a real cut of Common Crawl's domain graph
  (`common-crawl`), eight real standard graphs validated against LDBC
  Graphalytics reference outputs (`standard-graphs`), an organisation's email
  on SNAP email-Eu-core with time-respecting paths and spread (`email`), and
  Bluesky's follow graph, on a generated sample for now (`bluesky`).
- **A second Console demo, "Who really controls this company?"**, on company
  ownership (`usecases/ownership/console-demo`), offline, from the committed cut
  of GLEIF: eight steps from a fund in Mauritius to Standard Chartered PLC, the
  120 of its 220 companies that hang on one holding company, and the group level
  by level under a slider. With a scripted agent and a brief for a real one.
  Covered by `web/tests/console-demo-ownership.ts`. It needed these changes to
  the Console, for any data:
  - `-- @title` above a statement works without a `-- @param`, and stays on its
    tab in the workspace.
  - In the log layout, the line about the graph stands clear of a legend of
    several lines.
  - Rank by gives long keys less room than names.
- **The Console: rank a graph by a metric, in the Inspector** (URSA-30).
  With nothing selected, pick degree, PageRank, betweenness, closeness, core
  number, communities or components and run it on the graph of the tab shown.
  It runs as plain SQL and is in the Record like any query. The ranked list
  selects a node at a click, and "Size nodes" or "Colour nodes" gives the
  drawing its values without laying it out again. Under it are the view's
  own figures (nodes, edges, density, components, degrees, categories), each
  with its SQL to copy. Covered by `web/tests/console-metrics.ts`.
- **The graph view: drag, pin, hide others, a menu and keys** (URSA-28).
  Dragging a node with a mouse or a pen pins it where it is dropped, and it
  stays there through later expansions. A right click, the menu key or
  Shift+F10 opens a menu: expand, hide, hide others, pin, path from and to
  here, inspect, copy id; on empty space, undo, redo, show the hidden nodes,
  fit and find. Each has a key, and `?` lists them. New commands: `.pin ID
  [AT x y]…`, `.unpin ID…|all` and `.hide others ID…`; `.undo` takes each
  back, and `explorer.nodes` has a `pinned` column. A graph of up to 200
  nodes is also a list for the keyboard and a screen reader. A change that
  does not fit the drawing no longer closes the view: it stays as it was and
  says so. The view's `info().selection` has each node's name and label.
- **The Console: proposals that keep up, key numbers, a session title, and
  what the agent read** (URSA-166).
  - An agent's proposal stays open while you change the graph, as long as its
    step still does something there; else it is marked out of date, rather
    than going out of date at any change. A preview ends when its graph
    changes.
  - A finding can carry its key number, `figure: {value, label, nodes?}`: it
    heads the finding's card, and is drawn on its graph beside the nodes it
    names.
  - The session has a title that every page and agent sees, and either side
    writes: in the log layout's head, or with the new MCP tool `title`.
  - The Record says when an agent has read your note or selection.
  - The protocol gains the operations `title`, `title.set` and `read`, the
    `title` event, and the capabilities `title` and `read`; all are additions.
- **A mistyped argument to a graph function gets every name it takes.** The
  error for an unknown named argument now lists `exclude`, `exclude_edges`
  and `partition` with the function's own parameters, and suggests them:
  `excludes => …` gets "did you mean 'exclude'?".
- **Closeness from a sample: `closeness(g, sample => 0.01, seed => 1)`**
  (URSA-106), for a graph where a search from every node is out of reach. A
  notice states the sample and the error at 95% confidence. For the exact most
  central nodes use `closeness_top_k`.
- **`partition =>` takes any expression over the edge table's columns**
  (URSA-249), such as `partition => date_trunc('month', departed_at)`. An
  aggregate, a window function, a subquery, a volatile function or a constant
  is refused with a message that says why.

### Changed

- **Ursa Shell in the browser is the latest release** (URSA-56).
  shell.ursagraph.dev was built from main; it now has the page and the engine
  of the newest release, moves to the next one when it is made, and names its
  own version in the banner. So what you try there is what you can install.
- **A call that is given no node says so** (URSA-244), as one without `seeds`
  did: `source`, `target`, `nodes`, `pairs` and `communities` that are NULL, an
  empty list or a query that returns no ids. The functions are `distances`,
  `shortest_path`, `k_shortest_paths`, `all_shortest_paths`, `max_flow`,
  `max_flow_edges`, `min_cut`, `node_connectivity`, `min_node_cut`,
  `earliest_arrival`, `betweenness_subset`, `edge_betweenness_subset`,
  `group_betweenness`, `induced_edges`, `find_cycle` (a query for its optional
  `source`), `node_similarity` and `community_stats`. `induced_edges` also says
  when none of its ids is a node. The results are as they were.
- **A notice that the calls of one `LATERAL` join, or of one `partition =>`,
  would repeat is said once** (URSA-244).
- **`SELECT * FROM random_walk(...)` has a fourth column, `start`**, after
  `walk_id, step, id`. A query that names its columns is unaffected; one that
  takes `*` into a table, a `UNION` or a fixed schema needs the column added, or
  the three it had named.
- **`tol => 0` is a fixed number of iterations, without a notice**: `pagerank(g,
  max_iter => 10, tol => 0)` is ten rounds, as asked, and no longer says that it
  did not converge. Also `personalized_pagerank`, `eigenvector`, `hits` and
  `katz` (which still says when its scores grow without bound).
- **A default memory limit** (URSA-231). A session's SQL operators hold at most
  80% of the memory there is (the machine's, or less where a container or
  `ulimit -v` allows less), as in DuckDB. A `GROUP BY`, a sort or a shared CTE
  that needs more spills to disk, where a large `GROUP BY` could abort the
  process; a join well past the limit is an error that names the setting. `SET
  datafusion.runtime.memory_limit` changes the limit and `RESET` goes back to
  the default. Graph indexes and algorithms do not count towards it. Windows
  and the browser have no default limit.
- **An index with more than 2 GiB of string node ids is stored in format
  version 8** (URSA-45), which earlier versions cannot read: one that opens the
  database for writing removes that index. All other indexes are still written
  as version 7.
- **`fiedler` may return another, equally valid vector** on a graph whose
  lowest Laplacian eigenvalue is repeated, such as a square grid (URSA-211).
- **A notice that differs only in its numbers is said once for all the runs of
  a `partition =>` call** (URSA-249), with the range of each number and the
  count of runs, instead of once per value.

### Performance

- **A repeated algorithm call is not computed again** (URSA-99). A session
  keeps the numeric results of recent algorithm calls in memory, so a second
  `pagerank(g)`, or a query that reads the same call twice, is answered from
  the first. The same call means the same graph, function and arguments, weight
  and seed included, and a data file that changes drops them. They take at most
  `ursa.result_cache_limit` (512 MiB) together, least recently used first out;
  `SET ursa.result_cache = false` turns it off. `describe(g)` has a new last
  column, `result_cache_bytes`. Functions with a row per edge, `fastrp`,
  traversals, and calls with `exclude`, node values or labels are always
  computed.
- **`personalized_pagerank` runs on every core and no longer copies the edges**
  (URSA-236): about 4 times faster on 4 cores on a graph of 50M edges, with
  less than half the working memory and the same scores to the last bit.
- **`label_propagation` is faster and needs less memory** (URSA-234): on
  LiveJournal (69M edges, 4 cores) 9.4 s instead of 15.8 s, and 0.42 GB instead
  of 0.67 GB. Labels are unchanged.
- **`leiden` is 16 to 28% faster on four cores** (URSA-202), with identical
  communities.
- **`local_bridges` is about four times faster on large graphs with few
  triangles** (URSA-208): 10 s instead of 37 s on a uniform random graph of 1M
  nodes and 10M edges.
- **Brokerage measures on graphs with large hubs** (URSA-208). `effective_size`
  with weights takes less than half the CPU time, `local_efficiency` about 30%
  less and `constraint` 15 to 25% less, with the same results to the bit. The
  weighted `effective_size` uses about a third more memory at its peak on such
  graphs.
- **Spectral, spread and hierarchy measures** (URSA-211, URSA-212).
  `algebraic_connectivity` and `fiedler` take 4 to 25 times less on grids and
  paths; `cascade`, `sir` and `influence_maximization` are 5 to 7 times faster,
  with the same results for a seed; exact `reaching_centrality` on a graph
  without cycles is about 1.5 times faster.
- **Building a graph index and running an algorithm in one query takes less
  memory** (URSA-231). The peak of a build of 32M edges with string ids is
  about 15% lower, that of a weighted build about 40%, and that of weighted
  `distances` right after a build about 40%.
- **Cross joins with a small table** (URSA-231). A cross join holds its smaller
  side in memory when no column of the larger one is used, and, under an
  aggregate, when the other side is one row and the size of the larger is not
  known, as for a graph function: a million rows by one row takes 0.01 s
  instead of 1.6 s.
- **`partition =>` reads the edge table once** (URSA-231), where it scanned it
  once for every value: `degree` over a view with 300 values takes 0.6 s
  instead of 35 s, and 100 values over a Parquet file of 10M rows about 5 s
  instead of 33 s, for 300 to 400 MB more memory. Larger edge tables, and views
  with a limit, window or outer join, run as before. Stored per-value indexes
  are rebuilt once.
- **`exclude =>` no longer rebuilds the graph** (URSA-249).
  `connected_components(g, exclude => …)` passes over the excluded nodes and
  costs about what the plain call does: 0.44 s of CPU instead of 3.5 s, and
  0.48 GB instead of 1.6 GB, on 40M edges. Every other function that takes
  `exclude =>` makes its copy in parallel, with 4 bytes per edge instead of
  about 32 unless it reads weights or edge rows. `connected_components` also
  takes about half the CPU time without it.
- **`hits` shares its work evenly among the cores** (URSA-249): on 40M edges it
  keeps 3.7 of 4 cores busy instead of 1.9, with a third less CPU time and the
  same scores to the last bit. `fastrp` and `avg_neighbor_degree` split their
  work the same way.
- **`strongly_connected_components` is about ten times faster on graphs with
  long paths** (URSA-231), such as road networks and grids, on several threads:
  SNAP's roadNet-PA takes 0.10 s instead of 1.18 s on 4.
- **`temporal_reach` runs on every thread once a search is large** (URSA-249):
  1.1 s instead of 2.0 s on 2 threads, on an R-MAT graph of 40M edges.

### Fixed

- **A wrong row from a filter on a constant column above a total**
  (URSA-170). `SELECT * FROM (SELECT false AS x, count(*) AS n FROM v) WHERE
  x` returned `(false, 0)`, and so did any filter that is false for a column
  defined as a constant beside an aggregate with no `GROUP BY`: one arm of a
  `UNION ALL` of labelled totals, for one. The answer is no rows. DataFusion's
  planner moved the condition below the aggregate, where it emptied the input
  instead of dropping the row; Ursa now keeps it above.
- **A stopped cross join kept every core** (URSA-247). After Ctrl-C in the
  shell, or Stop in the Console, a `CROSS JOIN` or a join on a condition that
  is not an equality (`FROM a, b WHERE a.x * b.y % 7 = 3`, `ON a.t < b.t`, a
  `NOT EXISTS` with such a condition) over large inputs went on computing
  until `ursa` was quit, and under `ursa serve` the server could not answer
  meanwhile. These joins now stop within a fraction of a second, whether or
  not any rows match, and run as fast as before, with the same rows in the
  same order.
- **A graph drawing stopped by the next one closed that next graph.** In the
  Console and the shell's graph pane, starting a drawing while another was
  still being drawn could close the pane and the newer graph's tab in the
  session. A stopped drawing now leaves the pane alone, and closing a tab
  whose drawing is still on its way closes its graph tab too.
- **A CTE read more than once is one table** (URSA-233, URSA-227). A `WITH`
  query holding `random()`, `uuid()` or another volatile function was evaluated
  again at each reference, so `WITH l AS (SELECT random() AS r) SELECT a.r =
  b.r FROM l a, l b` could be false. Such a CTE, and one holding a graph
  algorithm or traversal, is now evaluated once and shared. `AS MATERIALIZED`
  shares any CTE except a recursive one, and `AS NOT MATERIALIZED` keeps it
  inline. Shared rows count against the memory limit and spill to disk.
- **Graphs with more than 2 GiB of string node ids** (URSA-45) build, store,
  load and answer queries, where the build failed. The browser build cannot
  open such an index, and says so.
- **`trophic_level` converges on long two-way chains and grids** (URSA-211),
  where it stopped at `max_iter` with levels far too low.
- **Queries over remote files in the browser no longer fetch the same small
  files again and again.** The browser engine had no cache, so a query that
  opens a graph many times sent thousands of requests, and the airlines example
  about towns cut off when a hub closes took about three minutes. It now keeps
  remote files of up to 8 MiB in memory, 128 MiB at most, until the page is
  closed, and asks for each file's size and ETag once per statement.

## [0.17.0] — 2026-12-25

### Added

- **Paths that respect time: `temporal_reach` and `earliest_arrival`**
  (URSA-197). Over edges with a time (a number, a date, a timestamp or a time
  of day), only the paths whose times never decrease. NetworkX, igraph and GDS
  have neither; checked against an exhaustive search
  (`ursa-engine/tests/round14_temporal.rs`):
  - `temporal_reach(g, seeds => ..., time => ..., start => NULL, end => NULL,
    direction => 'out')`: one `(id, arrival, hops, predecessor)` row per node
    reached, at its earliest arrival. Edges at the same time can follow each
    other. `start` and `end` bound the edges used, inclusive.
  - `earliest_arrival(g, source => ..., target => ..., time => ... | departs
    => ..., arrives => ..., min_transfer => 0, start, end, direction)`: that
    path as `(src, dst, edge, step, departure, arrival)` rows, for edges that
    take time to cross too, with a least wait between two of them.
- **Spread on a network: `cascade`, `cascade_size`, `sir`,
  `influence_maximization` and `voterank`** (URSA-198). The first functions
  that simulate something moving through a graph. One `seed` gives the same
  result on any number of threads, and the same draws for the same edges
  across calls. Checked against exact enumeration, a plain simulation and
  NetworkX 3.7 (`ursa-engine/tests/round14_spread.rs`):
  - `cascade(g, seeds => ..., probability => 0.1, weight => ..., direction =>
    'out', runs => 1000, seed => NULL)`: the independent cascade, `(id,
    reached_share, mean_step)` per node. `weight` is a probability per edge;
    one outside 0 to 1 is an error.
  - `cascade_size(g, ...)`, same parameters: one `(mean_size, stddev_size,
    min_size, max_size)` row over the same runs.
  - `sir(g, seeds => ..., beta => ..., gamma => ..., steps => ..., direction,
    runs => 1000, seed)`: the epidemic curve, `(step, susceptible, infected,
    recovered)`, averaged over the runs.
  - `influence_maximization(g, k => 10, probability, weight, direction, runs,
    seed)`: the seeds with the largest expected cascade, by CELF, as `(rank,
    id, marginal_gain, expected_spread)`.
  - `voterank(g, k => 10, direction => 'out')`: `(rank, id)`, as
    `nx.voterank`, ties included.

- **Graph colouring and independent sets: `coloring` and `independent_set`**
  (URSA-200). Both read the graph as undirected, parallel rows one edge and
  self-loops ignored. Checked against NetworkX 3.7
  (`ursa-engine/tests/round13_coloring.rs`):
  - `coloring(g, strategy => 'largest_first' | 'smallest_last' | 'dsatur')`:
    `(id, color)`, colours from 0 such that no edge joins two nodes of one
    colour, as `nx.greedy_color`. `max(color) + 1` is the number used.
  - `independent_set(g, seed => NULL)`: `(id, independent_set)`, true for the
    nodes of a maximal independent set: fewest neighbours first, or a random
    one by `seed`. The nodes left out are a vertex cover.

- **How hierarchical a directed graph is** (URSA-199), with cycles or
  without. Checked against NetworkX 3.7
  (`ursa-engine/tests/round13_hierarchy.rs`):
  - `trophic_level(g, weight => ..., max_iter => 1000, tol => 1e-12)`: 1 for a
    node with no incoming edge, else 1 more than the weighted mean level of
    the nodes that point at it, as `nx.trophic_levels`. Where NetworkX
    raises, on a cycle nothing enters, that cycle and the nodes after it are
    NULL, with a notice.
  - `trophic_incoherence(g, weight => ..., max_iter, tol)`: the standard
    deviation of the levels an edge climbs, self-loops left out, as
    `nx.trophic_incoherence_parameter`.
  - `flow_hierarchy(g, weight => ...)`: the share of the edges, or of their
    weight, on no cycle, as `nx.flow_hierarchy`.
  - `reaching_centrality(g, sample => NULL, direction => 'out')`: the share of
    the other nodes each node reaches, as `nx.local_reaching_centrality`, and
    `global_reaching_centrality(g, ...)`, as the NetworkX function of that
    name. Exact, but on a graph so large and with so few cycles that the
    count could take minutes an estimate, with a notice; `sample => 1.0` is
    always exact.
- **Spectral measures: `algebraic_connectivity` and `fiedler`** (URSA-201).
  Both read the graph as undirected, the rows between two nodes added up, and
  take `weight => ..., max_iter => 1000, tol => 1e-6, seed => NULL`. Checked
  against NetworkX 3.7 and closed forms
  (`ursa-engine/tests/round13_spectral.rs`):
  - `algebraic_connectivity(g)`: one row, the second-smallest eigenvalue of
    the graph's Laplacian, as `nx.algebraic_connectivity`: how hard the graph
    is to cut in two. Exactly 0 when it is not connected.
  - `fiedler(g)`: the eigenvector of it per node, as `nx.fiedler_vector`, with
    a fixed sign. `fiedler > 0` is `nx.spectral_bisection` and `ORDER BY
    fiedler` is `nx.spectral_ordering`. A graph in several components has a
    vector for each, with a notice, where NetworkX raises.

- **The Console: a query can carry a slider or a toggle** (URSA-166). A
  `-- @param month slider … FROM (query)` or `-- @param measure toggle
  passengers|freight` comment above a `.graph` or SQL statement puts a
  labelled control in the canvas header, and `$name` in the statement takes
  its value. Turning it redraws the same graph tab with positions, camera
  and selection held, and adds one plain-SQL entry to the Record per settled
  change. The airlines demo (`usecases/airlines/console-demo`) gains monthly
  passengers and freight and two presenter sections: a year of seasons by
  month, and passengers against freight. Covered by
  `web/tests/console-demo-airlines-params.ts` and `web/tests/params.test.ts`.

- **The Console: an agent joins for real, the log layout, and a readable
  graph** (URSA-26, URSA-27, URSA-95, URSA-166).
  - `ursa serve` has an MCP endpoint, `/mcp` (Streamable HTTP, the run's
    token as a bearer header). It prints the command that connects Claude
    Code, which then joins the Console's shared session as an agent: 15
    tools to query, read the catalog, the Record and the person's
    selection, draw in tabs of its own, and post notes, findings and
    proposals. Selections and notes on a selection now give node keys.
  - The log layout (board H2): a log beside a canvas, with a composer for
    SQL, a dot-command or a note. `?layout=log` opens it; the workspace
    stays the default.
  - The graph view draws node names, chosen so that they never overlap,
    arrowheads on directed graphs, and edge width and opacity by weight.
    `.graph … LABEL BY col WEIGHT BY col` chooses the columns; the defaults
    are a `label`, `name` or `code` column and an edge column `weight`.
  - A demo, "What if this airport closed?", on the airlines data
    (`usecases/airlines/console-demo`), with a scripted agent and a brief
    for a real one.
  - Nodes a step adds land where their ghosts were shown and are marked as
    new, in their author's colour, until the next step or a click elsewhere;
    a preview brings its ghosts into view. Long names lose the words most of
    them share ("Denver", not "Denver International Airport"). A search for
    a node's key selects that node alone.
  - The composer tells a note from SQL by its shape, and says Post or Run.
    A reload keeps your own graph tabs. The demo runs in the log layout.
  - For agents: `withdraw` takes a proposal back, `query` takes `rows`, a
    proposal with no tab named goes to the person's tab, and an agent that
    waits for a note shows as listening.
  - Fixed: a `.graph NAME` typed in the Console's editor reported success
    and drew nothing; a finding's Copy as SQL left out the `.graph` its
    steps need.

- **Node embeddings: `fastrp`** (URSA-196). `fastrp(g, dimensions => 128,
  iteration_weights => [0.0, 1.0, 1.0], normalization_strength => 0.0, weight
  => ..., direction => 'both', seed => ...)` returns `(id, embedding)`, a
  fixed-length list of 32-bit floats per node, by fast random projection
  (Chen et al. 2019), as Neo4j GDS's `gds.fastRP`. Nodes with similar
  neighbourhoods have a high cosine similarity: `1 -
  cosine_distance(a.embedding, b.embedding)`. The same seed gives the same
  bits on any number of threads. Checked against the algorithm in numpy
  (`ursa-engine/tests/round12_fastrp.rs`). It is the first function with a
  list column and a list-valued parameter.
- **Random graphs and null models** (URSA-194). A new family of table
  functions, `generator`, takes no graph and returns the `(src, dst)` edges
  of a random one, for a view or a table and then `CREATE
  PROPERTY GRAPH`. A `seed` gives the same rows in the same order on
  any number of threads (`ursa-engine/tests/round12_generators.rs`):
  - `erdos_renyi(n => ..., p => ... | m => ..., directed => false)`,
    `barabasi_albert(n => ..., m => ...)`, `watts_strogatz(n => ..., k =>
    ..., p => ...)` and `stochastic_block_model(sizes => [...], p_in => ...,
    p_out => ...)`: the models of the NetworkX functions of those names,
    without self-loops or repeated edges.
  - `rmat(scale => ..., edge_factor => 16, a, b, c)`: Graph500's generator,
    repeated edges and self-loops included.
  - `rewire(g, swaps => NULL, direction => 'out', seed)`: the graph's edges
    swapped at random, every node keeping its degree, as igraph's `rewire`
    and `nx.double_edge_swap`. The docs use it to ask whether a graph has
    more triangles than its degrees explain, and for small-world sigma.
- **Dense groups: `edge_support`, `truss_number` and `maximal_cliques`**
  (URSA-187). All read the graph as undirected, one edge for each pair of
  nodes, without self-loops. Checked against NetworkX 3.7
  (`ursa-engine/tests/round11_cohesion.rs`):
  - `edge_support(g)`: the triangles each edge is in, the common neighbours
    of its ends, one `(src, dst, edge, support)` row per edge.
  - `truss_number(g)`: the largest k whose k-truss holds the edge, in the
    same rows. `WHERE truss_number >= k` is `nx.k_truss(U, k)`, as
    `core_number` gives the k-core.
  - `maximal_cliques(g, min_size => 3, max_cliques => 1000000)`: one
    `(clique, size, id)` row per member of each clique, as
    `nx.find_cliques`, numbered in node order. More than `max_cliques` is an
    error, never a cut list.
- **Connectivity beyond bridges and articulation points** (URSA-188).
  Checked against NetworkX 3.7 and igraph 1.0.0
  (`ursa-engine/tests/round11_connectivity.rs`):
  - `biconnected_components(g)`: the biconnected component (block) of each
    edge, one `(src, dst, edge, component)` row per edge, numbered from 0 by
    the blocks' first rows. A bridge is a block of its own; a self-loop is in
    none (NULL). As `nx.biconnected_component_edges`.
  - `node_connectivity(g, source => ..., target => ..., direction)` and
    `min_node_cut(...)`: the fewest nodes whose removal cuts every source off
    from every target, their number and which they are, as
    `nx.node_connectivity` and `nx.minimum_node_cut`. An edge straight from a
    source to a target is an error.
  - `global_min_cut(g, weight => ...)`: the lightest set of edges that splits
    the whole graph in two, as `nx.stoer_wagner`: one `(id, side,
    cut_weight)` row per node. Without a weight, `cut_weight` is the graph's
    edge connectivity; a graph in several components has 0. A million nodes
    and ten million edges take seconds; the rare large graph that would take
    hours is refused after 10 billion edge reads.
- **Directed structure: reciprocity, censuses and directed triangles**
  (URSA-189). All read the simple directed graph: parallel rows are one
  edge, self-loops none. Checked against NetworkX 3.7, igraph 1.0.0 and a
  scan of every triple (`ursa-engine/tests/round11_motifs.rs`):
  - `reciprocity(g)`: the share of the edges whose reverse is an edge too,
    as `nx.overall_reciprocity`, and `node_reciprocity(g)`: the same share of
    each node's edges, as `nx.reciprocity(G, nodes)`.
  - `dyad_census(g)`: one `(dyad, pairs)` row for the mutual, asymmetric and
    null pairs of nodes.
  - `triad_census(g)`: one `(triad, triads)` row for each of the 16 types of
    triple, as `nx.triadic_census`. A count too large for an `Int64` (`003`,
    from about 3.8 million nodes) is NULL, with a notice that says it.
  - `directed_triangles(g)`: per node, the 3-cycles (`cycles`) and the
    transitive triangles (`feed_forward`) it is in.

- **Structural holes: `constraint`, `effective_size`, `local_efficiency`
  and `local_bridges`** (URSA-191). Checked against NetworkX 3.7
  (`ursa-engine/tests/round12_holes.rs`):
  - `constraint(g, weight => ...)`: Burt's constraint of each node, low for a
    broker between groups, as `nx.constraint`. A tie weighs the rows each way
    between two nodes; a node with none is NULL.
  - `effective_size(g, weight => ...)`: each node's neighbours less how
    redundant they are, and `efficiency`, that over their number, as
    `nx.effective_size(G, nodes=G)`. Without `nodes`, NetworkX 3.7 with a
    recent SciPy departs from its own formula where ties differ in weight.
  - `local_efficiency(g)`: how well a node's neighbours reach each other
    without it. Its mean is `nx.local_efficiency`.
  - `local_bridges(g)`: the edges whose ends share no neighbour, one `(src,
    dst, edge, span)` row each, `span` being the distance between the ends
    without the edge, NULL if there is no other path. As
    `nx.local_bridges(U, with_span=True)`.

- **`random_walk` takes weights, a direction, node2vec's bias and a
  restart** (URSA-195). Without them its walks are the same as before,
  for any `random_seed`:
  - `weight => ...`: a step takes an edge in proportion to its weight.
    Parallel rows add up, and an edge of weight 0 is never taken.
  - `direction => 'in'` or `'both'`, as the other traversals take.
  - `return_factor => ...` and `in_out_factor => ...`: node2vec's p and q,
    under the names of GDS's `gds.randomWalk`.
  - `restart => ...`: the probability that a step jumps back to the walk's
    seed. The jump is a step, whose row's `id` is the seed.
- **Centrality options** (URSA-192). Defaults and results are as they were.
  Checked against NetworkX 3.7 (`ursa-engine/tests/round10_centrality.rs`):
  - `betweenness_subset(g, source => ..., target => ..., weight, direction)`
    and `edge_betweenness_subset(...)`: betweenness of the shortest paths
    from one set of nodes to another only, with one search per source. Which
    airports sit between Europe and South America. As
    `nx.betweenness_centrality_subset`; the edge form splits a pair over its
    paths, where NetworkX's can split it over the edges into a node.
  - `group_betweenness(g, nodes => ..., weight, direction, normalized)`: the
    pairs whose shortest paths pass through any node of a set, in one row,
    as `nx.group_betweenness_centrality`.
  - `normalized => true` on `betweenness`, `edge_betweenness` and `degree`
    (degree centrality, a `DOUBLE` column), with NetworkX's factors, and
    `endpoints => true` on `betweenness`.
  - `personalized_pagerank`'s `seeds` takes a query of two columns, ids then
    weights, and the jumps land on each seed in proportion to its weight. A
    repeated seed's weights add up; weights that are all 0 are an error.
- **Community options: known labels, weights, levels and a starting
  partition** (URSA-193). No default changes a result
  (`ursa-engine/tests/round10_community.rs`):
  - `label_propagation(g, labels => (SELECT id, label ...), fixed => true)`:
    semi-supervised. Known nodes keep their label (`fixed => false`: unless
    outvoted), the others take the labels that reach them, and the column
    holds those labels in their own type, NULL for a node none reaches.
  - `label_propagation(g, weight => ...)`: a neighbour's vote counts the
    weight of its edge.
  - `louvain(g, level => n)`: an earlier, finer level of the hierarchy, 0 the
    first. Past the last is the last, with a notice of how many there are.
  - `louvain(g, initial => (SELECT id, community ...))`: starts from a
    partition, such as yesterday's, and scores no lower; a community keeps the
    number most of its nodes came with.

- **More than one path: `k_shortest_paths` and `all_shortest_paths`**
  (URSA-184), in `shortest_path`'s rows with the path's 0-based rank in
  front, `(path, step, src, dst, cost)`. Checked against NetworkX 3.7
  (`ursa-engine/tests/round9_paths.rs`):
  - `k_shortest_paths(g, source => ..., target => ..., k => 3, weight,
    direction)`: the k least-cost paths that repeat no node, by Yen's
    algorithm, as the first k of `nx.shortest_simple_paths`. Equal paths
    come fewest edges first, then in node order.
  - `all_shortest_paths(g, source => ..., target => ..., weight, direction,
    max_paths => 1000)`: every path of the least cost, as
    `nx.all_shortest_paths`. One cut at `max_paths` says in a notice how
    many there are.

- **The reach of a set: `hop` and `distances` from many nodes as one
  source** (URSA-180). From the crates.io study, where "what does this
  advisory reach" ran one search per exposed crate and grouped millions of
  rows. Checked against NetworkX 3.7 (`ursa-engine/tests/round8_reach.rs`):
  - `hop(g, seeds => ..., per_seed => false)` runs one search from all the
    seeds and returns one `(seed, id, distance)` row per node reached:
    `distance` the fewest steps from any seed, `seed` the nearest one (a
    tie: the first in node order). No seed is a row, not even one another
    seed reaches. `per_seed => true`, the default, is `hop` as it was.
  - `distances(g, source => ...)` takes several nodes, a list or a query,
    as `nx.multi_source_dijkstra`: each is a row at distance 0, and every
    other node is measured from the nearest, which its predecessors lead
    back to. A list, or a query of several rows, was an error before.

- **Two-stop capacity: `max_steps => 3` on `max_flow`, `max_flow_edges`
  and `min_cut`.** The airlines study's open gap: within three edges, an
  edge from a source can only be a path's first, one into a target only
  its last and one between two other nodes only the middle, so the flow is
  an exact maximum flow over a layered copy of the graph, and the cut that
  flow's cut nearest the target. Checked against the path linear program
  (scipy's HiGHS over every simple path of at most three edges) on 120
  random graphs and on karate, where 0 to 33 carries 4 with one stop and 6
  with two. `max_steps => 4` and above are still refused: there an edge
  can sit at two places on different paths.

- **Algorithms round 7: personalized PageRank and eccentricity.** Checked
  against NetworkX 3.7 (`ursa-engine/tests/round7.rs`):
  - `personalized_pagerank(g, seeds => ..., damping, max_iter, tol, weight,
    direction)`: PageRank whose jumps land only on the seeds (an id, a list
    or a query), one `(id, personalized_pagerank)` row per node, as
    `nx.pagerank(G, personalization=...)`, with `pagerank`'s stop and a
    notice when `max_iter` comes first. Which nodes are nearest a set of
    others, counting every route.
  - `eccentricity(g, direction)`: per node, the most edges on a shortest
    path to a node it reaches. `nx.eccentricity` on a connected graph, and
    igraph's on any other (a node that reaches nothing has 0); its maximum
    is the diameter, its minimum the radius.

- **Leiden communities, and a score for any communities** (URSA-182):
  - `leiden(g, weight, resolution, seed, objective)`: a community per node,
    as `louvain`, but every community is connected, which Louvain does not
    promise, and modularity is usually higher.
    `objective => 'cpm'` maximizes the constant Potts model, which finds
    small communities in a large graph. Serial.
  - `modularity(g, communities => (SELECT id, label FROM ...), weight,
    resolution)`: one `(modularity, n_communities, coverage)` row for the
    communities of any algorithm, or of a column. A node without a label is
    a community of its own; a label for an id not in the graph is skipped.
  - `community_stats(g, communities => ..., weight)`: one `(community, size,
    internal_weight, cut_weight, conductance)` row per community.
  - Checked against NetworkX 3.7 and igraph 1.0.0
    (`ursa-engine/tests/round9_leiden.rs`).

- **Homophily: do nodes link to nodes like themselves?** (URSA-190).
  Checked against NetworkX 3.7 (`ursa-engine/tests/round10_homophily.rs`):
  - `assortativity` takes a value per node, `attribute => club` or `values =>
    (SELECT id, value FROM ...)`, and compares it across each edge in place of
    the degrees: numbers by correlation, categories by Newman's coefficient.
    `kind => 'categorical'` reads numbers as categories. Without a value per
    node its results are as before.
  - `mixing_matrix(g, attribute => ... | values => ..., direction)`: one
    `(source_value, target_value, edges, share)` row per pair of values that
    an edge joins.
  - `rich_club(g)`: one `(degree, nodes, edges, rich_club)` row per degree,
    the share of the pairs of nodes above it that are joined. Not normalized.
  - Edges with an end that has no value are left out, and a notice says how
    many.

- **`spanning_tree`: the cheapest edges that keep a graph connected**
  (URSA-185). `spanning_tree(g, weight => ..., objective => 'min')` returns
  the minimum spanning tree as one `(src, dst, edge, weight)` row per edge
  chosen, as `bridges` names edges, reading edges as undirected;
  `objective => 'max'` is the maximum spanning tree, the backbone of a dense
  network. A graph in several components gets a tree for each, ties go to
  the first row, and without a weight every edge weighs 1. The totals match
  NetworkX 3.7's `minimum_spanning_edges` and `maximum_spanning_edges`
  (`ursa-engine/tests/round8_spanning_tree.rs`).

- **Dependency graphs: `topological_sort`, `find_cycle` and
  `longest_path`** (URSA-183), for packages, build steps, pipelines and
  lineage. Checked against NetworkX 3.7 (`ursa-engine/tests/round8_dag.rs`):
  - `topological_sort(g, direction)`: one `(id, position, layer)` row per
    node in dependency order, `layer` as `nx.topological_generations`.
    `direction => 'in'` reads an edge as "depends on", for build order.
  - `find_cycle(g, source => ...)`: one cycle as `(src, dst, edge, step)`
    rows, and no rows when the graph is acyclic. `source` is optional.
  - `longest_path(g, weight, direction)`: the critical path, as
    `shortest_path`'s rows, of `nx.dag_longest_path_length`.
  - On a graph with a cycle, `topological_sort` and `longest_path` are an
    error that names a node on one and points to `find_cycle`.

- **Node similarity and link prediction: `node_similarity`** (URSA-181).
  Which nodes share the most neighbours, one `(id, other, similarity,
  shared)` row per pair:
  - `node_similarity(g, metric => 'jaccard', top_k => 10)` gives each node
    its most similar others (GDS's `gds.nodeSimilarity`), or those of
    `seeds`, or every pair from `min_similarity` up. A call with none of
    these is an error, as it could return every pair of nodes.
  - `pairs => (SELECT a, b FROM ...)` scores the pairs given, one row each,
    as NetworkX's link prediction functions do.
  - The metrics are `jaccard`, `overlap`, `cosine`, `common_neighbors`,
    `adamic_adar`, `resource_allocation` and `preferential_attachment`; the
    first three take a `weight`. `degree_cutoff` leaves out the pairs that
    share only hubs.
  - Checked against NetworkX 3.7, undirected and directed
    (`ursa-engine/tests/round8_similarity.rs`).
    `ursa_core::algo::pairs_sharing_a_neighbor` is the kernel.

- **Two-mode graphs: `bipartite_projection`, `bipartite_sets` and
  `max_matching`** (URSA-186), for authors and papers, customers and
  products. Checked against NetworkX 3.7
  (`ursa-engine/tests/round9_bipartite.rs`):
  - `bipartite_projection(g, metric => 'count', min_shared => 1,
    degree_cutoff => ..., direction => 'out')` joins the nodes of one side
    that share a neighbour, one `(src, dst, weight, shared)` row per pair:
    an edge table to create a graph over. `'out'` projects onto the
    sources, `'in'` onto the destinations. The weights are `count`,
    `jaccard`, `overlap` and `newman` (collaboration).
  - `bipartite_sets(g)`: each node's side, 0 or 1. A graph that is not
    bipartite is an error that names a node on an odd cycle.
  - `max_matching(g)`: the most edges no two of which share a node
    (Hopcroft-Karp), as `(src, dst, edge)` rows. Unweighted.

- **The open graph as tables: `explorer.nodes` and `explorer.edges`**
  (URSA-29). In the console (`ursa serve`), SQL can read what each graph
  tab shows: `explorer.nodes` has each shown node's `graph` (the tab),
  `id` (its key), `label` (its vertex table) and `selected` (by any
  client); `explorer.edges` has each shown edge's `graph`, `src`, `dst` and
  `edge` table. They follow every step, undo and selection, so
  `SELECT count(*) FROM explorer.nodes WHERE graph = 'g1'` is the tab's
  node count, and an agent in paired mode can query what a person is
  looking at. They exist only while a graph tab is open, beside
  `explorer.selection`, and are never stored in a database.
- **`.path FROM TO [in|out|both]`** (URSA-29). Adds one shortest path
  between two nodes to the graph drawn and highlights it, keeping the rest
  of the drawing: hidden nodes on the path come back, new ones arrive with
  the graph's edges among every node (as `.expand` adds them), and `.undo`
  takes it away. `.path 16 26` on karate highlights six nodes. The graph
  inspector's "path between" and "path from here" buttons now run it
  instead of replacing the drawing with a new one.

- **Where a point query spends its time** (URSA-100). At
  `SET ursa.notices = 'all'`, `hop`, `shortest_path` and the other
  traversals say how long the index, the id lookup, the search and the
  result's rows took, and loading a stored index says how long opening it,
  its checksums and the checks of its offsets and ids took.
- **A condition in a quantified or searched edge of a `GRAPH_TABLE`**
  (URSA-34): `-[e WHERE e.amount > 100]->{2,6}`, and with `ANY SHORTEST`, the
  other selectors and the path modes. Every edge of the path must satisfy it.
  It reads the edge's own columns only. The search runs on the graph's own
  index and passes over the other edges, so no second graph is needed.
- **A subquery inside a `GRAPH_TABLE`'s pattern reads any table or view**
  (URSA-34), not only those the statement also names outside it. On a path
  with a selector the old error was "table 'datafusion.public.x' not found;
  did you mean 'x'?".
- **Subqueries outside `WHERE`** (URSA-179, URSA-217). `EXISTS`, `IN
  (SELECT …)` and correlated scalar subqueries work in the `SELECT` list, in
  `CASE`, in an aggregate's `FILTER` and arguments, in a window, in `GROUP
  BY` (also `ALL`), in `ORDER BY` and in a join's `ON`, where they were
  "Physical plan does not support logical expression". So does a correlated
  `NOT IN` over columns with NULLs. A column without an alias that has a
  subquery is named by its text, as in DuckDB, so a query can have two. A
  correlated subquery that aggregates over a range (`WHERE u.x > t.x`) is
  still refused.
- **DuckDB's `//`** (URSA-216): `7 // 2` is 3, where it was "Operator DIV is
  not yet supported".
- **DuckDB's date-part functions** (URSA-216): `year(t)`, `month(t)`,
  `day(t)`, `hour(t)`, `week(t)`, `dayofweek(t)`, `epoch(t)`, `monthname(t)`
  and 13 more. `month(x)` used to suggest `cosh`.
- **`read_csv` options** (URSA-216): `quote => ''` turns quoting off, `types
  => {'fips': 'VARCHAR'}` gives columns' types, and `columns => {…}` names and
  types every column, as in DuckDB. A header that repeats a name still
  fails, with an error that says to use `columns`. Stored indexes of graphs
  over CSV files are built again once.

### Changed

- **`betweenness` and `edge_betweenness` with `sample =>` pick other
  sources for a given `seed`** (URSA-100), so their estimates differ from
  earlier versions'. The sample is still random, unbiased and the same on
  every run; it is now drawn without shuffling every node, which took about
  0.3 s on a graph of 40M nodes. Exact results are unchanged.

- **Counting walks no longer lists them** (URSA-80). A `count(*)` over
  `-[]->{m,n}`, alone or grouped by `path_length(p)`, by one end, or by both
  of those, keeps a number per node instead of an entry per path, so
  `ursa.max_paths` no longer limits how many walks it counts. A count too
  large for a `BIGINT` is an error. `TRAIL`, `ACYCLIC`, `SIMPLE` and the
  shortest-path selectors are unchanged.

- **Counting a `GRAPH_TABLE` match no longer lists it** (URSA-146). A
  `count(*)` over a match, grouped by nothing or by columns, is counted
  per node: the edges are counted per key and the counts multiplied at each
  join of edge to edge, as DuckPGQ's factorized joins do. Counting the
  7.07 billion two-edge paths of a 5M-edge R-MAT graph went from 186 s to
  0.87 s; three edges (9.15 trillion paths) take 1.3 s, and the same count
  grouped by the first node 98 s to 1.0 s. The rows, their types and their
  provenance are unchanged. A one-edge count, and plain SQL joins, are
  planned as before.
- **Mutuals through a hub** (URSA-80). A one-edge step of a `MATCH` toward
  nodes it knows (`(a)-[]->(x)<-[]-(b)`, `a` and `b` bound) reads the
  targets' edges when they are fewer than the starts', rather than every
  start's. The rows and their order are unchanged.
- **A draft open format for the graph index (Labs; not used by any query
  yet).** `design/graph-index-format.md` specifies a graph index file that a
  reader answers lookups and neighbourhood queries from with a few HTTP
  range requests, and a snapshot table of such files with deltas, time
  travel and a conditional-put commit. The new crate `ursa-format` is its
  prototype reader and writer (two dependencies, builds for `wasm32`, not
  published). On a synthetic 6M-node, 151M-edge graph a cold key lookup is
  2 round trips and a 1-hop with the neighbours' keys and a score is 3;
  `ursa-format/results/` holds the measurements. It supersedes the v0 draft
  `design/range-format.md`. Nothing in the `ursa` binary changes.
- **The graph index format, measured on a real graph over S3 (Labs).**
  `ursa-format` gains `RemoteSource` (feature `remote`): S3 and HTTP(S)
  range reads, every request of a round in flight together, and the files
  of a round (a base and its deltas) read at once. Bluesky's 2023 follow
  graph (2.5M accounts, 95.7M follows) is a 355 MiB file; read from S3
  about 40 ms away, a cold key lookup takes 79 ms and a 1-hop with keys and
  a score 133 ms at the median, with the same round, request and byte
  counts as in memory. Section 12.9 of the spec has the numbers. Still
  nothing in the `ursa` binary changes.
- **The graph index format carries a whole engine index (Labs).** Edge
  columns (`ECOL`): one fixed-width value per edge in out-adjacency slot
  order, read by slot range, so a weighted 1-hop is still 3 round trips.
  The bridge's `write_index` and `read_index` carry everything the
  engine's index holds through a file: each edge's row in the edge table
  (and so the rows that were dropped), the original ids of a relabelled
  index, and weights when asked. Properties stay in Parquet and are read
  through the row, as today. Section 4.10 of the spec. Still nothing in
  the `ursa` binary changes.

### Performance

Measured on one 4-core machine on R-MAT graphs; nothing here has been run
on the Bluesky graph yet.

- **A `MATCH` from a known node runs as one operator** (URSA-79). A chain of
  single edges from a bound node (`(a WHERE a.id = 7)-[]->(b)-[]->(c)`) was
  a search per edge, hash-joined to each other and to the whole vertex table
  on ids. It is now one `PatternExpandExec` that follows node numbers
  through every edge, reads the properties of only the nodes it reaches when
  they are few (from a Parquet vertex table), and stops at a `LIMIT`. On a
  20M-edge graph a one-edge match returning a name went from 77 to 33 ms,
  two edges from a hub from 919 to 424 ms, and the same with `LIMIT 10` from
  383 to 30 ms. Three edges and a property of the last node, which ran out
  of memory, take 3.6 s. The rows are unchanged. A top-k sort over many
  matches with string ids can be slower (597 to 861 ms over 14.7M matches);
  rows that tie in it now come out the same on every run. Other patterns are
  planned as before, but a search that several parts of a plan read runs
  once. `SET ursa.pattern_expand = false` brings the old plan back, to
  compare.

- **Triangles in `MATCH` are found on the graph index** (URSA-80). A pattern
  of three edges of one table between three nodes, such as
  `(a)-[]->(b)-[]->(c)-[]->(a)`, its edges either way, intersects the nodes'
  adjacency lists instead of joining the edge table to itself, for a
  `count(*)` and for the matches. Counting the directed cycles of a
  300k-edge graph went from 2.4 s to 0.04 s; at 5M edges, where the joins
  passed 7 GB, it takes 0.8 s and 93 MB. The matches are the same, parallel
  edges and self-loops included; without an `ORDER BY` they come in another
  order. A pattern with a bound node, or that reads an edge's columns, is
  planned as before. The `{1,3}` walk histogram from one node of a 5M-edge
  graph went from 1.8 s and 3 GB to 0.02 s; from every node (9.15 trillion
  walks) it takes 0.14 s. `SET ursa.match_kernels = false` brings the old
  plans back, to compare.

- **A graph over a filtered view reuses the unfiltered graph's index**
  (URSA-46). When the index of the whole edge table is already built or
  stored, `degree`, `connected_components`, `core_number`,
  `triangle_count`, `bridges`, `describe`, `strength` and the other
  functions whose results do not depend on how nodes are numbered read it
  through a mask of the edges the filter keeps, and build and store no index
  for the subgraph. The rows are the same, bit for bit: a subgraph's nodes
  are still the endpoints of its edges. On 20M edges with 90% kept, a first
  `degree` takes 0.30 s instead of 0.73 and 121 MB of working memory
  instead of 660. Not every call gains: a first weighted `strength` with
  half the edges kept takes 0.79 s instead of 0.62, and later calls on the
  same subgraph are slower through the mask than on an index of its own (a
  repeated `strength` at 50% kept: 0.18 s against 0.05 s). `pagerank`, `louvain`, `GRAPH_TABLE` and the rest build the
  subgraph's own index as before, as do weighted `strength` and reverse
  degrees when under 20% of the edges are kept. `SET ursa.subgraph_mask =
  false` gives every subgraph its own index again.

- **Weighted shortest paths run in parallel** (URSA-105). A weighted search
  from one source (`distances` with a weight, and the weighted shortest
  path) starts as Dijkstra and, on a large graph, goes on as delta-stepping
  on every thread. Distances are the same bit for bit and the paths are the
  same, on any number of threads. On a graph of 32M edges: distances alone
  2.19 to 0.21 s, `distances` with its paths 3.23 to 0.46 s, one weighted
  path 3.09 to 0.63 s; about 3 times faster for distances alone on one
  thread.
  `distances` stays serial under 1M edges, on grid-like graphs and from a
  set of sources, and the weighted path under 2M edges or when a weight is
  zero.

- **Faster algorithms on the compressed index layout** (URSA-83). On x86-64
  CPUs with SSSE3, compressed neighbour lists are decoded four at a time. On
  a 32M-edge graph, decoding takes about 26% less time, PageRank 8 to 10%
  less and weakly connected components 6 to 10% less; BFS is unchanged. On a
  graph whose neighbours are mostly close together PageRank gains more
  (39%), while a plain pass over every neighbour list is up to 20% slower.
  An unfiltered `random_walk` no longer decodes a node's whole neighbour
  list to pick one neighbour: 127 to 44 ms on that graph. Results and index files are unchanged.

- **Less work that grows with the graph** (URSA-100). Betweenness and
  weighted closeness no longer fill an array of every node before their
  first source: about half the CPU time for weighted closeness on 40M mostly
  isolated nodes and for four-source betweenness on 10M nodes in short
  paths. Exact betweenness on a small dense graph takes 2 to 3% more.
  Opening a stored index checks its offsets and ids on every core: 53 ms
  instead of 94 ms on a graph of 20M nodes. Every check still runs.

- **`k_shortest_paths` is up to 50 times faster** (URSA-184). Searches
  after the first are guided by a search back from the target: 20 weighted
  paths over 5M edges take about 0.5 s instead of 31 s. The paths are the
  same.

- **`node_similarity` and `bipartite_projection`** (URSA-181, URSA-186).
  `node_similarity` with a `degree_cutoff` is about 6 times faster and other
  whole-graph runs about 1.6 times. Scoring a few pairs no longer reads the
  whole graph: 100 pairs over 20M edges take 10 ms instead of 380 ms.
  `bipartite_projection` is 2 to 9 times faster. The rows are the same.

- **A weighted `spanning_tree` takes about a third of the time and less
  than half the memory on 20M edges** (URSA-185): most rows are ruled out
  before sorting. Weighted distances from a set of sources use every
  thread (URSA-180), as those from one source do: 3 times faster on 20M
  edges. `longest_path` without weights is about 2.5 times faster
  (URSA-183).

- **`leiden` is 1.4 to 1.8 times as fast on graphs of 10M edges** (URSA-202),
  with the same communities for a seed as before: refinement runs in
  parallel, and local moving takes fewer cache misses. It takes 1.4 times
  as long as `louvain` on a uniform random graph, 1.8 times on a planted
  partition and 2.2 times on R-MAT, down from 2.4 to 3.2 times.

- **`random_walk` with options** (URSA-203). A walk with `weight`,
  `return_factor`, `in_out_factor` or `exclude`, or on a compressed index,
  no longer prepares the whole graph or re-reads a hub at every step. On 10M
  edges and 1M walks, `return_factor => 0.01` takes 3.5 s instead of 259 s,
  a masked walk uses 1.2 CPU-seconds instead of 44, and weighted, biased
  walks on a compressed index use 12 instead of 86. `in_out_factor => 100`
  is about 5 times cheaper and still about 10 times an unbiased walk. Walks
  without `return_factor` or `in_out_factor` are unchanged for a given
  `random_seed`; walks with them differ from the first version of those
  options, with the same probabilities.

- **`label_propagation` with `weight`** reads its weights in the order it
  visits the edges (URSA-204): about 20% less CPU on 5M edges, for 16 more
  bytes an edge during the call.

- **`triad_census` and `truss_number` are 8 to 40 times faster on graphs
  with hubs** (URSA-205, URSA-206). `triad_census` lists only the closed
  triads and counts the rest from each node's edges: 2.3 s instead of 77 s
  on 20M R-MAT edges. `truss_number` removes every edge of the current
  support at once, on every thread: 16 s instead of 218 s. `edge_support`
  takes half the time and `maximal_cliques` 1.2 to 1.7 times less. The
  rows are the same.

- **`min_node_cut`, `node_connectivity` and `global_min_cut`** (URSA-207).
  A node cut no longer builds a second network: the flow is kept on the
  graph's own index and searched from both ends. On 16M edges, five pairs
  take 0.01 s instead of 11 to 34 s, in a quarter of the memory.
  `global_min_cut` is 2 to 5 times faster on random graphs in a little over
  half the memory, and a grid of 100k edges takes 0.05 s instead of 140 s;
  some large unweighted grids that stopped with "too large and too evenly
  connected" now return a cut. The cuts and weights are the same.

- **`local_bridges`, `effective_size`, `constraint` and `local_efficiency`
  are 4 to 20 times faster** (URSA-208). On 20M edges `local_bridges` takes
  2.4 s on R-MAT and 22 s on a uniform random graph, from 10 s and 150 s;
  `effective_size` 2.4 s from 47 s (weighted: 33 s from 50 s); `constraint`
  8.5 s from 53 s; `local_efficiency` 24 s from 121 s. Weighted `constraint`
  and `local_efficiency` use up to 30% more memory during the call. The
  values are the same bits.

- **`rewire` is about 3 times faster** (URSA-209), with the same edges for a
  seed: 19 s instead of 51 s for 10 attempts an edge on 20M edges. `fastrp`
  (URSA-210) was already bound by memory speed; its undirected default uses
  about 10% less memory.
- **`GRAPH_TABLE` patterns no longer join whole node tables to each other**
  (URSA-215). A pattern whose first node is bound by `IN (SELECT ...)`, one
  with several nodes read by key alone, and a path pattern after `ANY
  SHORTEST` planned cross joins of the node tables and filtered afterwards:
  10 to 13 s and 7 GB for a three-edge chain over 30,000 aircraft, and out
  of memory on larger data. The pattern's tables are now joined along its
  edges, starting from the bound node, and a subquery on one node filters
  that node's table: the same queries take 0.06 to 0.4 s in about 0.2 GB.
  Only a pattern whose parts share no node still plans a cross join.
- **`(a, b) NOT IN (SELECT x, y …)` takes about as long as `NOT EXISTS`**
  (URSA-217). It compared every pair of rows in some of its joins.

### Fixed

- **Wrong rows from some joins, `GROUP BY`, `DISTINCT` and `ORDER BY`**
  (URSA-219). These came from DataFusion's planner, which Ursa now corrects,
  and gave no error:
  - A join condition over three or more tables could be dropped when the
    query also had a `CROSS JOIN` (`JOIN y ON y.v = x.v + s.k`).
  - In a query grouped over a join of a grouped subquery, a `GROUP BY` key
    could be taken for unique, or for deciding the other keys. Sorting by it
    ignored the later keys, `SELECT DISTINCT` of it kept repeats, joining to
    it lost rows, and grouping by it again merged groups.
  - The same happened after `unnest` of a grouped subquery, and in a table
    with a `UNIQUE` column that holds NULLs.
  - `=` and `IS NOT DISTINCT FROM` in one chain of joins could both compare
    NULLs the way the last join does.
- **The browser build no longer hangs on some joins** of files with a `UNION
  ALL`. The join's dynamic filter waited for the union's second part, which
  the browser reads only after the first.
- **A view over `GRAPH_TABLE` works after its database is reopened**
  (URSA-213). It was unavailable, with "expected the graph's name". Views
  already stored work again without being created again.
- **Aggregating over a `UNION ALL` of `GRAPH_TABLE`s** (URSA-214), and a
  `UNION` of them, no longer fail with an internal error when their patterns
  differ. The union's result has the metadata its branches agree on.
- **A repeated seed counts once in `hop` and `random_walk`**, as it already
  did in every other function that takes seeds, sources or a set of nodes.
  `hop(g, seeds => [0, 0])` gave every row twice, which doubled the counts
  over a seed query with duplicates. For several walks from each seed, use
  `walks_per_node`.
- **A join over files no longer loses rows when two of its tables have a
  column of the same name** (URSA-222). A filter made while the join ran, for `a.id`,
  could be put on another table's `id` where its file was read, and drop
  rows there without an error: `… JOIN … WHERE a.id IN (SELECT …)` over four
  Parquet files gave none. DataFusion found a pushed-down filter's column by
  its name; Ursa now follows it by its position.
- **Conditions of `WHERE` with a subquery** that gave wrong rows (URSA-179):
  `x NOT IN (SELECT y …) OR p` kept rows where the subquery had a NULL, and
  `EXISTS (SELECT count(*) … WHERE t.id = …)`, which is always true, was false
  for a group of no rows.
- **`IS [NOT] DISTINCT FROM` ends at a following `AND` or `OR`**
  (URSA-220). `p IS DISTINCT FROM q AND k = 9` was read as `p IS DISTINCT
  FROM (q AND k = 9)`: wrong rows when `q` is a boolean, a type error
  otherwise, as in `ON a.x IS NOT DISTINCT FROM b.x AND a.y = b.y`. Fixed in
  statements, in stored views and in `GRAPH_TABLE` patterns.
- **A column called `top` needs no quotes** (URSA-216): `SELECT id, top FROM
  w` was a syntax error. Nor do `view`, `sort`, `cluster`, `distribute` and
  `explain`, which DuckDB does not reserve either.
- **`ursa -c` takes SQL that starts with a comment** (URSA-216), as
  `--command=` did.
- **`COPY … TO` a JSON file keeps the keys of NULL values** (URSA-216):
  `{"a":1,"b":null}`, as DuckDB writes it, where `b` was left out.
- **Results in the Console have the right types** (URSA-228). Over `ursa
  serve`, a `CASE` of a literal and a column could show garbled text, and
  `CASE WHEN n = 0 THEN 7 ELSE n * 1.5 END` showed 1.5 as
  4609434218613702656. The rows were labelled with the types from before
  type coercion. `COPY … TO` in the browser Shell and `.graph` over a query
  had the same mistake. The `ursa` command line did not.
- **A join over three or more files no longer hangs** (URSA-230). It could
  wait for ever, using no CPU, when a selective table was joined to a join
  of others on the same key.

## [0.16.0] — 2026-12-19

### Added

- **One graph per month in one call: `partition =>`** (URSA-169). Every
  algorithm, statistic and `algorithms()` takes `partition => <expression
  over the edge table>`: the call runs once per distinct non-NULL value,
  over only that value's edges and the nodes at their ends, and each row
  starts with the value, in a column named after the edge column
  (`partition` for any other expression), in value order. `SELECT ym, id,
  pagerank FROM pagerank(routes, weight => passengers, partition => ym)`
  replaces the airlines study's 15 views and 15 property graphs; on the
  real T-100 months it returns the same scores, bit for bit, in 0.8 s
  (debug build). Other arguments (`weight`, `exclude`, node values) apply
  to each run. Each value's graph is indexed on its own and cached as any
  graph's is. Traversals and `LATERAL` calls do not take it yet.

- **Algorithms round 6: HITS, average neighbour degree, weighted
  clustering and global efficiency.** Checked against NetworkX 3.7
  (`ursa-engine/tests/round6.rs`):
  - `hits(g, weight, max_iter => 100, tol => 1e-8)`: hubs and authorities,
    `nx.hits` step for step (its power iteration and its own, unscaled
    stop), with a notice when `max_iter` comes first.
  - `avg_neighbor_degree(g, weight, direction)`:
    `nx.average_neighbor_degree`, weighted as Barrat's.
  - `clustering_coefficient(g, weight =>)`: the weighted (Onnela)
    coefficient, `nx.clustering(U, weight=)`.
  - `efficiency(g, direction, sample)`: global efficiency,
    `nx.global_efficiency`, one row. Defined on a graph in pieces, so it
    measures what a closure costs with `exclude =>`.

- **A notice when the default direction may be the wrong one (URSA-149).**
  A graph function that takes a `direction` and is given none follows
  out-edges. On an undirected edge list stored once per tie, that quietly
  answers the directed question: on the karate club, `diameter` is 3, not 5.
  When such a call runs on a graph where no edge is stored both ways, Ursa
  now says so on stderr: `ursa: diameter() followed out-edges, the default
  direction, and no edge of karate is stored both ways; if its edges are
  undirected, pass direction => 'both'`. Giving any direction, `'out'`
  included, silences it, as does `--quiet`. The check
  looks at up to 2^20 edges, once per index. Found by the agent usability
  test, where all four models named direction as the main trap.
- **Docs for agents (URSA-153, URSA-152).** `ursa --skill` is near the top
  of the README and the docs home. The docs and the skill say which
  functions read a weight as a distance (`betweenness`,
  `edge_betweenness`, `closeness`, `harmonic`, `shortest_path`,
  `distances`) and show `weight => 1.0 / weight` for tie strengths, with a
  warning that `1 / weight` is integer division; the `weight` parameter of
  those four algorithms says so in `ursa_functions()` too. Also documented:
  the `club.ursa.d/` folder beside a database, view paths stored relative to
  the database, `describe`'s NULL `n_components` without `full => true`,
  `COPY`'s row count in the skill, a narrow `ursa_functions()` query, and
  the route of a `shortest_path` as one row (`stops`, `total_cost`).

- **Algorithms round 5: robustness, eigenvector and Katz centrality,
  strength, transitivity and assortativity.** Six graph functions, each
  checked against NetworkX 3.7 (`ursa-engine/tests/round5.rs`):
  - `robustness(g, order => 'degree' | 'adaptive' | 'random', seed =>)`,
    the attack curve: nodes are removed one at a time, and each node's row
    says its place in the order (`removed`) and the largest weak component
    left once it and every node before it are gone (`largest_component`).
    `values => (SELECT id, score ...)` or `attribute =>` removes by any score
    instead (passengers, PageRank), highest first. `avg(largest_component) /
    count(*)` is the robustness index R. One union-find pass, backwards,
    O((n + m) α(n)).
  - `eigenvector(g, weight, direction, max_iter, tol)` and `katz(g, alpha,
    ...)`: NetworkX's `eigenvector_centrality` and `katz_centrality` (beta 1,
    normalized), summing over in-edges, with the directions `pagerank` has.
    They stop as `pagerank` does, on an L1 change under `tol`, and give a
    notice when `max_iter` (1000) comes first; a `katz` whose
    `alpha` is too large stops as soon as its scores keep growing, with a
    notice that says so.
  - `strength(g, weight, direction)`: the weighted degree,
    `G.degree(weight=)`.
  - `transitivity(g)`: `nx.transitivity` and the triangle count as an
    integer, one row (URSA-151): no more `sum(triangle_count) / 3`, which
    returned `45.0000`.
  - `assortativity(g, direction => 'out' | 'both')`: degree assortativity,
    `nx.degree_assortativity_coefficient`, NULL where NetworkX gives NaN.

- **DuckPGQ's `SUMMARIZE PROPERTY GRAPH`** (URSA-142 follow-up). It returns
  DuckPGQ's summary: a row per vertex and edge table, with 22 columns
  (counts, distinct keys, isolated sources and destinations, in- and
  out-degree average, least, greatest and quartiles). It runs as a
  statement, as a subquery (`FROM (SUMMARIZE PROPERTY GRAPH g)`), and as
  `summarize_property_graph('g')`, and tables are named as the graph's
  definition wrote them. It used to return `describe(g)`'s row, and only
  for a graph of one edge table; `describe(g, vertex, edge)` is unchanged.

- **An edge between two vertex tables may mix key types** (URSA-142
  follow-up). `ticket_flights SOURCE KEY (ticket_no) REFERENCES tickets
  DESTINATION KEY (flight_id) REFERENCES flights`, from a text key to an
  integer one, is accepted, and `GRAPH_TABLE` matches through it. Such an
  edge never needed one id type: algorithms and repeated edges already run
  only over edges within one vertex table. DuckPGQ's docs examples: 53 of
  58 run as written, up from 51.

- **A row value before `IN (subquery)`** (URSA-165). `WHERE (src, dst)
  NOT IN (SELECT src, dst FROM q)` runs, as in DuckDB and Postgres, as a
  condition of `WHERE` or `HAVING`; it used to fail with "Too many columns!".
  The answer is SQL's when there are NULLs, checked against DuckDB 2.0.1 on
  random tables of two to four columns. It runs as joins on the equal
  columns: `NOT IN` over a million rows on each side takes under a second.
  A subquery that refers to the outer query is not supported yet (nor in
  DuckDB), and elsewhere, as in the `SELECT` list, the error says to write
  `EXISTS`.

- **DuckPGQ's foreign keys and pragmas** (URSA-142 follow-up). `CREATE
  TABLE` takes `REFERENCES` and `FOREIGN KEY`, which DataFusion refused;
  Ursa keeps the keys and does not enforce them. `EDGE TABLES (e SOURCE a
  DESTINATION b)` without `KEY` takes each column from `e`'s foreign key to
  that table, and two to the same table are refused as ambiguous, as in
  DuckPGQ. `PRAGMA show_property_graphs` is `SHOW GRAPHS`, and `PRAGMA
  create_vertex_table(…)` makes the table of distinct endpoints. DuckPGQ's
  docs examples: 51 of 58 run as written, up from 44.

- **Remote files are cached on local disk, and asked for at once**
  (URSA-156, URSA-157). Reads of `https://`, `s3://`, `gs://` and `az://`
  files go through a cache of each file's size and ETag and of the byte
  ranges read (1 MiB blocks keyed by URL and ETag), shared by every `ursa`
  process. `usecases/airlines/remote.sql`, 12 monthly Parquet files on
  data.ursagraph.dev, went from 16.2 s to 1.6 s on its first run and 0.25 s
  after; each query of the airlines use case over R2 went from 2 to 4 s to
  0.04 s, as fast as local files. Metadata is trusted for
  `ursa.remote_metadata_ttl` seconds (default 300); a block not cached yet
  is fetched with `If-Match` on the ETag, so a file that changed mid-query
  is an error naming it, never a mix of versions. `ursa.remote_cache =
  false` turns it off, and `ursa.remote_cache_limit` (default 2GiB) bounds
  it. The directory is `URSA_CACHE_DIR`, else `ursa/remote` under the
  user's cache directory. Separately, the per-file steps that ran one file
  after another (resolving each location of a list, the Parquet footer
  check, the empty-file check, and the graph index's ETag check) now run
  at once: with the cache off, `remote.sql` takes 8.6 s instead of 16.2 s.

- **Hive partition columns for a list of files** (URSA-155).
  `read_parquet(['…/year=2026/month=08/data.parquet', …])`, or one such
  file, gets `year` and `month` columns, as in DuckDB and as a directory
  read already did; over HTTPS a list is the only way to read a partitioned
  dataset. The columns have a directory read's types, and a filter on them
  alone skips the files it rules out. `read_*(…, hive_partitioning =>
  false)` turns partition columns off (for a directory too), and `=> true`
  makes a list without matching `key=value` directories an error. A file
  column with a partition's name now wins, as in DuckDB, where a directory
  read failed with "duplicate qualified field name".

- **Close each hub in turn in one query: graph functions in a `LATERAL`
  join** (URSA-131). `SELECT h.code, count(DISTINCT c.connected_components)
  FROM hubs h, LATERAL connected_components(flights, exclude => h.id) c
  GROUP BY h.code` runs the call once per row of the tables before it, its
  arguments reading that row. Any graph function works, traversals too, as
  does a `LATERAL` subquery around one; `LEFT JOIN LATERAL ... ON TRUE`
  keeps a row whose call returns nothing, and an `ON` condition filters
  each row's results. Each distinct value runs one call, on the graph's
  cached index. A new `GraphApply` plan node does it, shown by `EXPLAIN`.
  `LATERAL GRAPH_TABLE` is still refused.
- **Traversals take `exclude` and `exclude_edges`** (URSA-131). `hop`,
  `shortest_path`, `distances`, `random_walk`, `induced_edges`,
  `max_flow`, `max_flow_edges` and `min_cut` leave nodes and edges out as
  the other functions do: a traversal follows no excluded edge and never
  reaches an excluded node, and an excluded seed, source or target gives no
  rows. The graph's own index is masked; nothing is rebuilt.
- **Nonstop and one-stop capacity: `max_steps` on `max_flow`,
  `max_flow_edges` and `min_cut`** (URSA-164). `max_steps => 1` counts only
  direct edges from a source to a target, `max_steps => 2` also the paths
  through one other node. Within two hops no two paths share an edge, so
  the flow is exact: each direct edge's capacity, plus for each node in
  between the less of what reaches it from the sources and what leaves it
  for the targets. The cut is the direct edges and each in-between node's
  lighter side, and sums to the flow. Three hops or more is refused for now.
- **Flows between sets of nodes** (URSA-164). `source =>` and `target =>`
  take several nodes, a list or a query: `max_flow(routes, source =>
  ['JFK', 'LGA', 'EWR'], target => ['SFO', 'OAK', 'SJC'], capacity =>
  seats)` is the flow from a super source feeding every source to a super
  sink draining every target, without building those nodes in SQL. No node
  may be both.
- **Weighted stranded counts: `stranded_weight` in `articulation_points`**
  (URSA-163). Given node weights, `values => (SELECT id, passengers FROM
  airports)` or `attribute => <expr>` over the node table, the result also
  has `stranded_weight`, the total weight of the nodes `stranded` counts.
  With `exclude =>` or a `LATERAL` sweep, "which closure strands the most
  passengers" is one query. Without weights the result is unchanged.

- **DuckPGQ's documentation runs from its first line** (URSA-139, URSA-140,
  URSA-142, URSA-145). The graph functions take the graph, vertex label and
  edge label as strings, as DuckPGQ's docs write them for DuckDB 2.0:
  `pagerank('snb', 'Person', 'Knows')` is `pagerank(snb, Person, Knows)`,
  and Ursa's own calls take a quoted graph too. `INSTALL duckpgq [FROM
  community]`, `LOAD duckpgq` and `SET active_grammar_extensions =
  ['duckpgq']` run as no-ops, with a notice that SQL/PGQ is built in; any
  other extension or grammar list is refused with a clear error.
  `strongly_connected_component(g, vertex, edge)` is DuckPGQ's name for
  `connected_components(mode => 'strong')`, with its column `componentid`.
  DuckPGQ's new `dijkstra()` is refused with a pointer to `distances()`.
  The conformance suite now runs the examples of DuckPGQ's docs pages (home,
  SQL/PGQ, property graph, graph functions, pragmas) as written, in
  `tests/conformance/duckpgq/docs/`, with each difference on the reviewed
  list.

- **`max_flow_edges`: where a maximum flow goes, edge by edge.**
  `SELECT * FROM max_flow_edges(routes, source => 'LHR', target => 'SYD',
  capacity => seats)` takes `max_flow`'s parameters and returns one
  `(src, dst, edge, capacity, flow)` row per edge carrying flow, ordered by
  `edge` (NetworkX `maximum_flow`'s flow dict). `src -> dst` is the way the
  flow runs: as stored for `'out'`, reversed for `'in'`, and for `'both'`
  the way the edge's net flow goes. Flows are within capacity, conserved at
  every node but the source and the target, and those leaving the source sum
  to `max_flow`. Parallel rows are edges of their own. Cycles of flow,
  opposite flows on parallel rows included, are cancelled, so every row is
  on a route from source to target. One maximum flow of many, the same on
  every run and thread count.
- **What-if runs: `exclude` and `exclude_edges` leave nodes or edges out of
  the graph for one call** (URSA-131). `connected_components(flights,
  exclude => (SELECT id FROM airports WHERE code = 'DEN'))` runs on the
  network with Denver closed, with no second view or `CREATE PROPERTY
  GRAPH`. Every algorithm, statistic, `neighbors_agg`, layout and
  `algorithms()` takes both. `exclude` takes node ids as `seeds` does (a
  query, a list or one id); an excluded node leaves the graph with its edges,
  as NetworkX's `remove_nodes_from`: it has no row, and PageRank, closeness
  and the statistics count only the nodes left. `exclude_edges` takes a
  query of `(src, dst)` pairs, each removing the edge rows stored from one to
  the other, as `remove_edges_from`; every node stays. Neither builds a
  second index: excluded edges are masked out of the graph's own, and
  excluded nodes leave a compacted copy of it. Component labels are those of
  the run without the exclusion. A query's ids that are not nodes are
  skipped, with a notice.

- **`max_flow` and `min_cut`: how much can get from one node to another,
  and which edges limit it** (URSA-130). `SELECT * FROM max_flow(routes,
  source => 'LHR', target => 'SYD', capacity => seats)` returns one row,
  the maximum flow (NetworkX `maximum_flow_value`); `min_cut` takes the same
  parameters and returns one `(src, dst, edge, capacity)` row per edge of a
  minimum cut, `edge` being the edge table's row, capacities summing to the
  flow. Of several minimum cuts it is the one nearest the target, as
  NetworkX's `minimum_cut` picks it, whichever maximum flow is found.
  `capacity` is an expression over the edge columns; without one every edge
  carries 1, and the flow is the number of paths that share no edge.
  Parallel rows add their capacities. `direction => 'both'` lets an edge
  carry flow either way, `'in'` sends it against the rows. Dinic's
  algorithm, serial and deterministic. A source that is the target, a NaN
  capacity, or a path of infinite capacity throughout is an error.

- **`edge_betweenness`: which edges carry the most shortest paths**
  (URSA-129). One `(src, dst, edge, edge_betweenness)` row per edge, as
  `bridges` names edges, with Brandes betweenness credited to the edge,
  unnormalized (NetworkX `edge_betweenness_centrality(normalized=False)`).
  It takes `weight`, `sample`, `seed` and `direction` as `betweenness`
  does. Every row is its own edge, so parallel rows share a pair; with
  `direction => 'both'` an edge stored both ways is one row, named by its
  first. Scores are the same on any thread count.

- **`distances`: how far every node is from one source** (URSA-128).
  `SELECT * FROM distances(flights, source => 1, weight => distance_km)`
  returns one `(id, distance, hops, predecessor)` row per node the source
  reaches, the source included at distance 0, as NetworkX's
  `single_source_dijkstra_path_length` does. Without a `weight` the distance
  is the number of edges. `max_distance` is an inclusive cut-off, like
  NetworkX's `cutoff`, and `direction` is `'out'`, `'in'` or `'both'`.
  Unreached nodes have no row, so on a disconnected graph only the source's
  own component comes back. `predecessor` and `hops` describe the path
  taken: of several shortest paths, the one of fewest edges, then the
  predecessor first in the graph's node order, so the rows are the same on
  any thread count. `shortest_path` without a `target` now points to it.

- **Weak points of a network: `articulation_points`, `bridges` and
  `core_number`** (URSA-129). `articulation_points(g)` returns, per node,
  whether removing it splits its connected component, how many `pieces` the
  component falls into without it, and how many nodes are `stranded`
  outside the largest piece (NetworkX `articulation_points`). `bridges(g)`
  returns one `(src, dst, edge)` row per edge whose removal splits a
  component, `edge` being the edge table's row (NetworkX `bridges`); it is
  the first algorithm that returns edges. A row each way between two nodes
  is one edge; two rows the same way are two, so neither is a bridge.
  `core_number(g)` gives each node's k-core number (NetworkX `core_number`),
  counting each neighbour once and ignoring self-loops. All three read
  edges as undirected and treat each component of a disconnected graph on
  its own.

- **`harmonic`, harmonic centrality** (URSA-127). The sum of `1 / distance`
  over the nodes a node reaches, as `nx.harmonic_centrality`, not
  normalised. An unreached node adds nothing, so it needs no correction on
  a disconnected graph. It takes `weight` and `direction` as `closeness`
  does (`'out'` is NetworkX's on `G.reverse()`, `'in'` on `G`, `'both'` on
  the undirected graph).

- **`haversine(lat1, lon1, lat2, lon2)`: the great-circle distance between
  two points** (URSA-134). Kilometres, as a `DOUBLE`, from degrees with the
  latitude first, on a sphere of radius 6371.0088 km (the IUGG mean radius,
  the one DuckDB's `ST_Distance_Sphere` uses, which answers in metres). For
  weighting a graph of places by distance. A NULL argument gives NULL; a
  latitude beyond ±90 is an error (usually swapped arguments); any
  longitude is taken. The airlines use case's `prep_sample.sql` uses it in
  place of the formula written out, and gives the same sample, byte for
  byte.
- **Experimental: `SET ursa.id_output = 'view'`** (URSA-78 spike). A
  per-node result's `id` column and a `GRAPH_TABLE` path search's node keys
  (`vertices(p)` included) come back as `Utf8View`, 16-byte views into the
  graph index's own ids, in place of a copy of every id string; `'dictionary'`
  gives a per-node `id` as `Dictionary(UInt32, Utf8)` over every id. The
  values are the same; only the column type changes, and only for string ids.
  The default, `'utf8'`, is unchanged. For measurement; it may change or go.

- **The console's History is the Record: what you and an agent did, and
  said, in one list** (URSA-93, URSA-94, `design/console.md` §4.8). Each
  entry has a bar in its author's colour, violet for you and mint for the
  agent, and says "You" for this page and the agent by name. A running step
  shows as running, its time ticking, with Cancel (`cancel {client}` for an
  agent's), and is replaced in place when it ends. Filters (All, You, the
  agent, Findings) are kept in the browser. A composer under the list posts
  a note, with your selection attached if you choose, or runs SQL or a
  dot-command. Findings and proposals are cards that change in place with
  their state: a finding is drafting, new, opened (its graph shown), kept or
  dismissed, with Undo; a proposal is pending, previewing, applied (its step
  credits both: "Claude proposed · you applied"), declined, with Undo, or
  out of date, with Ask Claude to redo. New findings and proposals are
  announced politely. Copy as SQL keeps applied steps and kept findings (as
  `-- finding:` lines) and leaves out notes, dismissed findings and declined
  proposals. Covered by `web/tests/console-record.ts`, which drives an agent
  over a WebSocket of its own, and `web/tests/console-history.ts`.
- **Paired mode: a human and an agent in one shared session** (URSA-89,
  URSA-97, `design/console.md` §4.8). `ursa serve` gives each connection a
  client id and sends `presence` as clients join and leave. Each drawing is
  a graph tab with an owner, up to eight; an agent explores only its own
  tabs, and changes a human's only through `proposal.post`, which the human
  previews, applies or declines. Steps are sent as `running` when they start
  and `done` when they end. A human can stop an agent's request with
  `cancel {client}` and hold its requests with `agent.pause`. Selections,
  notes and findings are shared, and `explorer.selection` queries what each
  client has selected. The shell's one graph works as before. Covered by
  `ursa-shell/src/session_paired_tests.rs` and `ursa-server/tests/paired.rs`.
- **A scripted agent pairs with the console** (URSA-90). `web/scripts/agent.ts`
  joins `ursa serve`'s shared session as an agent, with the token in the
  socket's address and the page's `Origin`, and runs a script of protocol
  steps, logging each reply and event. Its demo, `agent-demo.json`, tells
  the karate club's "Bridges" story: a tab of its own, `.expand` and
  `.find`, a selection, a note, a finding from drafting to new, and a
  proposal on the human's tab. `web/tests/console-paired.ts` runs it beside a
  human client and checks presence, `forbidden`, that the human's tab
  changes only when a proposal is applied, preview, apply, `cancel {client}`
  and pause; `console-all.ts` runs it as `paired`.
- **The console is a workspace a human and an agent share** (URSA-97,
  URSA-94, C4). A result's drawing is a graph tab of its own, and switching
  tabs puts each drawing back as it was left, positions and camera, with no
  call to the engine. The agent's graph tabs are tabs too, with a mint dot
  beside your violet ones. Its changes never redraw what you see: a shown
  tab says "Claude changed this graph · Update", and a hidden one gets an
  unread dot. The header shows what the agent is doing ("running louvain ·
  4.2 s", with Cancel), Pause and Resume, and your initials; the status bar
  says how many share the session. The agent's selection is drawn as dashed
  mint halos with "Claude is looking at 3", and yours is sent to the
  session. A proposal can be previewed as ghosts under a banner (Apply, Exit
  preview, Esc), with nothing applied until you choose; the Record calls
  `results.previewProposal`, `exitPreview`, `applyProposal` and `showGraph`.
  `web/tests/console-workspace.ts` checks it in the browser, with
  `scripts/agent.ts` as the agent; `console-all.ts` runs it as `workspace`.
- **The design system names who did a thing: you or the agent**
  (URSA-91). `ursa-design` gains actor tokens that follow the mode but not
  the palette: `--ursa-actor-you` (violet), and the agent's mint in
  `--ursa-actor-agent`, `-fill`, `-tint`, `-rule` and `-dash`, with
  `--ursa-on-actor-agent` for text on the fill. Their contrast floors join
  the token tests, and `web/tests/app-ground.test.ts` checks them on the
  apps' black ground too.

- **The graph view draws the agent's side of paired mode** (C4): another
  client's selection as a dashed mint ring round each of its nodes, beside
  the person's own selection ring and never changing it, and a proposal's
  delta previewed as ghosts (hollow dashed nodes and dashed edges for what
  it would add, struck nodes for what it would hide) with nothing written
  to the drawing, so ending the preview leaves the frame as it was, bit
  for bit. A preview places a new node where applying the delta would
  start it. `ursa-viz` has `setOtherSelection`, `otherSelectionBox` (for a
  label such as "Claude is looking at 3"), `setGhost`, `clearGhost`,
  `ghostCounts` and `setCamera`, and the themes `agent` and `ghost`
  colours (`--graph-agent`, `--graph-ghost`); the graph pane has
  `setOtherSelection`, `otherSelectionBox`, `onFrame`, `preview`,
  `exitPreview`, and `snapshotState` and `restoreState` (positions, camera
  and both selections) for graph tabs. `ursa-viz`'s `ghost` tests check
  the placement against `applyDelta`'s, what goes and comes back, a
  refused delta and an undo previewed; `highlight`'s check the new flag
  and that the agent and ghost colours are at least 3:1 and apart from
  the others; `render`'s check the shader and its uniforms.

### Changed

- **A list-valued `SET` is a clear error** (URSA-140): `SET name = ['a']`
  said `Unsupported expr Array(…)`; it now says a setting takes one value.
  The `PRAGMA` refusal names `SHOW GRAPHS` for the property graphs.

- **PageRank's defaults are NetworkX's, and an answer that is not final
  says so** (URSA-132). `pagerank` runs up to `max_iter => 100` (was 30)
  and still stops when an iteration changes the scores by less than `tol`
  in total, the stop most engines use (cuGraph, graph-tool, the GAP
  benchmark). NetworkX stops at node count × `tol` instead, which loosens
  as the graph grows: its default scores on a graph of a few thousand nodes
  can be a percent short of converged. Ursa's default scores are
  NetworkX's at `tol=1e-6 / n`; `tol => 1e-6 * n` gives NetworkX's default
  scores. A run that reaches `max_iter`
  first returns its scores with a notice: `pagerank() did not converge in
  100 iterations (max_iter => 100), so its scores are approximate; pass a
  larger max_iter, such as max_iter => 1000`, alone or in
  `algorithms(...)`, weighted or not. `label_propagation` runs up to
  `max_iter => 100` sweeps (was 20), with the same notice when its labels
  are still changing. `diameter` is exact by default when a search from
  every node takes at most 2^30 node and edge visits (any graph of up to
  4,096 nodes and 258,000 edges); above that it is a lower bound from 128
  sources, with a notice. `approximate => false` is always exact and
  `approximate => true` is always the bound, with no notice. Notices go to
  stderr as `ursa: …`; `SET ursa.notices = 'off'` silences them. PageRank
  scores change wherever the old run stopped at 30 iterations or by the
  old stop, as do diameters that used to be bounds.

- **`closeness` scales by the share of the graph a node reaches**
  (URSA-127). On a graph that is not strongly connected, closeness was the
  number of nodes a node reaches over the sum of their distances, so a node
  that reaches only one neighbour scored 1.0, above every hub. It now
  multiplies that by `reached / (n - 1)`, the Wasserman–Faust correction
  NetworkX applies by default: `closeness(g)` is
  `nx.closeness_centrality(G.reverse())`, and `direction => 'in'` is
  `nx.closeness_centrality(G)`. Scores change wherever a node does not
  reach every other node. `n` counts every node, so with a vertex table
  more keys give lower scores. `wf_improved => false` gives the unscaled
  score.

- **The graph view's selection is your colour, and its pins are sky**
  (URSA-91). Selection rings take `--ursa-actor-you`, so selected and mine
  are one idea; pins leave mint for Borealis's sky (#1450B4 by day,
  #7FC4F2 by night), which the agent now owns: `--graph-agent` for its
  nodes and `--graph-ghost` for a proposal's ghost nodes. The ground test
  checks each mark is 3:1 on the ground and its own colour.
- **The console is set in Geist Mono, as the shell and the site are**
  (URSA-92). Its editor, results, panels and Inspector use the design
  system's `--ursa-font-mono` in place of IBM Plex Mono, which the build no
  longer copies and the page no longer loads.
- **The Catalog leads with graphs and your tables** (URSA-92). Property
  graphs come first, then the tables and views, at the top level: the
  engine's `datafusion › public` folders are no longer shown. Other schemas
  and attached databases follow as folders, and system schemas come last,
  closed. The engine sends no row counts, so a table still shows its column
  count. `tests/console-panels.ts` checks the order, the flat list and the
  tree's keys.
- **A focused panel is no longer marked like a selection** (URSA-92). F6 or
  a skip link marks the panel with a 1px inset line in the muted text
  colour and a bar before its title, in place of the violet ring, so it
  stays plainly visible. `tests/console.ts` checks it.

### Removed

- **The Python DataFrame library is retired.** Ursa began as "Polars for
  graphs" and is now a SQL engine, so the Python package `ursa-graph`
  (import name `ursa`) and everything that only it used are gone from the
  repository: the `python/` package, the `ursa-py` (PyO3 bindings) and
  `ursa-plan` (its own DataFusion executor) crates, the pytest suite,
  `pyproject.toml` and `uv.lock`, the wheel-building `release.yml` workflow
  and CI's pytest job, the `ursa_bench` flywheel and `plan_matrix`
  benchmarks, and the `ursa-df` engine of the cross-library comparison. The
  SQL engine never depended on them. Its last release, 0.5.0, stays on
  PyPI until it is yanked, and in git as the tag `v0.5.0`. Everything the
  library did, SQL does: `scan_edges(...)` plus `ur.pagerank(e)` is
  `CREATE PROPERTY GRAPH` plus `SELECT * FROM pagerank(g)`.
- The code that only the Python library reached is gone too: the
  `layout_random` and `layout_circle` kernels (SQL never exposed them), and
  `ursa-io`'s Parquet and CSV scan, store and dry-run modules. `ursa-io` now
  holds only what the engine uses: the topology build, the node-id rules and
  the Parquet footer check. A null in a graph's `src` or `dst` column now
  reads "null value in src/dst column", without the Python `on_null` hint.
- The sample datasets (karate, Les Misérables, Florentine families, kite)
  moved from `python/ursa/datasets/data/` to `datasets/`. A download link to
  the old path stops working once this merges; the docs point to the new one.
- `ursa-cli` stable releases now become the repository's latest GitHub
  Release. `--latest=false` had kept the Python package's release there.

### Performance

- **Weighted betweenness keeps its shortest-path predecessors in flat
  arrays (URSA-106),** not a list with an allocation of its own for every
  node on every thread. On a 16M-edge R-MAT graph from 16 sources, 4 cores:
  4.0 s to 3.4 s, and 95 MiB less peak memory (740 to 645 MiB). Results are
  the same to the bit.
- **Closeness and betweenness on a filtered graph are 1.5 to 2.9 times
  faster (URSA-101).** They tested the filter on every edge of every
  search, once per source. They now copy the kept edges once per call
  (`Topology::kept_edges`) and search the copy, with the same results to the
  bit. On R-MAT graphs with half the edges kept, 4 cores: closeness 5.7 s to
  2.0 s (1M edges; 10.3 s to 3.5 s with `direction => 'both'`), betweenness
  from 64 sources 3.6 s to 1.5 s (8M edges), weighted closeness 7.2 s to
  4.7 s (200K edges), weighted betweenness from 32 sources 1.5 s to 1.0 s
  (4M edges). A sampled betweenness from fewer than 4 sources tests the
  filter as before.
- **`label_propagation` no longer doubles a stored index (URSA-158).** It
  read in-neighbours from a reverse adjacency kept on the graph, which a
  session that stores its indexes then wrote into the `.ursa` file: on the
  full Bluesky graph the index went from 19.0 GiB to 37.3 GiB the first time
  label propagation ran. It now transposes for the call and drops the
  transpose after, unless the graph already has one. Labels are unchanged.
  The first run costs what it did; a repeated run transposes again (on a
  32M-edge R-MAT graph on 4 cores, 4.3 s against 3.6–4.0 s serial, 3.3 s
  against 2.1 s parallel).
- **An index build reads on every core of a large machine, and interns
  its edges in half the time.** The build's read-ahead (`ursa.build_read_ahead`,
  `auto`) was capped at 1 GiB; it now scales to 4 GiB (256 MiB per partition
  of the source, still at most an eighth of the memory available), so 4
  cores keep 1 GiB and 16 get 4 GiB. Interning an edge chunk is one fused
  parallel pass, with no zeroing of the id columns and no second scan for
  misses. On EC2 (r7g.4xlarge, 16 cores, the 2.4B-edge Bluesky graph) reading
  and interning went from 27.0 s to 7.7 s, the build from 36.7 s to 17.4 s
  and the whole step, with the index written to disk, from 87 s to 68 s,
  for about 4.8 GB more peak memory (38.6 GB). Benchmark round 9.
- **`triangle_count` and `clustering_coefficient` are faster than 0.14.0
  again, at half its memory** (URSA-43 follow-up). 0.15.1 replaced the
  cached undirected view with two passes over the edges, which made them
  12–16% slower; nodes are now ranked by their edge ends in one pass, and
  clustering's degrees come from the forward lists themselves. On the
  95.7M-edge `bsky23` cut (EC2, 16 cores): triangles 5.7 s (0.15.3) and
  5.2 s (0.14.0) → 4.1 s, at 1.1 GB against 0.14.0's 2.2 GB; the full
  graph's 522 s → 497 s. Counts are unchanged.
- **A weighted algorithm's first run over a stored index reads on every
  core.** Checking that the weighted rows are the index's rows read the scan
  about a partition at a time, looked up both ends of every row in the
  vertex table even when the build had dropped none, and filled each row's
  ends on one thread. A weighted PageRank's first run on the full Bluesky
  graph (EC2, 16 cores) went from 295 s to 108 s (unweighted: 51 s);
  `bsky23` locally (4 cores), 21.4 s → 15.7 s.

- **The reverse adjacency is stored without its edge ids, and built by one
  counting sort in the process that built the index** (URSA-73). A stored
  index's reverse adjacency (the in-edges, which `direction => 'in'` and
  `'both'`, label propagation, closeness and betweenness read) held an edge
  id per edge beside its targets, 4 B/edge, though only a weighted query
  over the in-edges reads them, and they are the forward adjacency's ids
  transposed. It is now stored without them: a reader derives them from the
  forward ones the first time a query needs them, and stores them then as a
  chunk of their own, which later processes map. And the process that
  builds a large index (65,536 edges or more) now writes each row's target
  to its temporary directory beside each row's source (another 4 B/edge
  there), so its first in-direction query sorts the rows into the reverse
  adjacency by a counting sort over the two, where it used to read the
  sources three times and gather each target through the forward
  adjacency, holding 4 B/edge more for the pass. Each in-node still lists
  its edges in row order, so every result is the same, bit for bit, on any
  thread count. On 120M edges (skewed random rows over 8M node slots, 4
  cores shared with another build, before and after interleaved, 3 rounds,
  each step its own process): the stored index with its reverse adjacency
  fell from 2.19 GB to 1.71 GB (the reverse adjacency's part from 1.02 GB
  to 0.54 GB; the forward part is unchanged, 1.17 GB); the first
  `degree(g, direction => 'in')` in the building process from 5.9–8.5 s to
  2.0–2.1 s, and that process, which also writes the reverse adjacency,
  from 20.4–22.3 s to 12.0–12.2 s, its peak RSS from 3.5–3.6 GiB to
  3.2–3.5 GiB; an in-direction query over the stored reverse adjacency in a
  later process touches 1.78 GiB rather than 2.23 GiB of mapped pages. The
  first weighted query over the in-edges in a later process derives the ids
  (10.0–13.3 s against 9.5–10.0 s; the next process maps them, 2.1–2.9 s
  against 2.2–2.4 s). The build writes 4 B/edge more to the temporary
  directory: +0.2–0.4 s on 100M edges in the core alone, within the noise
  of the end-to-end runs. PageRank does not read the reverse adjacency
  (URSA-69), and its times did not change. Measured with
  `cargo run --release -p ursa-core --example edge_ids_memory -- --kernel
  transpose --edges 100000000 [--keep-targets]` (the transpose alone: 5.2 s
  to 1.8 s) and the `ursa` binary over a Parquet edge list.

  **Index format version 7.** It differs from version 6 only in the reverse
  adjacency's chunk, which leaves its edge ids out (version 6 stored them
  unless they were the identity), and in a new chunk for those ids once a
  query has derived them. Version 6 files, and versions 2 to 5, are still
  read, with the same results. A writable database rewrites a version 6
  index that has a reverse adjacency in version 7 (with a notice); one
  without is left as it is, and a reverse adjacency appended to it is
  written as version 6 stores it. An older `ursa` does not read a version 7
  file: it builds the index again.

### Fixed

- **The function reference no longer contradicts the algorithms page on
  PageRank's `tol`** (URSA-150). It said the stop was node count × `tol`,
  as NetworkX's; the engine stops on an L1 change under `tol`, unscaled,
  since URSA-132. The parameter's text, from which the reference is
  generated, now says so, its NetworkX call is `tol=tol / n`, and a test
  holds every `tol` to it.

- **A weighted algorithm over a filtered view of a large file no longer
  aborts on a 16 GB machine.** Its weight column reserved the row count the
  scan's statistics estimated, which under a filter is the whole file's:
  19 GB for a 96M-edge cut of the 2.4B-row Bluesky file. An estimate now
  reserves at most 16M rows, and the column grows.

- **A session dropped without a flush keeps the index parts its queries
  built** (found in #632). The reverse adjacency and weights a query added
  to a stored index were lost when the session's index cache was dropped
  before its database, an order that depends on the build. The cache now
  appends them when it drops. The CLI, which flushes before it exits, was
  not affected; embedders and tests were.

- **`LATERAL (FROM GRAPH_TABLE (… WHERE a.id = p.id …))` is refused with
  the documented message** (URSA-141), instead of DataFusion's
  `Physical plan does not support logical expression OuterReferenceColumn`.
  A pattern still cannot read a table outside it; join on its output
  columns.

- **The console's first run no longer fails** (URSA-92). The editor began
  with a query of `karate_edges.parquet`, which most roots do not have. It
  now starts empty, and the empty editor says what to do: pick a file in
  Sources or a table in the Catalog, or type SQL, with the keys to run it.
  The keys are no longer shown over the editor at all times, and the old
  starter text, kept untouched, reads as empty. `tests/console-editor.ts`
  checks the empty state, that it goes with text, and the old text.
- **A failed statement's error is shown once** (URSA-92). The editor shows
  it at the statement, as before; the Results panel no longer repeats the
  message, but says in one line that the statement failed and that the
  error is in the editor. History keeps its summary line. A query run from
  History, with no editor in the way, still shows the whole error over the
  results. `tests/console-editor.ts` checks the Results panel's line.
- **Floats no longer print binary noise in the console** (URSA-92). The
  result table and the Inspector show numbers by type: integers grouped in
  thousands (`1,234,567`), floats to six significant digits with trailing
  zeros dropped (`0.3`, not `0.30000000000000004`), and an exponent only
  below 0.0001 or from 10^15. The whole value is in the tooltip, and Ctrl+C
  and Export are unchanged. `tests/numbers.test.ts` covers the rules, and
  the results and Inspector e2e tests check what is shown, the tooltip and
  the copy.

## [0.15.3] — 2026-12-13

### Fixed

- **Rows that tie under `ORDER BY … LIMIT` over a graph function are the
  same on every run** (URSA-108). `SELECT * FROM degree(g) WHERE degree > 2
  ORDER BY degree LIMIT 20` could give different rows from one run to the
  next, and others again at another `target_partitions` or batch size, when
  more nodes tied on the sort key than the limit kept: DataFusion spreads
  the result over partitions under a filter or a computed sort column (as in
  `SELECT id, round(pagerank, 4) AS pagerank FROM pagerank(g) ORDER BY
  pagerank DESC LIMIT 5`), and which tied rows reached the sort first
  depended on timing. Even on one partition the tied rows kept came out in
  an order that followed the batch size. Ties are now settled by the
  function's own row order (the order `SELECT * FROM degree(g)` gives): the
  same rows, in the same order, on every run and at any partition count and
  batch size, with the filter still run in parallel. Rows that do not tie
  are sorted as before. A `LIMIT` without `ORDER BY` over a filtered
  function now keeps the first matching rows in the function's order too.
  `EXPLAIN` shows `row_numbers=[__ursa_row]` on the algorithm and
  `__ursa_row` as the sort's last key; these queries now also read their ids
  for the rows kept only (URSA-98).

### Performance

- **An index build no longer copies each string id on its way to the
  interner, and decodes its scan in small units** (URSA-70). A Parquet scan
  gives string ids as `Utf8View`; the build cast every batch to `Utf8` and
  then joined batches into chunks of 128K rows, copying each id twice on one
  task. The interner reads views as they are, so the build now passes them
  on and joins only their 16-byte views (`Utf8` and `LargeUtf8` columns
  become views over their own bytes). And the scan was read in a few large
  partitions in order, the ones ahead of the one being read soon full of
  read-ahead and waiting, so it decoded about one partition at a time. It
  is now cut into units of about 32 MiB of file, a row group or two, of
  which twice as many as there are cores decode at once, from the one being
  read. The read-ahead limit is unchanged (`ursa.build_read_ahead`, 1 GiB by
  default), and the rows reach the interner in the same order, so the index
  and its node numbering are the same as before. On 40M edges of 32-byte
  string ids (4 zstd files, 1M-row row groups) on 4 shared cores, the time
  the reader spent making chunks fell from 2.4–2.9 s to 0.4–0.6 s and the
  time it waited for decoded rows from 2.3–3.3 s to 0.8–1.1 s. The build
  took about as long (7.4–11 s either way, the machine busy with other work):
  on 4 cores interning is what it waits on. CPU time (20–22 s) and peak
  memory (1.4–1.7 GiB) did not change. Measured with `cargo run --release
  -p ursa-engine --example string_build -- write DIR` then `-- build DIR`;
  at `SET ursa.notices = 'all'` the build's notice now says how long the
  reader waited for the scan and how long it took to gather rows.

## [0.15.2] — 2026-12-12

### Fixed

- **`ORDER BY` an input column that a `SELECT` alias shadows** (URSA-96).
  `SELECT round(p.pagerank, 4) AS pagerank FROM pagerank(g) p ORDER BY
  p.pagerank` failed with "Schema contains qualified field name p.pagerank
  and unqualified field name pagerank which would be ambiguous", a
  DataFusion planner bug (apache/datafusion issue 26462). It now sorts by the
  input column, as SQL says: when DataFusion refuses the plan, Ursa plans it
  again with the sort key carried under a name of its own and dropped above
  the sort. Positions and bare output names in the same `ORDER BY` keep
  meaning the output column. `SELECT DISTINCT` is left as it was.

### Performance

- **`ORDER BY … LIMIT k` over an algorithm builds ids for the rows kept
  only** (URSA-98). `SELECT * FROM pagerank(g) ORDER BY pagerank DESC
  LIMIT 10` built the id of every node, tens of millions of strings on a
  large graph, for the sort to keep ten. The algorithm now gives each row's
  node number in the id column's place, the top-k sort (or `LIMIT`) runs on
  that, and the ids of the rows it keeps are read after (`EXPLAIN` shows a
  `GraphIdsExec` above the sort, and `node_numbers=[id]` on the algorithm).
  The rows, their order (ties included) and the columns are the same. A
  query that sorts by the id, filters on it or computes from it below the
  limit, or whose rows are spread over partitions before the sort, is
  planned as before. On 4 million nodes with string ids on 4 busy cores,
  `degree(g) ORDER BY degree DESC LIMIT 10` went from 0.096 s to 0.034 s
  and no longer adds 44 MiB to peak memory; the same with `pagerank(g)`
  from 0.44–0.55 s to 0.35–0.45 s, which the kernel dominates
  (`cargo run --release -p ursa-engine --example late_ids`).

- **Weighted closeness reads its weights in adjacency order** (URSA-41):
  the weights, and the filter's edge mask, are put into the order of the
  adjacency once per call, so each source's Dijkstra reads them in step
  with the neighbours instead of looking each up by edge row. About a
  quarter less CPU time on R-MAT graphs (out and both directions); it
  holds 8 bytes per edge per direction walked for the call. Results are
  unchanged, bit for bit, on any thread count. Single-source weighted
  distances, weighted shortest paths and weighted betweenness keep reading
  by edge row: measured, the reorder did not pay for them.


## [0.15.1] — 2026-12-12

### Changed

- Ursa Shell's bar is laid out as the docs' header: "Ursa Shell" on the
  left, "Ursa" linking to ursagraph.dev (not GitHub), then Examples, Upload
  and Reset; on the right Docs and GitHub, with the landing page's icons.
  Every link out opens a new tab, so the session is kept. Upload and Reset
  take Lucide's icons on a phone. The Share button is gone: `.share` still
  copies a link that replays the session, and shared links open as before.
- Ursa Shell is dark only, like the landing page: the light theme and its
  toggle are gone, and a light theme saved earlier no longer applies. The
  console keeps both themes.
- The docs' home page leads to the docs' four sections, as the sidebar
  does: Get started, SQL and graphs, Algorithms, and Files and storage.
  Its cards had pointed at Installation, Quickstart and How-to Guides,
  which are now parts of Get started.
- **Unweighted `shortest_path` searches from both ends** (URSA-104):
  forward from the source and backward from the target, a level at a time
  on the side with fewer frontier edges, until the two meet. It returns
  the same path as before, ties included, on any thread count: the path
  is walked from the source, taking at each node the first neighbour one
  step nearer the target, which is the path the one-ended search picks.
  In direction `out` the backward side needs the in-adjacency; when it is
  neither in memory nor stored in the index file the search stays
  one-ended rather than build a transpose for one lookup. Directions `in` and
  `both` read it anyway. On a 4M-edge R-MAT graph (262K nodes, 300 random
  pairs, 4 shared cores) a search reaches 30 to 45 times fewer nodes and takes
  0.15 ms where it took 4.0 ms on one thread and 12 ms on four
  (`rmat_kernel --kernel pairs`).

### Performance

- **`triangle_count` and `clustering_coefficient` use far less memory**
  (URSA-43). They no longer build the transpose and the undirected
  adjacency on the way to the oriented lists they count over: the
  undirected degrees and the lists are gathered straight from the
  out-adjacency, and nothing is left cached on the graph after the call.
  On a 64M-edge R-MAT graph with no transpose built, the call's peak above
  the graph falls from 13.8 to 5.3 bytes an edge (about 20 GB less at the
  full Bluesky graph's 2.42B edges), in the same time, and the 8.9 bytes
  an edge the undirected view stayed cached for are not kept. A repeated
  call, which read that cached view, takes about 5% longer. The undirected
  view itself (layouts, `direction => 'both'`) is built without a
  transpose too. Results are unchanged, bit for bit.

### Security

- **`serde_json` 1.0.151 → 1.0.157**, for RUSTSEC-2026-0649 (a `RawValue`
  read from a `Map` skipped JSON validation) and RUSTSEC-2026-0650 (a
  crafted input could overflow the stack). A lockfile change only.

## [0.15.0] — 2026-12-05

### Highlights

Measured on the full Bluesky follows graph (2.42B edges, 39.65M nodes, 16
Graviton3 cores) against 0.13.0, and on a 95.7M-edge cut against 0.14.0
(round 7, `benchmarks/bluesky_cloud/reports/`):

- **PageRank is ten times faster at full scale** (URSA-69, URSA-86): 32.5 s
  where it took 329 s, in 1.9 GB where it took 22 GB. It no longer builds a
  reverse adjacency, so a stored index stays at 19.0 GiB where it grew to
  37.3 GiB. Its last digits change once.
- **Connected components use every core** (URSA-67): weak in 2.7 s where it
  took 12.9 s, strong in 6.8 s where it took 35.8 s, with the same labels.
- **Louvain is faster, and parallel by default on a large graph**
  (URSA-66): the serial run takes 22.8 min where it took 37.4, and from 10
  million edges `louvain(g)` runs in parallel sub-rounds, 2.8 min on the
  full graph, unless `parallel => false`.
- **What follows a graph function runs on every core** (URSA-76):
  `count(DISTINCT …)` over 39.65M component labels is 65 to 77% faster,
  and a query builds only the columns it reads.
- **Errors point at the query** (URSA-24): the line, a caret under the part
  to fix, and the hint.

**Behaviour changes:** PageRank's last digits (plain, filtered and
weighted); `triangle_count` is `UInt64`; a seeded `random_walk` gives other
walks; `louvain`'s default on a graph of 10 million edges or more.

### Added

- **Visitor analytics for the Ursa Shell, with no script on the page.** The
  shell's Worker counts each page load on shell.ursagraph.dev in a Workers
  Analytics Engine dataset (`ursa_shell_views`): how the visitor came in (the
  shell, the tour or a sample dataset), their country, the referring site and
  phone or desktop. Nothing identifies a visitor, and nothing they type
  reaches the Worker. The shell's Content Security Policy is unchanged:
  no third-party code runs next to the terminal.

- **Errors point at the query** (URSA-24). An error about the SQL shows the
  line it is on and marks the part to fix, as rustc does, and keeps the
  hint:

  ```text
  Error: Invalid function 'lenght'.
   --> <command>:1:8
    |
  1 | SELECT lenght('Ursa');
    |        ^^^^^^
    = hint: Did you mean 'length'?
  ```

  It covers syntax errors, unknown functions, columns and tables, a graph
  function's parameters and arguments, and `GRAPH_TABLE` and
  `CREATE PROPERTY GRAPH` errors. The place is `<command>` for `-c`, the
  file's name for `-f`, `.read` and init files (at the file's line),
  `<stdin>` and `<shell>`. It is coloured only on a terminal (and never with
  `NO_COLOR`); an error with nothing to point at is one line, as before;
  exit codes are unchanged. Where it is is data, not text:
  `ursa_sql::span::locate` gives a `SourceSpan` (lines, columns, bytes and
  UTF-16 offsets). With `--format json` or `ndjson`, a script's error is
  one line of JSON on stderr, `{"error": {"message", "span"}}`; the session
  protocol's `query` error has an optional `span` too, and the console
  underlines the error by it rather than guessing.
- **"Did you mean" for a table or table function** (URSA-24): `table
  'datafusion.public.karate_edgs' not found; did you mean 'karate_edges'?`,
  and the same for a table function such as `generate_seris`. Functions,
  graph functions and their parameters already had one.
- **A DuckDB function under another name says what to write** (URSA-24):
  `SELECT LEN(name)` gives `hint: use length (cardinality for a list)
  instead`, not DataFusion's guess by spelling (`ln`). The same for
  `strlen`, `string_split`, `regexp_matches`, `list`, `max_by`, `min_by`,
  `first`, `count_if`, `group_concat`, `prefix`, `suffix`, `lcase` and
  `ucase`.

### Changed

- **Ursa Shell starts dark.** A visitor who has not picked a theme gets the
  dark one, whatever the system says; the toggle still switches, and the
  choice is still remembered. The console (`ursa serve`) still follows the
  system until its toggle picks one. The bar's New is now Reset, and Import
  is now Upload, with icons to match: they say what they do.

- **Ursa Shell's Datasets menu is now Examples.** Each item says what it
  does, with its dataset under it: the tour first, then "PageRank on a
  karate club", "Several graph algorithms at once", "Communities on a
  weighted graph" and "Who holds the network together"; "Pattern matching
  with SQL/PGQ", "A pattern with a condition on its edges" and "Shortest
  paths"; and, on the million-edge R-MAT graph, PageRank read by range from
  Parquet and a breadth-first search. An example starts a fresh session and
  sets up its dataset without showing it, in one line that says what is
  there; then only its own query runs at the prompt. `?example=pagerank` and
  `.example pagerank` run one, and `.example` lists them. `?dataset=karate`
  and `.dataset` still work: a dataset's name runs its first example. The
  docs' links to the shell use `?example=`.

- **The Ursa Shell names the latest release**, not the development version
  its engine is built at: its banner and `.version` say `Ursa v0.14.0`, not
  `v0.15.0-dev`. The page reads the version from CHANGELOG.md, as the landing
  page does, and gives it to the protocol's `start` op, which takes a new
  optional `version`. The shell still deploys on each change to main.

- A syntax error's message no longer ends with sqlparser's "at Line: L,
  Column: C" where the drawing shows the place (URSA-24); the protocol's
  `message` keeps it.
- The shell's prompt is `ursa> ` in memory, and the database's name with
  one: `club> ` for `club.ursa` (it was `memory U ` and `club U `). It is
  the same in `ursa` and the Ursa Shell, in the same colour, and a
  statement's next lines are still indented to line up with it.
- The landing page at https://ursagraph.dev is dark only: the Night ground
  from top to bottom, with no light/dark toggle. The docs keep theirs.
- The landing page is one screen, with nothing to scroll to: what Ursa is,
  "Try it in your browser", "Read the docs" and the install one-liner, which
  is PowerShell's for a visitor on Windows. The example, the six features
  and the footer are gone; the docs and the shell carry them. The corner
  shows the latest release (not main's `-dev` version), linking to it.
- The landing page says what Ursa does: "From Parquet to PageRank in
  seconds, straight from disk or object storage. Community detection,
  shortest paths, graph patterns and more. Like DuckDB, for
  graphs." The install one-liner is a code block
  with a title bar, "Install" and the version it installs, "0.14.0
  (latest)", and colours its programs as the shell does. The nav's Docs,
  Shell and GitHub each have an icon (Lucide's book and terminal, and the
  GitHub mark). Shell's light crosses its icon and its word as one band.
  The foot of the page is the licence, under a hairline.
- The docs' sidebar: the Algorithms group's label is set like the sections
  beside it, not as a small capitalised heading.
- The docs' header ends with the landing page's nav: Shell, with its
  terminal icon and light, then GitHub, with its mark and name, in place of
  the GitHub icon, the theme toggle and a plain "Shell". The docs are dark,
  as the landing page and the shell are, whatever the system's scheme, unless
  the reader switches to light at the foot of the sidebar (on a phone, the
  foot of the menu), and they keep that choice.
- The "Shell" link in the site's nav (the landing page and the docs) has no
  star. A slow light crosses the word three times when a visit starts, then
  it stays lit; later pages of the visit show it lit from the start, and so
  does reduced motion.
- No logo, for now: the Big Dipper mark is gone from Ursa Shell's bar,
  `ursa serve`'s console and the favicons of the shell and the website. The
  bar says "Ursa Web Shell" (on a phone, "Ursa"), and the console "Ursa
  Console".
- Ursa Shell is the CLI in a page: it no longer offers the graph view. The
  Graph button is gone, `.help` and `.help graph` leave out `.graph` and the
  explore commands (`.find`, `.expand`, `.collapse`, `.hide`, `.show`,
  `.undo`, `.redo`), and so do completion and "did you mean"; the tour is
  four steps, with no drawing, and the datasets no longer say how to draw
  them. Typed, the commands still work. `ursa serve`'s console still offers
  them. The session protocol's `start` takes `hidden`, the commands that run
  but are not offered.

- **Louvain's prefetches now work on ARM** (URSA-66). Serial `louvain(g)`
  asks the CPU for the next node's adjacency and each neighbour's community
  a few steps ahead (#268). The hint was only compiled on x86-64: on
  aarch64 (Graviton, Apple silicon) it was nothing, so those builds never
  had it. It is now a `prfm` there. A prefetch reads and changes nothing,
  so communities are the same bit for bit. On an M2 Pro each level-0 visit
  takes 0.92 µs where it took 1.16 (95.7M edges); on the full Bluesky graph
  on Graviton3, serial Louvain takes 22.8 min where 0.13.0 took 37.4.

- **The seeded visit order is drawn faster, and is the same order**
  (URSA-59). Louvain and label propagation shuffle the nodes for their
  visit order, and Louvain does it again at every level, over every node
  with no edge too: about 0.2 s a level on a graph of 37M nodes, whatever
  the level's size. Each swap of the shuffle read a random place and
  missed the cache. The places depend on the seed alone, so they are now
  drawn 32 swaps early and prefetched: 0.60 s to 0.36 s for 37.2M nodes
  on a shared 4-core x86-64 machine. The draws and the swaps keep their
  order, so every permutation, and every result, is the same. A level
  still costs a shuffle of the whole node count: this makes it cheaper,
  not proportional to the level.

- **Weak and strong components have no serial part** (URSA-67). The labels
  are canonical (a component's smallest original id), so the parallel
  kernels only need to find the components, not the serial kernels' roots.
  `connected_components_weak` now joins every edge in one union-find shared
  by all threads, in place of per-thread forests, their merges and a serial
  replay; `connected_components_strong` no longer runs a serial depth-first
  search to pick each component's root. The labels are unchanged. On a
  64-million-edge R-MAT graph on 4 busy x86-64 cores, weak components took
  about 0.9 s, down from 1.8 s, with 53 MiB of working memory, down from
  94 MiB; strong components took the same time there (one giant component,
  which the search that is gone found early). Not yet measured on 16 cores.

- **A path search without a selector uses every core** (URSA-75). A
  `GRAPH_TABLE` walk with no `ANY` or `SHORTEST` kept a table of the states
  it had reached, which it wrote and never read: it keeps every path. On a
  large graph the table's size left the search one thread (634 MB at 40
  million nodes for `{1,n}`), and each path paid a write to it. The search
  now has no table and runs one walker per thread. Its rows and their order
  are unchanged. Not shown on the Bluesky graph: its searches with no
  selector finish in under half a second, on one walker or many.

- **What follows a graph function runs on every core** (URSA-76). An
  algorithm or traversal (`pagerank(g)`, `connected_components(g)`,
  `hop(…)`) gave its whole result as one batch, so an aggregate or sort
  over it, such as `count(DISTINCT connected_components)`, ran on one
  thread. The result now comes in batches of
  `datafusion.execution.batch_size` rows, which share its memory, in the
  same order. On 4 million nodes on 4 busy cores, the count went from
  0.51–0.57 s to 0.41–0.44 s.

- **`shortest_path` no longer writes scratch for the whole graph**
  (URSA-77). The unweighted and weighted searches kept a parent (and a
  distance) per node, filled before the search started: 8 to 16 bytes
  written per node of the graph, 317 MB at 40M nodes, for a search that may
  reach a few thousand. The arrays now start zeroed, and only the pages a
  search reaches are written. On a 40M-node graph a 1000-hop path went from
  134 ms to 0.01 ms unweighted and from 287 ms to 0.02 ms weighted. Paths
  and costs are unchanged.

- **`degree` runs in parallel** (URSA-42). Every direction, with or without
  a subgraph mask, counted its nodes on one thread; with a mask that is a
  pass over every edge. The nodes are now counted in parallel, in blocks of
  about equal degree when masked. On 16M edges with 4 threads, masked
  degree took 71 to 121 ms, against 187 to 196 ms on one thread.

- **`k_hop` over many seeds keeps one search state per thread** (URSA-42).
  It, and the sampled `avg_path_length` and `diameter`, built a search
  state (a flag per node) for every piece the parallel loop was split into:
  136 of them for 3000 sources on 4 threads. They now share at most one per
  thread. Rows and their order are unchanged.

- **Neighbour aggregates do only the work their kind needs** (URSA-42).
  Every aggregate computed the count, sum, minimum and maximum, and checked
  its kind on every edge. Each kind now has its own loop. Over both
  directions on 16M edges, `mean`, `sum`, `min` and `count` ran about 1.3
  to 2 times faster; over one direction `count` is faster and the others
  about the same. Results are the same bit for bit.

- **A graph function's columns are put in order on every core** (URSA-76).
  On a graph of 65,536 edges or more, whose index numbers its nodes by
  in-degree, every per-node result (`pagerank(g)`,
  `connected_components(g)`, `louvain(g)`…) put all its columns back in
  first-seen order on one core, the id strings included, after copying the
  order itself. They are now gathered in parallel, straight from the
  order. The rows are unchanged.

- **A graph function builds only the columns the query reads** (URSA-76).
  `SELECT count(*) FROM pagerank(g)` or `count(DISTINCT
  connected_components)` no longer builds the `id` column, a traversal
  reads no ids for a column that is not selected, and a `GRAPH_TABLE` path
  search whose paths are only counted or grouped by `path_length` builds
  no start or end ids and keeps no path. `EXPLAIN` shows the columns kept:
  `GraphAlgorithmExec: graph=g, outputs=[…], projection=[pagerank]`
  (`projection=[]` for `count(*)`); a query that reads every column shows
  the operator as before. The algorithm itself still runs whichever
  columns are read, so its errors, notices and time do not change, and the
  rows and their order are the same. Not yet timed on a large graph.

- **Reading string node ids back uses every core** (URSA-71). The id
  column of a result (`IdMap::gather_user`) and the copy of a `LargeUtf8`
  or `Utf8View` stored id column were built on one thread, in two passes.
  Naming the 40M ends of 20M edges over 2M 32-byte ids takes 0.93 to
  1.02 s instead of 2.1 to 2.4 s on a shared 4-core machine. The node
  order of a relabelled index read from a file is inverted in parallel
  too (40M nodes: 0.26 to 0.35 s instead of 0.46 to 0.48 s). The results
  are the same.

- **`random_walk` runs in parallel, and a seed gives other walks than
  before** (URSA-44). Every step of every walk drew from one random stream,
  on one core. Each walk now has a stream of its own (the ChaCha stream
  numbered by its `walk_id`, under the one seed), and the walks are taken
  on every core. A seeded call's walks change once with this release; they
  are still the same on every run, machine and thread count, and in the
  browser. Rows keep their order and `walk_id` and `step` their meaning.

- **`triangle_count` is unsigned 64-bit** (behaviour change, URSA-68). A
  node of degree d is in up to d(d - 1)/2 triangles, more than a `UInt32`
  holds from a degree of 92,683, and the kernel added its per-node counts
  in 32 bits, so a hub's count could wrap and be silently wrong. The counts
  are now 64-bit from the kernel out: `triangle_count`'s column is `UInt64`
  in SQL (`triangle_count(g)` and inside `algorithms`) and in the Python
  frames, where it was `UInt32`. No count that fitted changes: the pinned
  per-node hashes are the same. `clustering_coefficient` reads the same
  counts and stays `Float64`. In `ursa-core`, `triangle_count` and
  `per_node_triangles` return `Vec<u64>` and `clustering_from_triangles`
  takes `&[u64]`. On R-MAT scale 20 with 16M edges the pass takes 2.55 s
  where it took 2.45 s (4 shared cores, noisy) and 8 MB more: 4 bytes per
  node. No count on the full Bluesky graph had wrapped: its largest is
  952,283,242, and the total is unchanged.

- **PageRank no longer builds the reverse adjacency, and its last digits
  change once** (behaviour change, URSA-69). Unweighted, unfiltered
  `pagerank(g)` pulled over the reverse adjacency, which it had to build
  first (most of a first run, and 18 GiB stored at 2.4B edges), and added
  each node's shares in row order. It now adds them by ascending source,
  and reads only the forward adjacency. Up to about 4M nodes with an edge
  it pulls over its own copy of the in-neighbours, sorted, made for the run
  (4 bytes an edge); above that it bins each source's share by target and
  sums each bin in cache (propagation blocking), a chunk of edges at a
  time, in at most 1 GiB of buffers whatever the edge count.

  **Scores differ from 0.14.0 in their last digits** (largest relative
  difference seen 3.7e-13, on the full Bluesky graph) unless the index is compressed; weighted and
  filtered PageRank are unchanged. The scores are the same on either
  layout, on any thread count, and whether or not a reverse adjacency
  exists. They follow the node numbering in their last digits, as the
  dangling sum already did: the same edges with and without a vertex
  table, or with `ursa.relabel` off, can differ in the 17th digit.

  A graph that only runs PageRank never gets a reverse adjacency, so none
  is stored for it. Each call now makes its own working copy; nothing is
  kept between calls, so a repeated PageRank on a graph of mostly isolated
  nodes can take longer than it did with the reverse adjacency already
  built.

  R-MAT, nodes by in-degree, 4 threads of a shared x86-64 machine with a
  260 MiB cache, seconds per iteration before and after: 0.031 and 0.010 to
  0.015 (16M edges), 0.17 to 0.19 and 0.055 to 0.070 (64M), 0.46 to 0.49
  and 0.24 to 0.26 (128M); 256M uniform edges over 67M nodes, 1.32 to 1.35
  and 0.87 to 0.89. A first run takes 0.29 s where it took 0.54, 1.3 where
  2.8, 2.0 where 4.7 and 6.5 where 14.7, and holds 0.09, 0.37, 0.30 and
  2.6 GiB above the graph where it held 0.16, 0.62, 1.2 and 4.2.

  On the full Bluesky graph (2.42B edges, 16 Graviton3 cores) PageRank
  takes 32.5 s at 12 cores busy and 1.9 GB, where 0.13.0 took 329 s and
  22 GB, and the stored index stays at 19.0 GiB where it grew to 37.3. On
  95.7M edges a first run is 40 to 51% faster than 0.14.0.

  **What it costs:** a repeated PageRank over a small, dense graph whose
  reverse adjacency 0.14.0 had already stored is slower, because each
  process makes its sorted copy again: 1.14 s against 0.94 s on 95.7M
  edges over 2.5M nodes, and 0.61 GB against 0.12. On Apple silicon an
  iteration is about 30% slower than a pull over a stored reverse
  adjacency (0.100 s against 0.077 s at 128M edges). A stored reverse
  adjacency cannot be read instead: its segments are in row order, which
  gives other last digits. With `ursa.notices = 'all'`, PageRank says how
  many iterations it ran and why it stopped.

- **Filtered and weighted PageRank add in the same order as plain
  PageRank, and their last digits change once** (behaviour change, URSA-86,
  URSA-41). Since URSA-69 an unweighted, unfiltered run adds a node's
  shares by ascending source and reads no reverse adjacency; filtered and
  weighted runs still pulled over it in row order, so a view over a graph
  and a graph built from the view's rows differed in the last digit. Every
  run now adds by ascending source, then edge row. A view scores as the
  graph of its kept rows does, bit for bit, with the same node numbering;
  the SQL engine and the Python library agree on views again exactly. A
  weighted run reads its weights in adjacency order, copied once per call,
  where it read one at random per edge per iteration, and no longer builds
  the reverse adjacency on the plain layout. A weighted edge adds
  `w * (rank / out_strength)`, one division per node, where it added
  `w * rank / out_strength`. **Scores change in their last digits:**
  filtered runs on the plain layout, and every weighted run. Not timed
  here.

- **A breadth-first search reads its large top-down levels on every
  thread** (URSA-81). Only the bottom-up step of `bfs_distances`, `k_hop`
  and the path search was parallel, and a search in direction `out` over a
  graph whose in-adjacency is not built never goes bottom-up: it ran on one
  thread from end to end. A top-down level of 64Ki frontier edges or more
  is now cut into blocks of frontier nodes, and each node goes to the
  earliest frontier node with an edge to it, whatever the threads do:
  distances, `k_hop`'s rows and their order, and the path `shortest_path`
  returns are unchanged, on any thread count. The visited flags are a bit
  per node, not a byte. On an idle M2 Pro a search of 64M edges with no
  in-adjacency built takes 10.0 to 11.3 s where it took 19.1 to 21.8 s on
  one thread, about 1.9 times faster, with the same result;
  `shortest_path`'s time is unchanged.

- **Closeness does less work per search, and none for isolated nodes**
  (URSA-82). Its 64-source passes are cut from the nodes that have an
  edge, where a graph of mostly isolated nodes left most of each pass
  idle; a level's discoveries are counted in bit planes, not one bit at a
  time; a node's two state words sit side by side; and scratch comes from
  a pool of at most one per thread, where each piece of the parallel loop
  allocated 16 bytes per node. Betweenness runs over the nodes that have
  an edge too, when most have none. Every score is the same bit for bit.
  Not timed here.

- **The index build writes its arrays as they lie** (URSA-72). The stored
  index and the build's spill of sources were written a value at a time;
  on a little-endian machine an array's bytes are already the file's, and
  are written in large pieces. The transposes and the relabel merge their
  per-thread counts in parallel, where they looped over threads times
  nodes on one core. The index and its file are the same bytes. Not timed
  here.

- **The index build says its phases** (URSA-39). With
  `SET ursa.notices = 'all'`, a build says, besides its total, how long it
  read and interned the edges (and how much of that was interning, the
  rest waiting for rows), how long the relabel and the adjacency took (and
  how much of that was writing edge rows to the temporary directory), the
  compression if any, and renumbering the ids. The file is written after,
  in the background, and is not in these times.

- The notice that an index is stored says "about 2.3 GiB **if** an
  algorithm adds the reverse adjacency", where it said "once": PageRank
  and connected components no longer add one. Label propagation, triangles
  and clustering, betweenness, in-degree and a search in direction `in` or
  `both` still do.

- **Triangles after PageRank hold more memory than in 0.14.0**, though
  the kernel is unchanged apart from its 64-bit counts. `triangle_count`
  reads the reverse adjacency to build its undirected view. In 0.14.0 a
  PageRank before it had stored one, read from the file; now none is
  stored, so triangles transpose the edges for their own build, in memory:
  2.91 GB against 2.50 GB on 95.7M edges, 29.4 GB against 25.8 GB on the
  full Bluesky graph. A query that builds and stores the reverse adjacency
  first (label propagation, in-degree) brings it back to the file. Building
  the undirected view without a transpose is URSA-43.

- **Louvain runs in parallel on a large graph, unless told not to**
  (behaviour change). `louvain(g)` on a graph of 10 million edges or more
  now moves its nodes in parallel sub-rounds, as `parallel => true` did;
  `parallel => false` gives the serial run's communities, and a smaller
  graph is serial as before. `parallel` is `NULL` by default, which means
  this choice; it follows the graph's edge count alone, never the thread
  count, so a graph's communities are the same on every machine. On the
  full Bluesky graph (2.42B edges, 16 cores) the parallel run takes
  2.8 min where the serial one takes 22.8, with slightly higher modularity
  (0.6321 against 0.6313); on 95.7M edges, 5.0 s against 11.9.
  **A large graph's default communities differ from 0.14.0's.** In Python,
  `ur.louvain(parallel=None)` is the same default. With
  `ursa.notices = 'all'` the run says when it made this choice. Label
  propagation's `parallel` is unchanged: `false` unless asked.

## [0.14.0] — 2026-12-01

### Highlights

- **The parallel kernels use every core again** (#574). 0.13.0's in-degree
  relabel left one or two threads with most of the edges (PageRank on the
  full Bluesky graph: 101.9 s became 329 s). On a 32M-edge R-MAT graph with
  4 threads, PageRank now takes 2.3 s instead of 6.0 s and strong
  components 0.76 s instead of 1.6 s, with the same results.
- **An opt-in compressed index: `SET ursa.index_layout = 'compressed'`**
  (#567). Each node's neighbours are stored as varint gaps: a 64M-edge
  R-MAT index takes 337 MiB instead of 552, with the same results. The
  plain layout stays the default.
- **The Ursa Console in `ursa serve`** (URSA-1 to URSA-23). 0.13.0's SQL
  editor, Catalog and Sources panels are joined by result tabs (table,
  Graph view, plan, export), History and the Inspector.
- **Ursa's home is https://ursagraph.dev** (#575, #576): install with
  `curl -fsSL https://ursagraph.dev/install.sh | sh` (or
  `irm https://ursagraph.dev/install.ps1 | iex` on Windows), and read the
  one docs site at https://ursagraph.dev/docs/.
- **Louvain diagnostics** (#573): `SET ursa.relabel = false` builds an index
  without the in-degree relabel, to compare the two, and at
  `SET ursa.notices = 'all'` `louvain` reports each level's work and time.

### Added

- **A design system: `ursa-design/`.** The colours, type and shared pieces
  for https://ursagraph.dev, its docs and Ursa Shell, as a package the site
  and the shell can take as a local dependency. Two palettes on their own
  axis, `data-palette="night"` (purple, the default) and `"borealis"`
  (navy, mint and sky), each in light and dark mode through the existing
  `data-theme`; components use role tokens (`--ursa-bg`, `--ursa-primary`,
  `--ursa-link`, ...) and work in all four. Geist and Geist Mono are
  self-hosted, and Geist Mono's own box-drawing glyphs line up result
  tables. Also the landing page's Shell beacon (a sweep and a twinkling
  star, still under reduced motion) and the halftone sweep motif on a
  canvas. `tokens.css` is generated from `src/tokens.js`, and `bun test`
  checks that it is current and that every text role meets WCAG AA in every
  palette and mode (`design.yml`). Nothing uses it yet; the pages adopt it
  next.

- **SQL first: a new README, landing page and one docs site.** The README
  and `ursa-cli`'s crates.io README lead with the `ursa` binary: the install
  one-liners, a first query whose output is checked by the docs test (which
  now covers both READMEs), what Ursa does, and its status. The landing page
  at https://ursagraph.dev adds the Windows installer and the project's
  status. The docs at https://ursagraph.dev/docs/ are now the only copy:
  what `docs/sql/` had that the site lacked (`ursa serve`, memory-mapped
  index loading, `ursa.relabel`, parallel path search) was ported, and
  `docs/sql/`, the Python docs and the Zensical build were removed.
  `cldixon.github.io/ursa` now serves only the installers and a redirect.
  The Python library, `ursa-graph`, is on hold; its README is
  `python/README.md`.

- **Ursa has a home: https://ursagraph.dev.** The website (`site/`: the
  landing page and the docs at `/docs/`) is served there, and Ursa Shell at
  https://shell.ursagraph.dev. The installers moved to the site
  (`site/public/install.sh`, `install.ps1`), so the one-liners are
  `curl -fsSL https://ursagraph.dev/install.sh | sh` and
  `irm https://ursagraph.dev/install.ps1 | iex`; the old
  `cldixon.github.io/ursa` URLs still serve them. The site deploys from main
  (`site-deploy.yml`). `ursa --help`, the shell's `.help` and the installers
  link to https://ursagraph.dev/docs/, and the published crates name
  https://ursagraph.dev as their homepage.

- **Louvain diagnostics: `SET ursa.relabel = false` and per-level
  notices.** An internal switch builds a graph's index with its nodes in
  first-seen order instead of numbered by in-degree (#172), cached and
  stored under its own key, to A/B the relabel; and at `SET ursa.notices =
  'all'`, `louvain` says, per level, its nodes and edges, the local moving's
  visits, moves and sweeps, the modularity gained, and the time of local
  moving and of aggregation. Default output is unchanged.

- **The Ursa Shell deploys from GitHub Actions** (`shell-deploy.yml`). After
  the shell's e2e passes on a push to main, that commit's engine is uploaded,
  the Worker deployed with `cf`, and the e2e suite run against the live site;
  or by hand, optionally with the datasets. Each pull request that changes
  the shell gets a preview URL (`shell-preview.yml`): a preview version of the
  Worker, not deployed, at `pr-<number>-ursa-shell.cl-dixon.workers.dev`,
  linked in a comment on the PR.

- **The console's e2e suites run in CI** (URSA-18). `web/tests/console-all.ts`
  (`bun run test:console-all`) runs the console, editor, panels, history
  and inspector suites in turn, each with its own `ursa serve`, prints a summary and fails if any
  check does. `shell-e2e.yml` runs it in a third leg, "Ursa Console (browser
  e2e over ursa serve)", built as the shell's socket leg is and sharing its
  caches, on the same paths, and keeps the console's screenshots, light and
  dark, as the `console-e2e` artifact on every run.
- **The console's Inspector panel** (URSA-23, `design/console.md` §6).
  Selecting a node or an edge in a result's Graph view shows it in the
  Inspector: its label, degree, the row or rows behind it, and the graph
  inspector's buttons (expand, hide, pin, path from here), whose steps show
  in History. It is the graph pane's own inspector, docked: `createPane`
  takes an `inspector` element to put it in instead of floating it over the
  view (the web shell passes none, so its inspector is unchanged).
  Selecting a row of a result's table (click a cell, or move with the
  keyboard) marks it and shows the whole row, one field per line, long
  values in full. With nothing selected the panel says what to select.
  It is reachable by the keyboard and announces what it shows politely.
  `tests/console-inspector.ts` tests it, the fifth suite of
  `test:console-all`.
- **The console's History panel** (URSA-17, `design/console.md` §6, §9).
  History lists what ran in the session: each query, statement and graph
  step, with who ran it (`hello`'s `client`), when, how long it took, and
  its rows, nodes or error. Graph steps (a double-click's `.expand 33`) show
  as they happen, grouped under their drawing, and a drawing under the
  query it drew. Choosing an entry shows its result's tab again (a step's:
  its Graph view), or offers to run it again or put it in the editor; Copy
  as SQL copies the history as a script the shell replays, as its share link
  keeps one. The list is the session's, so a second tab on the shared
  session, and later an agent (paired mode), sees the same entries, live.
  It is a labelled list with one Tab stop and the arrow keys, and new
  entries are announced politely. The graph pane's commands now go to
  History; the Results panel's Steps list under the graph shows only
  without it. `tests/console-history.ts` tests it over `ursa serve`.
- **Session protocol: the `activity` event and the `history` op**
  (URSA-17). After each request that runs something (`query`, a statement
  `feed` completes, `sources.attach`, `graph.open`, `graph.explore`,
  `graph.find`), the session sends every client attached to it `{"event":
  "activity", id, at, client, op, summary, ms, result?, rows?, drawing?,
  nodes?, edges?, error?}`, cancelled requests included, and keeps the
  last 500 entries for `history {limit?}`, which a client that joins late
  reads. `drawing` numbers the drawings, so a client can group graph steps
  under theirs. On `ursa serve`'s shared session each request is named by
  its own connection's client (`Session::set_client`). The browser demo's
  worker sends them too.
- **The console's result tabs** (URSA-14, `design/console.md` §6). Each
  result the console runs opens in a tab of its own, labelled with its
  statement and row count (the ARIA tabs pattern; Delete or × closes it and
  frees the result with `close`). A tab shows its result as a table: Arrow
  decoded in the page, paged with `fetch` and drawn a screenful at a time,
  so 100,000 rows scroll smoothly; each header names its column's type and
  `ursa.*` role; numbers right-aligned, NULL dimmed as the shell shows it,
  long text cut short with its whole value on hover and focus; a header
  sorts the loaded rows (and says so); a cell or a range copies as
  tab-separated text. A result whose columns make a graph has a Graph view,
  drawn with `graph.open {result}` in the page's one graph pane, whose
  commands (a double-click's `.expand 33`) go to a sink History will take
  (`results.setCommandsSink`), listed under the graph until then. A Plan
  view shows `explain`, and Export downloads CSV, Parquet, JSON or Arrow. A
  result the session has dropped (`not_found`) offers Run again. A
  statement with no columns says its notices instead of opening a tab.
  `ursaConsole.run(sql)` runs SQL into the panel; the editor (URSA-13)
  calls it.
- **Session protocol: `query` says how its result is a graph, and
  `explain {sql}`** (URSA-14). `query`'s reply has `graph`, the rule
  `graph.open` would draw the result by (`nodes`, `edges`, `path`, `rings`,
  `pattern`), read from its columns (`ursa_engine::graph::view::rules::rule_of`),
  or `null`. `explain` gives the plan of the last statement, logical then
  physical, as text, and runs nothing.

- **Opt-in compressed adjacency: `SET ursa.index_layout = 'compressed'`**
  (#173, part of #155). A graph index can now be built in a compressed
  layout: each node's neighbours sorted and stored as the gaps between them,
  each gap a byte-aligned varint (`ursa_core::packed`). The plain layout
  stays the default and is unchanged. In `ursa-core` the layout sits behind
  the `Adjacency` seam (`Adjacency::packed`, `Topology::compressed`): every
  kernel and the engine read neighbours through `for_each_neighbor`,
  `for_each_neighbor_row`, `any_neighbor`, a `NeighborCursor` (the
  depth-first searches) or `neighbors_in` (a per-thread decode into a
  scratch buffer), so nothing reads `targets` directly any more. The slot
  offsets are kept beside the byte offsets, so a node's degree and its edge
  ids are read without decoding. The plain layout's loops are the same code
  as before; a compressed segment is decoded out of line.
  - **Edge ids** follow the sorted order: within a segment, the rows by
    `(target, row)`, and `(source, row)` in the in-adjacency. They are still
    built only when a query reads them (#170): the engine spills the rows'
    targets as well as their sources (4 B an edge more on disk), and the ids
    are rebuilt from both (`EdgeIds`' new sorted rebuild), or, in the
    in-adjacency, transposed from the out-adjacency's.
  - **The in-adjacency** is transposed compressed, straight from the
    compressed out-adjacency: reading the out-segments in node order leaves
    each in-segment sorted already. The undirected view (triangles,
    clustering, `direction => 'both'`) stays plain, as before.
  - **A path search** (`GRAPH_TABLE` with a quantifier) puts each node's
    steps back in edge-row order, so it finds the same paths, in the same
    order, on either layout.
  - **The cache and the store key an index by its layout**, so after a `SET`
    the next query builds (or loads) the other layout, and the first stays
    cached. A build notice says `built the compressed index for g …`.
  - **Stored index format version 6.** A compressed index stores its byte
    offsets and bytes (sections 14 and 15; 16 and 17 in the in-adjacency's
    chunk) in place of its targets. Edge ids that are the identity (rows
    grouped by source, #155) are left out of every version 6 file, plain or
    compressed, and read back as the identity: an index of karate stores in
    2.7 KiB instead of 3.0. Versions 2 to 5 are still read; a writable
    database rewrites them as version 6.

  **Results are the same on both layouts.**
  `ursa-core/tests/compressed_layout.rs` runs 44 kernel calls (PageRank,
  weak and strong components, BFS, `hop`, shortest paths, triangles,
  clustering, Louvain, label propagation, closeness, betweenness, degree,
  neighbour aggregates, random walks, induced edges, the weighted symmetric
  view; plain, weighted and masked) on 1 and 4 threads, over unsorted and
  sorted rows, both node orders and sizes on both sides of the parallel
  thresholds:
  - bit for bit against the plain layout with its segments sorted the same
    way (`Topology::with_sorted_segments`), with the edge ids built eagerly
    and late;
  - against the default plain layout, bit for bit wherever the result does
    not depend on the order of a node's neighbours (all of the above but
    what follows; `hop`'s rows compared in node order). PageRank and
    betweenness sum in neighbour order, so they are checked within a
    relative 1e-9; a shortest path is checked to be one of the same length
    and ends; a random walk, which picks a neighbour by its place, only
    against the sorted layout.
  - `ursa-sql/tests/compressed_index.rs` runs the same through SQL on two
    sessions, plain and compressed, on a 100,000-edge graph (relabelled and
    spilled) and two small ones: components, `hop`, triangles, Louvain and
    label propagation (serial, parallel, weighted), closeness, degree,
    shortest-path lengths and costs, and `GRAPH_TABLE` (`ANY SHORTEST`,
    `ALL SHORTEST`, `SHORTEST 3`, quantified edges) give the same rows,
    `element_id(p)` paths included; PageRank and betweenness within 1e-9.

  **Measured** with `ursa-core/examples/compressed_layout.rs`: the index
  built as the engine builds it (in-degree relabel, edge rows spilled), on
  a 4-core machine shared with other builds, best of two runs. "R-MAT" is
  Graph500 R-MAT with `edges / 16` node slots; "sorted" is the same edges
  with node ids shuffled and rows sorted by source (the shape of an
  anonymised export). Bytes per edge, each direction:

  | graph | targets | adjacency with offsets | index, both directions |
  |---|---:|---:|---:|
  | R-MAT / sorted 16M | 4 → 1.56 | 4.52 → 2.61 | 138 → 80 MiB |
  | R-MAT / sorted 64M | 4 → 1.71 | 4.52 → 2.76 | 552 → 337 MiB |

  The offsets cost 16 B a node in the compressed layout (slot and byte
  offsets) against 8. Peak resident memory (process, input edge list
  included) after the transpose at 64M: 990 → 708 MiB (R-MAT), 990 → 773
  MiB (sorted); during each kernel, 90 to 215 MiB less at 64M. The build
  peak is unchanged (865 / 944 MiB at 64M: the edge list and the plain CSR,
  which is encoded in place). Build time: 0.51 → 1.35 s (R-MAT 64M), 0.40
  → 1.30 s (sorted 64M), 0.12 → 0.35 s at 16M.

  Kernel wall time, plain → compressed (s), 4 threads:

  | kernel | R-MAT 16M | sorted 16M | R-MAT 64M | sorted 64M |
  |---|---|---|---|---|
  | transpose | 0.20 → 0.15 | 0.12 → 0.14 | 1.13 → 0.80 | 0.59 → 0.80 |
  | PageRank (20 iterations) | 1.23 → 1.32 | 1.18 → 1.31 | 7.25 → 7.51 | 7.07 → 7.39 |
  | weak components | 0.13 → 0.21 | 0.14 → 0.23 | 0.63 → 0.96 | 0.66 → 1.03 |
  | strong components | 0.30 → 0.27 | 0.31 → 0.29 | 1.61 → 1.35 | 1.63 → 1.51 |
  | `hop` (2, from the hub) | 0.029 → 0.024 | 0.025 → 0.025 | 0.10 → 0.11 | 0.12 → 0.11 |
  | BFS (both directions) | 0.018 → 0.017 | 0.017 → 0.018 | 0.072 → 0.063 | 0.075 → 0.078 |
  | triangles | 2.92 → 2.92 | 2.90 → 2.93 | 16.4 → 16.5 | 17.0 → 16.8 |
  | Louvain (serial) | 2.76 → 2.82 | 2.82 → 2.88 | 14.1 → 13.8 | 14.0 → 14.0 |
  | label propagation | 1.17 → 1.39 | 1.14 → 1.30 | 6.18 → 6.35 | 6.21 → 6.32 |
  | betweenness (32 sources) | 2.54 → 2.46 | 2.10 → 2.24 | 11.0 → 10.8 | 12.9 → 13.0 |

  Closeness at 1M edges: 3.96 → 4.69 s (R-MAT), 3.90 → 4.77 s (sorted). So
  the decode costs weak components about 1.5 times the time (union-find
  over every edge, little work per neighbour), label propagation and
  closeness up to 1.2 times, PageRank 4 to 11%, and the rest nothing
  measurable; the compressed transpose is faster on R-MAT and slower on the
  sorted graph. The default layout is not slower: against `main` the plain
  layout's times are within the machine's noise (a few percent either way,
  the same result hashes).

  Follow-ups: the undirected view and the symmetric view (`direction =>
  'both'`) are still plain; the compressed build could encode from the
  counting sort's chunks without the plain copy; and the Python library
  (on hold) builds plain indexes only.

### Changed

- **SQL: an edge with a NULL source or destination is not part of the graph,
  on every path** (behaviour change, #336). One rule now holds with or
  without a vertex table, as DuckPGQ's inner join and #311's vertex keys
  have it: such an edge is dropped and counted in `describe`'s
  `n_dropped_edges`, with the edges to no vertex key, and neither of its
  ends is a node by it. The index build drops it in one place
  (`ursa_core::EdgeInterner::dropping_nulls`, used by every SQL build), and
  `g.nodes` leaves out the ends of such edges, so the algorithms, `hop`,
  `shortest_path`, path searches and `GRAPH_TABLE` through the index or as
  joins all see the same edges and nodes. `ursa-sql/tests/null_endpoints.rs`
  runs every path on one graph (integer and string keys, with and without
  a vertex table), and `tests/conformance/sqlpgq/null_endpoints.slt` holds
  the standard's cases. The Python library is unchanged: a NULL endpoint is
  still an error unless `on_null="drop"`. What changes, on a graph **without
  a vertex table** whose edge table has a NULL endpoint:
  - **The algorithms, `hop`, `shortest_path`, `describe`, `GRAPH_TABLE` with
    a bound node and `GRAPH_TABLE` path searches no longer fail** with
    "graph 'g': an edge has a null source or destination; filter those rows
    out …". They leave the edge out, and `describe(g)`'s `n_dropped_edges`
    counts it (it was always 0 without a vertex table).
  - **`g.nodes` and `GRAPH_TABLE (g MATCH (x) …)` no longer list a value
    that is only the other end of a NULL-ended edge** (wrong answer: they
    listed it as a node, while no edge pattern could reach it and the
    algorithms refused the graph). `hop(g, seeds => [x])` from such a value
    is refused as it is for any value that is no node.
  - `GRAPH_TABLE` planned as joins (`(a)-[e]->(b)`, `-[e]-`) already left
    the edge out, and a graph with a vertex table already dropped and
    counted it: their answers do not change. A NULL vertex key is still
    refused by every path (#411).

### Fixed

- **Parallel kernels use every core again after the in-degree relabel**
  (round 6, R1 and R4). #541 numbers the nodes by in-degree, so the heavy
  nodes sit together at the low ids, and per-node loops that rayon split by
  node count gave one or two threads most of the edges (PageRank on the
  full Bluesky graph: 101.9 s at 8.9 cores became 329 s at 2.1). Those
  loops now run over blocks of nodes of about equal degree, several per
  thread: PageRank (plain, weighted, compressed and compact), strong and
  weak components, the parallel BFS level, neighbour aggregates, the
  symmetric views, triangles' forward lists, the transpose's segment sort
  and the scan for linked nodes. The canonical component labels and
  `describe`'s component count, serial passes over every node, are
  parallel. Results are bit for bit the same. On a 32M-edge R-MAT graph,
  relabelled, 4 threads: PageRank 6.0 s at 1.4 cores to 2.3 s at 3.6,
  strong components 1.6 s to 0.76 s.

- **Web shell: bold and italic text is spaced as the rest, wherever the
  fonts load late** (URSA-18). The page waited for IBM Plex Mono's regular
  face before opening the terminal, but not its bold or italic. xterm's DOM
  renderer measures each character once per face and keeps the width, so a
  bold character first drawn while the bold face was still loading (the
  prompt's `memory U`) kept a fallback font's width after it loaded: on a
  machine whose fallback measures differently, those characters were drawn
  in spans of their own with letter-spacing, out of line, and a later
  `.tables` broke apart at its `e`. That is how the console's editor suite
  failed on CI ("each kind looks as the shell's terminal draws it": no
  `command`), and it reproduces locally with a fallback font of another
  width. The page now loads the bold and italic faces first too.
  `tests/console-editor.ts` reads the shell's colours once its highlighter
  has answered and the terminal has drawn them, not after a fixed 200 ms;
  `tests/console-results.ts` reads the PageRank grid once its first rows are
  drawn (a frame after its tab), not as the tab appears.
- **Console: the editor's Tab takes a completion list just opened, and a
  dot-command inserted as a statement gets no `;`** (URSA-21). CodeMirror's
  `acceptCompletion` declines for 75 ms after the list opens (its
  `interactionDelay`, so that Enter pressed as a list appears makes a new
  line), and a Tab pressed in that window fell through to indenting the
  line: `tests/console-editor.ts` failed at "Tab accepts it" whenever it
  pressed Tab that soon. Tab now takes the list whenever it is shown, as
  soon as CodeMirror allows, unless the text, the cursor or the list changes
  first. `ursaConsole.editor.insert(".graph karate", {statement: true})`
  gave `.graph karate;`; a dot-command now gets no `;` (the Catalog panel's
  graphs).
- **`ursa serve`: `cancel`'s reply always comes before its target's
  `cancelled`.** The server told the target to stop before handing `cancel`'s
  own reply to the writer, so the target's `cancelled` could be written first
  (`ursa-server/tests/protocol.rs`, `cancel_stops_a_running_request`, failed in
  CI). The reply is now queued first, as the protocol says.
- **`ursa serve` no longer panics on Ctrl+C** (URSA-22). It sometimes
  exited 101 (a panic: `JoinHandle polled after completion`) instead of
  stopping with "Stopping.": when a listener ended between the two polls of
  the shutdown's `select!`, which raced "asked to stop" against "a
  listener ended", the listener's task was then awaited a second time.
  `ursa-server` now keeps its listeners in a `JoinSet`, which hands each
  result over once. `ursa serve` also installs its Ctrl+C handler first, so
  a Ctrl+C while it starts stops it as soon as it listens rather than
  ending it by SIGINT's default, and its own messages no longer panic on a
  closed stdout (which left the server running after Ctrl+C). The test of
  Ctrl+C now shows the server's stderr when it fails, and new tests stop
  the server 50 times each right after its link and during a running
  request, and 100 times in process (`ursa-server/tests/protocol.rs`).

### Security

- **`ursa serve` keeps its token off the command line** (URSA-20,
  `design/console.md` §5). It opened the browser with `open`, `xdg-open` or
  `cmd /C start` and the link, token and all, so while that ran any user of
  the machine could read the token in `ps`. It now writes a page that
  redirects to the link, `open.html` in a new directory in the temporary
  directory (mode 0700 and the file 0600 on Unix; `%TEMP%`, the user's own,
  on Windows), opens that file instead, and removes it when the server
  stops, as Jupyter does. The page still gets its cookie the first time it
  is opened. The printed link keeps the token, for copying; `--no-open` is
  unchanged.

## [0.13.0] — 2026-11-26

### Added

- **A spike: the graph view's layout on threads in the browser** (#503).
  Nothing in the release changes. `spikes/viz-threads` builds `ursa-viz`'s
  layout twice from one source, unthreaded on stable and threaded on a
  pinned nightly (`+atomics`, a rebuilt `std`), and runs the threaded one on a
  pool of Web Workers over one shared `WebAssembly.Memory`. On four cores in
  Chromium the layout is 2.0 to 2.3 times faster, with the same bits as the
  unthreaded build at every thread count, for 33 KB more gzipped and about
  25 ms more start-up. The report and its recommendation (yes, as an
  optional build) are `design/threaded-layout-spike.md`. A CI job of its
  own, `Threaded layout spike`, runs the determinism check when the spike
  changes.
- **Web shell: `GROUP BY` draws a graph as its groups, and a group opens in
  place** (#499). `.graph karate GROUP BY club` draws a disc for each club
  and the ties between the clubs, counted; `.graph rmat GROUP BY louvain`
  draws a million edges as their communities, within a quarter of a second
  of the algorithm's result. What groups the nodes is a column of `NODES
  (query)`, of the result's rows or of the graph's vertex tables, `degree`,
  or an algorithm, found as `COLOR BY` finds it. A disc's area is its share
  of the nodes, an edge's width its count, and each says its number; more
  than 2,000 groups are the 2,000 largest and one "other". A double-click on
  a disc (or `.expand group:N`) adds the group's members and the edges among
  the members of the open groups (`induced_edges`), laid out inside the
  disc; `.collapse group:N` closes it, and `.undo` takes the members away.
  After a query, `GROUP BY` is the clause when the query is in parentheses.
  `ursa_engine::graph::view` has a `groups` module, `Style::group`,
  `GraphView::groups` and `Session::grouped`; `ursa-viz`'s level scene draws
  open discs and points (`LevelScene::set_kinds`), and a view's fit can
  leave room for discs (`View::set_fit_padding`).
- **`ursa serve [DIR]`: the shell in a browser tab, over a local WebSocket
  to the native engine** (URSA-3, `design/console.md` §5; ursa-cli's
  non-default `serve` feature, over the new crate `ursa-server`). It prints
  a link with a one-time token and serves the shell's page, which talks to a
  native session (`web/public/socket-transport.js`) with the same protocol
  the browser demo speaks to its wasm worker. Each tab gets a session of its
  own (`hello {session: "new"}`, as the shell asks), or attaches to the
  server's one shared session (`"shared"`, the default). `cancel {target}` stops a running request with
  DataFusion's cancellation, and a closed tab cancels its own; Ctrl+C stops
  the server gracefully. It listens on `127.0.0.1` and `::1` only; the token
  becomes an `HttpOnly`, `SameSite=Strict` cookie, which the WebSocket and
  the served directory's files (`/data/`, with byte ranges read from the
  file) need; every request's `Host`, and every WebSocket's `Origin`, must
  be the server's own; and every response has the deploy's security
  headers. The page's files come from `--assets DIR` (a `web/dist`), or are
  built in with `rust-embed` (`serve-embed`, from a checkout). `ursa-server`
  is published with the other crates, before `ursa-cli`. Release binaries
  do not have `serve` yet.
- **The shell's e2e suite runs in CI over both transports** (URSA-5).
  `.github/workflows/shell-e2e.yml` runs a second leg, "Ursa Shell (browser
  e2e over ursa serve)", beside the worker one: it builds `ursa-cli
  --features serve` (debug) and runs `web/scripts/e2e-serve.ts`, on the same
  triggers plus changes to `ursa-server` and `ursa-cli/src/serve.rs`. The
  socket run skips exactly the suite's 6 browser-only checks, which the suite
  now lists and holds it to: a run that skips any other check fails.
- **SQL: DuckPGQ's algorithm names, and errors that point to the standard
  form** (#298, #300). Each was an error before, so no query that ran
  changes.
  - `weakly_connected_component(pg, Student, know)` runs
    `connected_components(mode => 'weak')` and returns DuckPGQ's column,
    `componentid` (unquoted names fold to lower case, so DuckPGQ's
    `componentId` finds it); `local_clustering_coefficient(pg, Student,
    know)` runs `clustering_coefficient` and returns
    `local_clustering_coefficient`. They take DuckPGQ's positional (graph,
    vertex table, edge table) form, the implied pair on a graph of one edge
    table, the named parameters of the function they run (not `mode`, which
    the name fixes), and work inside `algorithms()`. Values stay NetworkX's.
  - `ursa_functions()` lists them as rows of their own, after `algorithms`,
    and has two new columns: `same_as`, the Ursa function a DuckPGQ name
    runs, and `duckpgq`, true for the three functions DuckPGQ has by name
    (`pagerank` too). They are other systems' spellings; Ursa keeps no old
    names of its own. The function reference shows them.
  - DuckPGQ's scalar path functions (`iterativelength`, `shortestpath`,
    `reachability`, `cheapest_path_length`) say to use `GRAPH_TABLE … ANY
    SHORTEST` or `shortest_path()`.
  - A statement that starts with `MATCH` (Cypher, GQL) says to write
    `SELECT * FROM GRAPH_TABLE (g MATCH … COLUMNS (…))`. `FROM g`, a graph
    read as a table, says to read `g.nodes` or `g.edges` (or the vertex and
    edge tables, on a graph of several), use `GRAPH_TABLE`, or call a graph
    function; `FROM g.nodes` on a graph of several vertex tables says why
    there is none. A graph function named as a column of a vertex table
    (`SELECT id, pagerank FROM Student`) names the pair in the join it
    suggests: `JOIN pagerank(pg, student, know) USING (id)`.
    `pagerank(pg, vertex => Student, edge => know)` says the pair is
    positional.
  - Docs: a "Coming from SQL/PGQ or DuckPGQ" page (what runs unchanged,
    what differs, Ursa's extensions, the numeric differences from DuckPGQ,
    and how to translate), and a section in the agent skill. The
    conformance suite has a `duckpgq/` directory for DuckPGQ's algorithm
    calls, and DuckPGQ's PageRank values are on its known differences.

- **The console's Catalog and Sources panels** (URSA-15, URSA-16,
  `design/console.md` §6). The Catalog is a tree of the session's
  databases, schemas, tables and views (marked by kind) and their columns
  with types, and a section for property graphs with their vertex and edge
  tables. It follows the session as it changes, from any tab or agent on
  it, keeping what was open and the scroll; it has a filter and the ARIA
  tree's keys. Choosing a table puts `SELECT * FROM … LIMIT 100` in the
  editor; a graph, `.graph <name>`. Sources lists the session's root (`ursa
  serve DIR`) with each file's format and size, browses into folders, and
  browses buckets added by their `s3://`, `gs://` or `az://` prefix (kept
  per server). Choosing a file puts its query in the editor and runs it; a
  `.ursa` file can be attached. Errors, such as a bucket's missing
  credentials, show in the panel. Without the `sources` capability (the
  browser demo) the panel says so. `tests/console-panels.ts` tests both
  over `ursa serve`. The console's `session.onEvent` now also reaches the
  connection being opened, so a panel that listens while the page connects
  hears its first events.

- **The console's SQL editor** (URSA-13, `design/console.md` §6):
  CodeMirror 6 in the Editor panel. Its SQL is coloured by the session's
  `highlight`, so it looks exactly as the shell's terminal colours it, in
  light and dark, and completed by its `complete`: tables, views, columns
  (after `t.` too), graphs, functions, keywords and dot-commands, each with
  its kind and detail. Ctrl/Cmd+Enter runs the statement at the cursor, or
  the selection; Shift+Ctrl/Cmd+Enter runs every statement in turn and stops
  at the first error. The statement running is marked, and the status bar's
  Cancel stops it. An error shows at its statement: a squiggle under what it
  names (or where the parser stopped) and the message with the engine's hint.
  Dot-commands run through `feed`, as the shell's do. The text is kept across
  a reload, per server port. Tab indents and accepts a completion; Esc then
  Tab leaves the editor. Other panels put SQL in it with
  `ursaConsole.editor.insert(text, {statement, run})`. CodeMirror's packages
  (MIT) are pinned and bundled into `vendor/codemirror.mjs`, with their
  licences; the build refuses one that isn't MIT. `tests/console-editor.ts`
  tests it over `ursa serve`.

- **The Ursa Console's page: `ursa serve`'s link opens it** (URSA-12,
  `design/console.md` §6). At `/console/`, with the shell still at `/`: a
  sources and catalog column, the editor over the result tabs, and the
  inspector over History, each panel an empty mount point labelled with the
  issue that fills it. The columns and panels resize (drag a splitter, or
  focus it and use the arrow keys), fold, and become drawers under 1024px;
  skip links, F6 between panels and a visible focus ring keep it keyboard
  reachable; light and dark come from the shell's tokens. The status bar
  shows the connection (to the shared session, reconnecting when the server
  goes, and saying when it was restarted with a new link), the engine's
  version, the session's root, and the request running with a Cancel button
  (`cancel {target}`, through `engine-client.js`'s new `cancel(reply)`).
  `bun run build` builds it into `web/dist-console/`, never into the
  deployed `web/dist/`; `ursa serve` serves both (`--assets` may be
  repeated) and builds both in with `serve-embed`. The graph pane's styles
  move from `style.css` into `graph-pane.css`, which the shell links; the
  shell looks and behaves as before.
- **`ursa serve` in the release binaries, with a database file,
  `--read-only` and `--no-open`** (URSA-4, `design/console.md` §5). The
  release and nightly binaries have `ursa serve` with its page built in
  (`serve-embed`: `cli-build.yml` builds the page once, with `bun
  scripts/build.ts --no-engine`, and every platform embeds it); the crates
  on crates.io still have no page. `ursa serve club.ursa` opens the
  database in every session as `ursa club.ursa` does, rooted in its
  directory; `ursa serve DIR` roots the sessions in DIR (relative paths,
  `.read`, `ATTACH` and writes resolve under it), and with neither the
  session is in memory, in the current directory: the server no longer
  changes the process's working directory. It opens its link in the
  default browser unless `--no-open`, on port 4280 or the next free one.
  `--read-only` writes no files, for pairing with an agent: `COPY … TO`,
  `INSERT INTO` a table of files, `.output`, `.once`, `ATTACH` of a
  database that does not exist, and what changes the database (opened
  read-only) are refused by the engine (`ursa_engine::paths::set_read_only`,
  `ursa_shell::session::Options::read_only`). The shell's page keeps
  `COPY … TO 'name'` in memory, as in the browser demo; the shared session
  (the console's) writes it to disk under the root. `web/scripts/build.ts
  --no-engine` builds the page without the wasm engine. The Linux x86_64
  release binary grows from 147.2 MB to 169.6 MB (115 to 132 MB stripped;
  its archive from 40.9 to 47.0 MB): 18.7 MB for the server, 3.7 MB for the
  page.

### Changed

- **Edge ids are built only when a query reads them** (#170, part of
  #155). `edge_ids`, the original row of each CSR slot, is 4 B an edge in
  each built direction, and only a weight, an edge mask or an edge's row
  reads it. It is now an `ursa_core::EdgeIds`, which builds itself on first
  read and keeps what it built: from the identity when the rows are already
  grouped by source (no source needed, #155), or from the rows' sources read
  back (`RowSource`; the SQL engine writes them to an unlinked temporary
  file in `TMPDIR`, `SpilledRows`, 4 B an edge, for an index of 65,536 edges
  or more). Kernels branch once per call: PageRank, components, BFS/`hop`,
  Louvain, label propagation, triangles, closeness, betweenness and degree
  without a mask or weight read neighbours alone.

  The in-adjacency is built without any edge ids: the first in-direction
  kernel streams the spilled sources once and reads each row's target off
  the out-adjacency, then a stable counting sort by target leaves every
  in-segment in row order, as before (`transpose_rows`). Its own ids are
  built the same way when first read. The undirected view (triangles,
  clustering) transposes in slot order for its build alone, as only the set
  of neighbours matters there: it reads no spill and keeps no in-adjacency.
  Storing an index writes the ids without keeping them, and stored files are
  unchanged (still version 5).

  When the spill cannot be written (no temporary directory, or no room in
  it), the index keeps its ids in memory, as before, and the session gets a
  notice (`could not write the index's edge rows to …; its edge ids are kept
  in memory (…)`); the query goes on. What a failed write wrote is freed at
  once, as the file is unlinked when it is created.

  Results are byte-identical: `ursa-core/tests/lazy_edge_ids.rs` runs every
  kernel, plain, weighted and masked, over eager, in-memory and spilled ids
  (sorted and unsorted rows, both node orders), checks that no plain kernel
  builds them in either direction, and counts the spill's reads: none for
  out-direction kernels and the undirected view, one stream for the first
  transpose. R-MAT, built as the engine builds it (in-degree relabel), 4
  threads, `ursa-core/examples/edge_ids_memory.rs`, eager → late; resident
  memory after the kernel and peak RSS both include the 8 B/edge edge list
  the build is given:

  | R-MAT 64M | resident after | peak RSS | build + kernel |
  |---|---|---|---|
  | index only | 569 → 325 MiB | 1108 → 865 MiB | 1.4 → 1.0 s |
  | PageRank (20 iterations) | 1165 → 614 MiB | 1254 → 975 MiB | 1.4 + 12.0 → 1.0 + 11.3 s |
  | BFS (both directions) | 1174 → 624 MiB | 1177 → 992 MiB | 1.0 + 1.4 → 0.7 + 2.1 s |
  | components (weak) | 610 → 369 MiB | 1106 → 863 MiB | 1.1 + 1.0 → 0.8 + 1.0 s |
  | `hop` (2, from the hub) | 588 → 344 MiB | 1106 → 863 MiB | 1.1 + 0.22 → 0.8 + 0.23 s |
  | Louvain (serial) | 615 → 369 MiB | 1335 → 1096 MiB | 1.1 + 13.9 → 0.8 + 14.2 s |
  | weighted PageRank | 1156 → 1185 MiB | 1733 → 1733 MiB | ids and transpose 1.4–1.7 → 2.3–2.7 s |

  At 16M edges: index 143 → 82 MiB, PageRank 292 → 155 MiB and BFS 289 →
  158 MiB resident; peaks 279 → 219 MiB (index, components, `hop`), 317 →
  248 MiB (PageRank), 297 → 252 MiB (BFS) and 338 → 278 MiB (Louvain). The
  build is faster (it writes the sources once instead of scattering the
  ids). The transpose alone takes 1.8–2.1 s at 64M streamed against
  1.3–1.6 s eager, with a 4 B/edge transient target column; a weighted or
  masked query rebuilds the ids once (about 1 s more at 64M, the weighted
  iterations themselves unchanged), and in-ids read late take 1.8–2.1 s.

- **`ursa serve`: the page holds its WebSocket in a worker, and a large part
  is not copied on the page** (URSA-7). `web/public/socket-transport.js`
  opens the socket in `socket-worker.js`, which assembles each reply and
  posts it to the page with its parts' buffers transferred, as the wasm
  engine's worker does. A part is no longer copied out of its frame
  (`data.slice(8)`): it is the frame's buffer at `offset` 8, which
  `engine-client.js`'s header now allows a part to carry. `.graph rmat`'s
  8.4 MB of UGR took 100 to 120 ms of the page's thread in long tasks
  before the reply was complete; it now takes none. Its first frame is
  where the worker's is, within noise: medians of 24 runs each, at a load
  average of 3 to 19 on 4 cores, 1,592 ms over the worker and 1,625 ms
  over the socket (1,609 ms before this change). `web/tests/graph-timing.ts`
  runs against `ursa serve` with `URSA_SERVE_TOKEN`, and stops at the first
  frame with `FIRST_ONLY=1`.

- **SQL: an index of 65,536 edges or more numbers its nodes by in-degree**
  (behaviour change: `louvain` and `label_propagation` communities, the
  last bits of floats and the order of unordered rows, #172). Dense node ids
  were first-seen order, which for anonymised ids sorted by source (the
  Bluesky export) carries no locality: every rank a pull PageRank reads is
  close to a random access. The build now numbers the nodes by in-degree,
  highest first, ties in first-seen order, and renumbers the id map with
  them (`ursa_core::NodeOrder`, `Topology::build_ordered`). The relabel is
  fused into the counting sort: its first pass counts the in-degrees too
  (from 4,194,304 edges, on one block of rows in eight: the order is a
  heuristic for the hubs), a counting sort orders the nodes, and one
  streaming pass renames the targets. Each node keeps its first-seen id
  (`Topology::original_ids`, stored with the index), and what must not
  depend on the numbering is defined on it: component labels (below), the
  sampled sources of `betweenness`, `avg_path_length` and `diameter`, the
  ties of a weighted shortest path, and the layouts. Per-node rows still
  come out in first-seen order, and label propagation's labels are
  first-seen ids. Partitions of components, counts, distances, reached sets
  and user ids do not change; `ursa-core/tests/relabel.rs` and
  `ursa-engine/tests/locality.rs` check every kernel against a first-seen
  build. A smaller graph keeps its first-seen numbering (its arrays fit in
  cache in any order), and the Python library does not relabel.

  **Behaviour change: `louvain` and `label_propagation`** visit the nodes,
  break ties and (Louvain) aggregate in node order, so on a relabelled index
  a seed gives other communities than before, of the same quality. They are
  still the same for a seed on any thread count (pinned in
  `tests/louvain_pinned.rs` and `tests/determinism_threads.rs`). They run on
  the relabelled graph itself: renumbering it back for them would cost 8
  bytes an edge (Louvain) or 16 (label propagation) on every call, about 19
  and 39 GB on the full 2.4B-edge Bluesky graph. Seed 1, community count
  and modularity, first-seen → in-degree:

  | graph | `louvain` | `louvain(parallel)` | `label_propagation` |
  |---|---|---|---|
  | R-MAT 16M | 223, 0.0682 → 222, 0.0683 | 222, 0.0680 → 223, 0.0677 | 205 → 201 |
  | R-MAT 64M | 843, 0.0622 → 839, 0.0624 | 842, 0.0619 → 840, 0.0617 | 827 → 817 |
  | sorted 64M | 839, 0.0624 → 841, 0.0624 | 840, 0.0617 → 839, 0.0621 | 836 → 817 |

  (Label propagation finds no structure in R-MAT: modularity 0.00003 in
  either order.) Serial Louvain is 9–15% faster on the relabelled 64M-edge
  graphs. `benchmarks/bluesky_cloud/run.py`'s `check_louvain_ge` now
  accepts 3,624 communities ±5%, until the next round re-records it.

  Measured with `ursa-core/examples/locality_order.rs` on a 4-core Xeon
  (504 MB L3) shared with other builds, best of 3, CPU seconds. On R-MAT
  64M edges with anonymised ids sorted by source ("sorted"), one thread:
  PageRank 0.30 → 0.19 s per iteration (-37%), BFS 0.32 → 0.26 s, weak
  components 0.44 → 0.37 s. On plain R-MAT, whose first-seen order already
  puts the hubs first, nothing measurable moves (16M and 64M edges:
  PageRank, weak and strong components, `hop`, BFS, triangles and closeness
  within the run-to-run noise). The relabel adds to a 64M-edge build
  (after #544, median of 5): R-MAT 0.79 → 0.92 s (+15%), sorted 0.35 → 0.45
  s (+27%; its first-seen build scatters in order, which no relabel can);
  peak memory +41 MB (the node order). Breadth-first and reverse
  Cuthill–McKee orders were measured too: no faster than in-degree, and 5 to
  8 times its build cost. An index stored by 0.12 (format version 4) is read
  with its numbering kept; a relabelled one is stored as version 5, with its
  original ids.
- **Component labels are canonical** (behaviour change, #150).
  `connected_components` labelled a component by its union-find root (weak)
  or Tarjan root (strong), which depend on the order the work is done in. A
  component's label is now the first-seen id of its first node to appear
  (its smallest dense id when nothing is relabelled): the same for the
  serial and parallel kernels, and unchanged by the relabel above. The
  partition is the same. Python's `ur.connected_components` gives the same
  labels.

- **The web shell talks to its engine through the session protocol**
  (#536, `design/console.md` §4). The per-operation glue of `ursa-wasm`'s
  `WebShell` (output capture, UGR encoding, inspect's JSON, uploads,
  export) is `ursa_shell::session::Session`, with every operation behind
  `Session::handle(op, args, parts)`; `WebShell` is wasm-bindgen glue over
  it, with one method, `handle`. The page calls the engine through
  `web/public/engine-client.js` (`connect(WorkerTransport)`), and the
  operations take their protocol names (`graph.open`, `graph.explore`,
  `cancelInput`, `highlightAnsi`, …). Nothing a user sees changes.

- **The session protocol is version 1** (URSA-2), with the spike's changes
  to `design/console.md` §4. The first request must be `hello`, with
  `protocol: 1` and `session: "new" | "shared"`; the session refuses any
  other request before it and any other version, with kind `protocol`. The
  session gains `cancel`, `memory` (`{bytes, kind: "wasm" | "rss"}`, which
  the worker answered itself before) and the console's `query` (typed
  columns, the schema's metadata such as `ursa.pattern`, and the first rows
  as an Arrow IPC part). `ursa_shell::session::OPS` lists the operations;
  the new reference page, `docs/reference/protocol.md`, is
  generated from it and tested against it.

- **The session keeps results, by id** (URSA-9). `query` gives its result
  an id (`"r4"`) and keeps it: `fetch {result, offset, rows}` pages through
  it as Arrow IPC, `export {result}` writes it, `graph.open {result}` draws
  it, and `close {result}` drops it, so the console can keep several
  results open. A session keeps its last 16 results within 256 MB, the
  oldest dropped first; a result over 256 MB on its own keeps only its
  first rows. A result that has gone, or rows past those kept, fail with
  `not_found` and a message to run the query again. The shell's last result
  (`.graph`, `.export`) is unchanged.

- **The graph pane is a module any page can embed** (URSA-8,
  `design/console.md` §3). `web/public/graph-pane.js`'s `createPane({container,
  engine, commands, status})` makes the Graph view's pane: its markup, the
  `/` search and `.find`, the not-shown counts, Esc, the theme, and the graph
  commands (`.graph`, `.find`, `.expand`, `.collapse`, `.hide`, `.show`,
  `.undo`, `.redo`), run through the engine client. What the view asks to run
  (a double-click's `.expand 33`, the inspector's and the search's buttons)
  goes to the host's `commands` sink: the web shell's is its terminal, as
  before, and the console's will be its History panel. `app.js` loses about
  250 lines of graph glue; the graph view behaves as before. A second host,
  `web/tests/pane-host/` (never deployed), proves it in the e2e test.

- **The session sends events, and the console's catalog, sources,
  completion and highlight operations** (URSA-13, URSA-15, URSA-16, the
  protocol's part; `design/console.md` §4). `catalog` lists the session's
  databases, schemas, tables (`table`, `view` or `external`) with their
  columns, and its property graphs with their vertex and edge tables. After
  any request that changes it (`CREATE`, `DROP`, `ATTACH`, `CREATE PROPERTY
  GRAPH`, `.open`, a dataset load), the session sends `{"event":
  "catalog"}`, found by comparing a fingerprint of the catalog before and
  after: `ursa serve` sends it to every connection on the session, the
  browser demo's worker posts it, both before the request's reply, and
  `engine-client.js`'s `on("catalog", fn)` hears it. `sources.list {url}`
  lists a directory under the session's root (symbolic links resolved, a
  path outside refused, hidden files left out) or a bucket prefix (`s3://`,
  `gs://`, `az://`, through `object_store`'s `list_with_delimiter` and the
  CLI's credential chain), with each entry's format and size, never a
  credential; `sources.attach {url, as}` is `ATTACH`. Both need capability
  `sources`, which a session with a directory root reports in `hello`.
  `complete {sql, cursor}` offers tables, columns (qualified after `t.`, an
  alias's too), functions, graphs, keywords and dot-commands, without
  running a query; `highlight {sql}` gives the shell's colouring as spans.
  Their offsets are UTF-16 code units, as JavaScript's. The protocol
  document gains an Events section, generated from
  `ursa_shell::session::EVENTS`.

- **A root per session, and `COPY … TO` to disk under it** (URSA-6,
  `design/console.md` §5). Relative paths resolve against the session's
  root (`ursa_engine::paths::Root`), which travels with the session's
  config, in place of a base URL global to the process: a directory
  natively, a URL in the browser. Two sessions in one process each read
  their own files. A session with no root is the CLI's: relative to the
  working directory, as before. The root covers `FROM 'x.csv'`,
  `read_*()`, `CREATE EXTERNAL TABLE … LOCATION`, `COPY … TO`, `ATTACH`
  (and `.open`), `.read`, `.output` and `.once`. A session with a directory
  root reads anything (an absolute path, `~/…` or a URL reads what it
  names), but writes only under the root: a `COPY … TO`, `.output` or
  `.once` target must be a relative path with no `..`, and no symbolic link
  in it may lead out; an `INSERT INTO` a table of files must be into files
  under the root. `ursa_shell::session::Options` gains `root` and
  `copy_to_disk`: a native session can keep `memory://uploads` for the
  files a page adds and write its copies to disk, as `ursa serve` will.
  The browser demo is unchanged: `WebShell.setBaseUrl` sets the page's
  root, which each session takes when it is made.

- **Default (serial) Louvain is about a third faster, with the same
  communities** (#268). Local moving, the serial core of `louvain(g)`, took
  70% of a run. Each node visit sorted every neighbouring community by id
  before scanning them for the best move; it now keeps only the communities
  whose gain beats staying (usually none, or one or two) and sorts those.
  The others could never be chosen, so the choice is the same. Local moving
  also prefetches the next node's adjacency, each neighbour's community and
  its accumulator entry a few slots ahead, and each community's total. The
  visit order, the tie rule and the order of every floating-point sum are
  unchanged: labels are the same bit for bit, for every seed, on any thread
  count. A new test, `tests/louvain_pinned.rs`, pins them with golden hashes
  recorded before the change (karate, R-MAT, isolated nodes, weighted and
  masked graphs, serial and `parallel => true`) on 1, 2, 4 and 8 threads and
  without `rayon`. R-MAT, `seed => 1`, 4 shared cores, best of 3
  interleaved runs:

  | edges | before | after | peak RSS |
  |---|---|---|---|
  | 16M (2^20 slots) | 6.44 s, 5.14 CPU-s | 4.72 s, 3.77 CPU-s | 480 → 476 MB |
  | 64M (2^22 slots) | 43.1 s, 32.5 CPU-s | 27.4 s, 21.1 CPU-s | 1,909 → 1,897 MB |

  At 64M edges, local moving went from 21.7 to 11.6 CPU-s (70% of the run
  to 50%). It stays serial, as its result depends on the visit order; the
  graph build (now a third of the run) and the aggregation (a sixth) were
  already parallel. `examples/rmat_kernel.rs` gains
  `--kernel louvain`.
- **Benchmarks: memory is the process's footprint, with peak RSS beside it**
  (#533). `benchmarks/bluesky_cloud/run.py` recorded each step's peak
  memory as `ru_maxrss`, which since #382 counts the pages of the
  memory-mapped stored index a step reads, so round 5 (#388) flagged
  PageRank and the components as memory regressions when they use less. The
  main figure (`peak_footprint_bytes`, the **Memory** column of
  `summary.md`) is now the process's own memory without those clean file
  pages: on macOS the lifetime peak `phys_footprint` (`proc_pid_rusage`,
  `RUSAGE_INFO_V4`, read before the child is reaped), on Linux the peak of
  `RssAnon + RssShmem` sampled from `/proc/<pid>/status` every 20 ms.
  `peak_rss_bytes` stays as a second column, and `meta.memory_measure`
  says how the footprint was taken. `benchmarks/sql_scale` records both the
  same way (`peak_mem_mb`, `peak_rss_mb`), and its `--mem-limit-gb` applies
  to the footprint. Still standard library only.

- **The graph view's inspector shows an edge's row in 20 to 40 ms on a
  million edges, not 90 to 160** (#489). An edge's rows were found by a
  scan of the edge table for its two ends. They are now found through the
  graph's index (`induced_edges` of the two ends gives their row numbers)
  and read by number: from a Parquet file with a row selection, which
  skips the pages before the row, with the bytes read kept for the
  session (`ursa_engine::graph::view::rows`, 64 MiB at most); from any
  other table by passing over the rows before. A table of the two key
  columns alone, such as rmat's, is not read at all, and the drawing's
  row number picks one of parallel edges among the rows found. The rows
  are the ones the query by the two ends gives, in the same order, and
  the scan remains for what the index cannot say: a graph of several edge
  tables, or a table read as several partitions. `WebShell.inspectEdge`'s
  JSON says `indexed`. On rmat in headless Chromium (medians of four
  sessions of 5 to 7 runs, under a load of 2 to 7 on 4 cores) an edge's
  row comes 21 to 41 ms after the click, 13 to 31 ms of it in the engine;
  the first click of a page takes 54 to 83 ms, of which the engine's part
  is 17 to 41 ms and the rest the page's first panel. Where the row is
  read (a view of rmat with a third column) it is 31 to 43 ms, and 77 to
  112 ms on the first click, which fetches the file's column chunks (see
  `web/tests/inspector-timing.ts`). `inspect` takes a `RunSql`.
- **The graph view keeps clear of its inspector** (#493). The inspector's
  panel is drawn over the web shell's Graph view, and the nodes under it
  could not be clicked, double-clicked or expanded. Now the camera makes
  room: 450 ms after a selection opens the panel (once a second click or
  tap would no longer be a double one), what was in sight moves into the
  part of the view the panel leaves clear, over 200 ms, or in one step
  under `prefers-reduced-motion`. Closing the panel puts the view back.
  While the panel is open, `0`, `f` and a double-click on empty space fit
  into the clear part, and a camera that follows the layout follows it
  there. The panel opens at once after a tap too (it waited 350 ms): on a
  phone, where it is a sheet across the bottom, it opens across the top
  when the node tapped is drawn low, as it opens on the left on a desktop
  when the node is on the right. The sheet is at most 45% of the view's
  height (it was 55%). `ursa-viz`: `GraphView.setFitInset(left, top,
  right, bottom)` keeps part of the canvas clear when the camera fits,
  and `following()` says whether the camera follows the layout.
- **SQL: a `GRAPH_TABLE` variable can be a row of several element tables**
  (#412). Each form was an error before, so no query that ran changes,
  except one that returned wrong rows (below).
  - A variable without a label is any table of its kind that its edges'
    `REFERENCES` allow: on DuckPGQ's `pg`, `MATCH (a)` is every student and
    school, and `(a:Person)-[e]->(b)` follows both `know` and `studyAt`.
  - A label on several vertex or edge tables (LDBC's `Message` on `Post`
    and `Comment`) matches all of them.
  - Label disjunctions, `(a:Person|School)`, and `%`, any label;
    `x IS LABELED a|b` too. `&`, `!` and parentheses are still refused, with
    a message.
  - The pattern is planned once per combination of tables, and the plans
    are combined with `UNION ALL`; combinations the edges rule out are left
    out. When every variable has one table, the plan is the same as before.
    More than 64 combinations is refused with a request for labels.
  - A property of a variable over several tables reads as NULL in the rows
    of the tables that lack it, as in SQL/PGQ and GQL: `MATCH (a) COLUMNS
    (a.name)` gives the students' names and NULL for the schools. A property
    no table has is an error that names the tables (so a typo is caught),
    and so are tables that have it with types that do not mix (numbers mix
    with numbers, text with text). `a.*` and `COLUMNS (*)` return only the
    properties every table has; name the others to get them.
    `element_id(a)`, `SAME` and `IS LABELED` work per table.
  - A quantified edge, or the edge of a searched path, that can be a row of
    several edge tables is refused: label it.
  - Fixed: an undirected edge between two different vertex tables,
    `(a:Person)-[s:studyAt]-(b:School)`, also joined the reverse
    orientation on key values that happened to be equal, and returned rows
    for edges that are not in the graph. It now follows the one way its edge
    table goes.

### Fixed

- **Web Shell: the aggregated view's e2e checks wait for the cut's frame**
  (URSA-19). A cut through the layout's hierarchy (#498) is drawn, and its
  largest groups labelled, by the frame after the layout worker's answer;
  but the view's test hook said it waited for nothing as soon as the answer
  was in, so a check that read the labels then, under load before that
  frame, found none (`a big graph: its largest groups are labelled with
  their node counts: []`, seen over `ursa serve`). The hook's `cuts.waiting`
  now also covers a cut, or the graph in place of one, that no frame has
  drawn yet; and a new check holds the animation frames to see it wait.
  The zoom into rmat also starts once the camera has given back the room
  it made for the inspector's panel (#493): under load the first zoom's
  cut was of a camera still moving (76 groups for the fitted 92).

- **Web Shell: a `.graph` that fails downloads none of the graph view**
  (URSA-11). The pane opens with "Loading graph view…" once the engine has
  taken 150 ms, and it began downloading `graph.js` and `ursa-viz` then; so
  an error that took longer to say, as on a busy machine, downloaded a few
  MB for nothing. The view's code is now first downloaded once the engine
  has the graph; the pane still opens at 150 ms, and once the code is here
  it starts a layout worker then, as before. And the e2e checks of the
  graph view no longer depend on the machine's speed: `.graph`'s errors
  download no view (as above); `graphSettled` waits for the layout's last
  positions to be drawn, not just its "done", for every check that uses it
  (URSA-10 did so for GROUP BY alone); and the checks that click or probe
  a node or an edge after a selection does so where it is once the camera
  has made room for the inspector's panel, or given it back (#493), not
  where it was 450 ms before: the edge pick within 4 px (under load the
  room was made first, and both picks missed), Shift+click, the drag that
  pans, several nodes' WHERE clause, the panel's side for the rightmost
  node, and colour by.

- **A graph with a vertex table builds its index as fast as in 0.10 again,
  and faster** (#532). Since 0.12 the edges read while the vertex keys are
  still being numbered are interned provisionally, then renumbered (#385).
  That provisional interner gave its direct table of integer ids a slot
  per edge row, as the final one does, so with keys that are compact
  integers (Bluesky's) the few distinct ids of the early edges, spread over
  the keys' whole range, grew the table to about one slot per edge, and it
  grew one full copy at a time, on the edges' thread. It now keeps a direct
  table only while that is dense in its own ids (4 slots per id), else a
  hash map, and the index is the same. Four more passes of the build no
  longer run on one core: settling a chunk of edges (keeping the rows
  between two nodes) checks in parallel and copies nothing when no row is
  dropped; interning new ids visits only the 4,096-row blocks that have
  one; the CSR's per-node passes over the chunk histograms run over ranges
  of nodes in parallel; and the stored id lookup table (#421) is filled by
  every thread at once, giving the same table as filling it in id order
  (linear probing with priority to the lower id is history independent).
  On a synthetic Bluesky-shaped graph (a Parquet vertex table of 40M
  compact integer keys, 100M edges between 2.5M of them; 4 cores, `--readonly`
  `describe(g, full => true)`, three interleaved runs, build time from the
  notice): 0.10.0 7.8–8.6 s, `main` before this 9.9–10.5 s, now 7.9–8.8 s,
  with system time back from 5.6–5.8 s to 3.7–3.9 s (page faults halved:
  1.63M to 0.82M on one thread). With a `.csv.gz` vertex table: 0.10.0
  10.3–10.6 s, before 10.4–10.6 s, now 8.7–8.8 s. Edges only: 7.6–7.8 s,
  7.9–8.8 s, 7.6–7.8 s. With 40M sparse integer keys: 16.5–18.4 s,
  11.9–14.0 s, 11.9–13.0 s. Stored (a writable database), the whole
  process: 14.0–14.8 s, 17.9–18.0 s, 15.1–15.5 s; the rest is the 0.24 GB
  larger v4 file. The stored index files are byte-identical before and
  after (compact, sparse and string keys, and the `.csv.gz` table), and a
  test pins a hash of the stored index of a graph with a vertex table, for
  integer and string keys, recorded before the change.

- **SQL: a query that fails writes nothing to stdout, not even its header**
  (#388). `ursa --format csv -c "SELECT count(*) …"` wrote the header
  (`count(*)`), then the error, and exited 1, so a script read a header
  with no rows. Every output format now waits for the first row, or for the
  end of a result with none, before it writes anything; an empty result
  that succeeds still writes its header, as before and as in DuckDB. (Rows
  are written as they arrive, so a query that fails after its first rows
  were written has written them.)
- **SQL: `COLUMNS (p)` says a path cannot be a column** (#388). A path
  variable alone in `COLUMNS` said `'p' needs its variable, as a.p`. It now
  says `'p' is a path variable, and a path cannot be a column; use
  path_length(p), vertices(p), edges(p) or element_id(p)`. A node or edge
  variable alone says the same of a node or an edge, and names one of its
  properties and `element_id`.
- **SQL: `SET ursa.max_paths` with a bad value says what it takes** (#388).
  `SET ursa.max_paths = -5` (or `'lots'`) printed `Error parsing '-5' as
  usize: invalid digit found in string`; it now says `ursa.max_paths must
  be a non-negative integer (0 for no limit); got -5`, as the other
  settings name theirs. `ursa.graph_max_edges` too. And a `ursa.max_paths`
  below the floor an `ANY SHORTEST` search keeps to (one path per node of
  the graph; `k` per node for `SHORTEST k`) is said in a notice on stderr,
  `ursa: ursa.max_paths 1000 is below the node count; ANY SHORTEST keeps up
  to 39650447 paths`, where it was silent. Results are unchanged.
- **A large graph's first frame comes sooner** (#525). On `.graph rmat`
  (1M edges) in the Web Shell it is shown 0.69 to 0.84 s after Enter
  where it was 1.0 to 1.3 s, on a machine busy with other builds
  (`ursa-viz/BENCH.md`, "The first frame"; the 0.6 s the issue asks for
  is not reached, and the section says what it would take). The final
  layout is the same, bit for bit.
  - `.graph NAME` of a property graph that is one edge table (no vertex
    table, endpoint columns of one integer or string type) is drawn from
    the session's index of the graph, the one its algorithms run over,
    and not from its rows: with the index cached nothing is scanned. The
    drawing is the one the rows give (the same nodes and edges in the
    same order); a graph the index cannot answer for (a NULL endpoint, a
    vertex table, more edges than `ursa.graph_max_edges`) is read from
    its rows as before. The first `.graph` of such a graph builds the
    index if no algorithm has, and a session with a database stores it,
    as an algorithm would. In the browser the engine answers in 0.14 to
    0.23 s where it took 0.36 to 0.54 s, and holds 6 to 14 MiB less: the
    result is not copied before its bytes are written.
  - `ursa-core`: a layout's hierarchy no longer sorts the rows of its
    coarse levels (`Fa2Multilevel`: a row's targets are read off a
    bitmap), nor `UndirectedCsr::from_edges` the long runs of an
    adjacency: 140 to 150 ms where it was 200, and 28 ms where it was 39,
    natively for a 1M-edge R-MAT graph on one core. Both are checked
    against a sort of every edge.
  - `ursa-viz`: a view made in pieces gives the event loop its turns as
    messages, not timers, which a browser makes wait 4 ms each once they
    nest (`pace`); the turns that wait for the GPU are timers still.
  - The shell's layout worker lays out a small random graph a few times
    before the graph comes, so that the browser has compiled the
    layout's code well by then (`graph-worker.js`).

- **Making the graph view of a large graph no longer holds the page for
  over 60 ms** (#520). On `.graph rmat` in the Web Shell
  `tests/graph-timing.ts` saw one task of 51 to 80 ms while the view was
  made, in four runs of five over its limit of 60 ms. It was the last task
  of `createViewFromResult`: the shader, the two pipelines and the first
  draw of the coarse levels (#514), 43 to 46 ms in one go, and then,
  with no turn of the event loop between, the page's own work with the
  view it was handed, 12 to 27 ms. Each is now a piece, paced as the rest
  of the view is (#426): `View::warm_levels_paced` and
  `LevelRenderer::new_paced` in `ursa-viz`; `createView` and
  `createViewFromResult` give the event loop a turn before they resolve,
  and one between making the canvas's context and asking for the device;
  and the shell counts the degrees in a task of its own. Six runs of six
  have no task over 50 ms (`ursa-viz/BENCH.md` has the spread); making
  the view takes up to six turns of the event loop longer, about 4 ms
  each. What is drawn is the same.

- **Web shell: `COPY … TO` writes a file in the session, and no longer ends
  the engine** (#517). A browser has no disk, so `COPY … TO 'pos.parquet'`
  (or `.csv`, `.json`, `.arrow`; `'memory://uploads/pos.parquet'` is the
  same file) keeps the file in memory beside the imported ones:
  `FROM 'pos.parquet'` reads it, a session file being found by its name
  before the datasets' files, and `.files` lists it as `written here`. So a
  layout is saved as the CLI saves it: `COPY (SELECT * FROM layout_fa2(g))
  TO 'pos.parquet'`, then `.graph g POSITIONS (SELECT * FROM
  'pos.parquet')`, which the terminal's hint for a large graph now gives
  first. Before, a relative path failed with "relative URL without a base",
  and a `memory://uploads/…` target ended the engine: DataFusion's file
  sinks start tokio tasks, and the browser has no tokio runtime to start
  them on. The engine now writes the file itself in such a session
  (`ursa_engine::session_files`), with the serializers and options
  DataFusion's sinks use. What it cannot write is refused with a message
  that says what works: a name with a folder or other characters than ASCII
  letters, digits, `.`, `_` and `-`; a URL elsewhere; `PARTITIONED BY`;
  compressed CSV or JSON; and `INSERT INTO` a table of files or `EXPLAIN
  ANALYZE` of a `COPY`, which ran the same sinks. An `.arrow` file is
  written uncompressed. `WebShell.files()` lists the session's files. The
  CLI's `COPY` is unchanged.

- **Graph view: a snapshot of a level, a cut or a grouped drawing is of the
  view as it is** (#499). `GraphView.snapshot()` drew the discs the last
  frame had given the GPU, so a read-back taken before the next frame
  still showed a selection ring that had been cleared.
  `GraphView.refreshLevel()` gives the GPU the discs as they are now, and
  the page's read-back calls it first. On screen nothing changes: a frame
  always did. The snapshot borrows the view shared, as it did before (it
  borrowed it to change it for a day, and every call made during a read-back
  then threw and left the view unable to be freed, so the next `.graph`
  failed to start); the pane's hover waits for a read-back, and a pane
  closed or drawn again during one frees its view when the pixels have come.
  A read-back also gives the view the layout's newest positions first
  (URSA-10): a small grouped layout's last positions can come with its
  "done", before the frame that draws them, and a read-back then drew the
  discs where the frame before had them (the flaky e2e check `GROUP BY:
  .undo restores the closed drawing`, at 28409 px for 28729). And where the
  page gives the view those positions ahead of a frame (a test hook's
  lookup, a fit to the selection), a grouped drawing's discs move with
  them; they stayed where they were until the layout's next positions.
  The check itself now clears the selection, and waits for the camera to
  give back the room it made for the inspector's panel, before `.undo`:
  under more load the panel's room was in the read-back.

## [0.12.0] — 2026-11-24

### Added

- **Ursa SQL: more DuckDB and DuckPGQ habits** (#417). Each of these failed
  with a parser error or a message that did not name the fix.
  - `COPY … TO 'f' (FORMAT parquet, HEADER, DELIMITER '|', COMPRESSION
    zstd)`, and `WITH (…)`: DuckDB's option list maps onto `STORED AS` and
    `OPTIONS`. `DELIM` and `SEP` are `DELIMITER`'s other names; any other
    option is refused by name.
  - `SET threads = n` sets `datafusion.execution.target_partitions`. `SET`
    of another name without an `ursa.` or `datafusion.` prefix says that
    Ursa's settings start with one, and that `SHOW ALL` lists them.
  - `DROP GRAPH g` and `SHOW PROPERTY GRAPHS`. DuckPGQ's `SUMMARIZE
    PROPERTY GRAPH g` returns `describe(g)` for a graph of one edge table
    and says to name the pair for more. `ALTER PROPERTY GRAPH` says to use
    `CREATE OR REPLACE PROPERTY GRAPH`.
  - `ORDER BY ALL` orders by every column of the `SELECT` list; after
    `SELECT *`, the error says to name the columns or their positions.
  - `SHOW 'file.csv'` is `DESCRIBE 'file.csv'`. `CREATE TEMP TABLE` and
    `CREATE TEMP VIEW` run; a database file does not store them.
  - Hints: `SELECT pagerank(g)`, for every graph function, says it is a
    table function (`SELECT * FROM pagerank(g)`); `SELECT id, pagerank FROM
    g.nodes` says to join the function's rows on `id` (#300); an unquoted
    file name, `FROM karate_edges.csv`, says to quote the path.
  - DuckDB's names for DataFusion's functions: `list_value` (`make_array`),
    `strftime` (`to_char`, either argument order), `epoch_ms` (milliseconds
    to a timestamp and back), and the aggregates `arg_max` and `arg_min`
    (`first_value … ORDER BY`, skipping NULLs).
  - Tests: `DESCRIBE FROM`, `EXPLAIN FROM`, `CREATE VIEW v AS FROM` and
    `COPY (FROM t) TO` together, on DuckPGQ's graph.
- **Ursa Web Shell: pinch to zoom the Graph view** (#428). A phone had no
  way to zoom: one finger panned, and the wheel and `+`/`-` need a mouse or
  a keyboard. Two fingers now pinch: the view zooms by the change in their
  distance around the point between them and pans as that point moves, so
  what is between the fingers stays between them. A second finger cancels
  the first one's tap, a finger left down after a pinch goes on panning, and
  a double tap fits the graph in view, as a double-click does. The canvas
  draws at most 2 pixels for each CSS pixel, so a phone with a ratio of 3
  fills under half the pixels each frame. The mouse, the wheel and the keys
  are as before.
- **Ursa Web Shell: the page runs cross-origin isolated** (#429). Every
  response, from the Worker and the local preview alike, carries
  `Cross-Origin-Opener-Policy: same-origin`, `Cross-Origin-Embedder-Policy:
  require-corp` and `Cross-Origin-Resource-Policy: same-origin`, beside the
  Content Security Policy. `crossOriginIsolated` is true on the page and in
  the engine's and the layout's workers, which gives precise timers and
  `performance.measureUserAgentSpecificMemory()` now, and is what a build
  with shared memory would need. Every resource was same-origin already, so
  datasets (by range), Import, downloads, Share links, fonts and the Graph
  view work as before.
- **Web shell: a graph is drawn from saved positions, and the edge cap is a
  setting, 5,000,000 by default** (#502). `.graph … POSITIONS (SELECT id, x,
  y …)` draws each node where the query puts it and runs no layout, so a
  graph too large to lay out while you wait is laid out once: `CREATE TABLE
  pos AS SELECT * FROM layout_fa2(g)` (or, in the CLI, `COPY (SELECT * FROM
  layout_fa2(g)) TO 'pos.parquet'`), then `.graph g POSITIONS (SELECT * FROM
  pos)`. The ids are matched to the drawing's keys. `layout_fa2`'s rows are
  where the view's own layout leaves each node, to the bit (centred on the
  origin), so the picture is the same; on the 1M-edge R-MAT graph its first
  frame comes 0.35 to 0.47 s after the engine's answer, where the live
  layout ends after 5 to 6 s. A node the query has no place for is placed
  beside its neighbours by one warm pass, the others held, and the status
  line says how many were. The most edges a view draws is now
  `ursa.graph_max_edges`: 5,000,000 by default (it was a fixed 2,000,000),
  500,000 where the page finds a phone (a coarse pointer and at most 4 GB of
  memory), `0` for no limit; a refusal names the setting and the `SET` that
  lets the result through. Above 2,000,000 edges without `POSITIONS`, the
  status line and the terminal say how to save the positions.
  `ursa_engine::graph::view::GraphView` has a `positions` field, and
  `Style` a `positions` clause.

- **Graph view: a large graph is drawn aggregated, and opens as the view
  zooms in** (#498). Zoomed out, a million edges are a blot. Once a graph
  of 200,000 nodes and edges or more is laid out, the view draws a cut
  through its layout's hierarchy in its place: a disc for each group of
  nodes, the coarsest groups whose discs stand 20 pixels apart on screen,
  with the merged edges between them, the largest groups labelled with how
  many nodes they hold. The status line says so first: `aggregated: 92
  groups of 46,318 nodes · 1,000,000 edges · …`. The layout worker makes
  the cut again each time the camera comes to rest, opening only the groups
  in view; meanwhile the last cut is drawn, moved as the camera is. Zooming
  in reaches the graph's own nodes, and from there the drawing is the
  graph's own, byte for byte. A click on a group selects its nodes (Shift
  adds another group's), and a disc with a selected node in it carries a
  ring, so `.find` shows where its matches are. `a` in the pane, or `.graph
  detail on`, draws every node and edge as before; `.graph detail off`
  aggregates again. On `.graph rmat` (headless Chromium with no GPU): 92
  discs and 2,389 merged edges at the fitted zoom; a cut takes the layout
  worker 10 to 12 ms at the median and 26 at most in two runs of three
  (35 in the third; 30 are allowed), after 44 to 48 ms once to prepare;
  the worker's memory is unchanged at 55.6 MB. Layouts are bit-identical.
  - `ursa-core`: `Fa2Multilevel::level_members`; a layout keeps each
    level's members when it comes down from it (under 1 MB at a million
    edges).
  - `ursa-viz`: `cut` (`Hierarchy`, `Cut`, `CutParams`);
    `LiveLayout::cut`, `prepare_cut`, `has_cut` and `cut_bytes`;
    `LevelScene::discs_by`, `pick` and `set_max_radius`; `View::set_cut`,
    `draws_cut`, `pick_group`, `group_nodes`, `group_of`, `group_labels`
    and `cut_info`. In the browser: `Layout.cut`, `prepareCut`, `hasCut`
    and `cutBytes`; `GraphView.setCut`, `cutInfo`, `pickGroup`,
    `groupNodes`, `groupOf`, `selectGroup`, `groupLabels` and `camera`.
    The edges of a selection of more than 10,000 nodes are not drawn wide.
- **Graph view: a large graph is first seen as the coarsest level of its
  layout, and refines level by level** (#497). The coarse-to-fine layout
  works down a pyramid of the graph; until it reaches the graph itself, the
  view now draws the level being laid out: a disc for each of its nodes,
  with area by the mass of the nodes it stands for, and its heaviest merged
  edges, as wide as the number of edges each stands for. Each new level's
  nodes move out from their parents over 150 ms (at once under
  `prefers-reduced-motion`), and the status reads `… · Laying out · level 3
  of 11 · 110 groups`. The graph's own nodes and edges are first drawn when
  the layout reaches them. On `.graph rmat` (a million edges, headless
  Chromium with no GPU) the first frame is shown 0.94 s after Enter where
  it took 1.13 to 1.23 s, and shows the drawing's shape; the levels' frames
  come 33 ms apart at the 95th percentile. The layout ends on the same
  positions, bit for bit. Graphs under 200,000 nodes and edges are drawn as
  before.
  - `ursa-core`: `Fa2Multilevel::step_level`, `level_positions`,
    `level_mass`, `parents_below`, `level_edges` (`LevelEdges`),
    `level_finished` and `prolong`. Building a hierarchy gathers each
    coarse row without sorting its edges (the same sums, in the same
    order): 225 ms where it took 336 ms for the 1M-edge R-MAT graph on one
    core.
  - `ursa-viz`: `LiveLayout::step_level`, `level_graph` and
    `level_positions`; `levels` (`LevelGraph`, `LevelScene`) and
    `level_render`; `View::set_level`, `set_level_positions`,
    `clear_level`, `level_info` and `warm_levels`. In the browser:
    `Layout.stepLevel`, `levelGraph`, `levelPositions`, `levelFinished`
    and `work`; `GraphView.setLevel`, `setLevelPositions`, `clearLevel`
    and `levelInfo`.
- **The graph view at rest is drawn in slices, and kept: nothing waits for
  a million edges** (#496). Where everything does not fit in a frame, the
  frame at rest is no longer drawn at once (with no GPU, 2.5 to 6 s after
  the layout, after every pan and zoom, and for every click and hover on
  the view at rest, during which a zoom waited). It is drawn offscreen,
  into one texture the size of the canvas: the edges a run of the buffer
  at a time, then the nodes, each slice sized to take the GPU 16 ms and
  sent when the GPU has finished the last but one. A pan or a zoom stops
  the slices. The frame that follows them is the frame drawn at once, byte
  for byte (read back on WebGL2: fitted, zoomed in, themed, highlighted,
  after deltas); every frame at rest after it is that texture under the
  highlighted edges and the nodes in front, so a hover or a click draws no
  edge; and the frames of the next pan or zoom draw it under their own
  edges and nodes, moved and scaled with the camera, so the full picture
  stays on screen while it moves. The Graph pane's status line says
  `refining…` while slices remain. `ursa-viz` gains `refine` (the slices'
  pace, and what a change of flags asks of the texture);
  `View::plan_frame`, `draw_planned`, `refine`, `refining`,
  `snapshot_refined` and `set_refining`; `Renderer::draw_slice` and
  `draw_over`; and in the wasm API `refine`, `refining`, `setRefining`,
  `snapshotRefined` and `frameInfo().refining`, `refined` and
  `refinement`. On `.graph rmat` (1M edges) in headless Chromium's
  software WebGL2, the slices take 2.2 to 2.9 s over three runs (what
  drawing it at once takes there, to a tenth more; up to 4.6 s on a busier
  machine) with no task of the page over 50 ms, and a click at rest is
  shown 90 to 140 ms after it (2.2 to 2.9 s). Not measured on a GPU, where the target is 0.3 s
  (`ursa-viz/BENCH.md`).
- **A frame budget for the graph view: pan and zoom no longer wait for the
  graph's size** (#495). While the camera or the positions change, a frame
  draws a prefix of the edges and, where the nodes are too many as well,
  the largest of them: as much as the last frames' costs say fits in a
  frame (12 ms, or 1.3 of the display's refresh periods). At rest, 200 ms
  after the last movement, it draws everything, the same pixels as before.
  The edges are in importance order, so a prefix is a backbone of the
  drawing: by the level of the layout's hierarchy at which an edge's two
  ends merge, coarsest first, then one edge of each merged edge a round, the
  heaviest first, then a hash (`Fa2Multilevel::edge_order` in `ursa-core`;
  by the larger degree of the two ends where there is no hierarchy:
  `edge_order_by_degree`). The layout worker computes the order once
  (0.3 s at 1M edges) and the view writes it to the GPU a piece at a time.
  `ursa-viz` gains `budget` (the controller: it searches for the largest
  budget that fits, since a browser's frame cost is whole refresh periods)
  and `order`; `View::draw_frame`, `set_edge_order` and `frame_info`; and
  in the wasm API `renderFrame`, `frameCost`, `framePartial`, `keepMoving`,
  `setEdgeOrder`, `orderEdges`, `frameInfo` (also `info().frame`) and
  `Layout.edgeOrder`. On `.graph rmat` (1M edges) in headless Chromium's
  software WebGL2, frames of a scripted wheel zoom are 26 to 31 ms apart at
  the 95th percentile over three runs (3.3 s before; 25 to 46 ms on a
  busier machine), the first frame is shown 1.3 s after Enter (6.0 s) and
  the layout is done at 5.6 s (10.6 s),
  the page no longer rasterising a million edges for each set of positions;
  that renderer fits 512 to 1,081 edges and 170 to 360 nodes in a frame,
  and a frame at rest still takes it seconds. Not measured on a GPU
  (`ursa-viz/BENCH.md`).
- **Ursa Web Shell: the Graph view times itself** (#430).
  `window.ursaShell.graphTimings()` gains `frames` (the count, and the p50,
  p95 and max of the time in `render()` and of the time between frames
  while the view moves, over the last 120), `pick` (the last and the p95),
  `actions` (for each: the command, the ms in the engine, the ms applying
  its answer, and the ms from the input to the frame that showed it) and
  `longTasks` (the page's tasks over 50 ms). `graphMemory()` gives each
  wasm instance's memory (engine, view, layout worker) and
  `performance.measureUserAgentSpecificMemory()`. A frame's end is when the
  page's thread is free of it, not when `render()` returns: with no GPU the
  browser rasterises on that thread afterwards. Keeping them costs a frame
  three clock reads, a timer and two writes into arrays made once.
  `web/tests/graph-timing.ts` prints them, with the frame times of a
  scripted wheel zoom on `.graph rmat`.
- **ForceAtlas2 with fixed nodes and a warm start, for a layout that
  grows** (#442). `Fa2State` gains `set_fixed` (a per-node mask: a fixed
  node is not displaced by a bit, and still repels and attracts),
  `set_inertia` (a per-node factor its displacement is divided by),
  `extend` (append nodes at given positions) and `set_mass`.
  `ursa_core::algo::fa2_grow` puts them together for a view that expands a
  node: the new nodes start on a golden-angle spiral around the node they
  came from (`place_new_nodes`), pinned nodes and the expanded node are
  fixed, the old nodes within two hops of a new one get ten times the
  inertia and the rest are fixed, and 60 iterations settle it
  (`warm_iterations`; `WarmParams` has the knobs). Fixed nodes have a
  quadtree of their own, built once (`QuadTree::accumulate_at`), so an
  iteration costs what the free nodes do: 100 new neighbours in a laid-out
  1M-edge graph take 2 ms to place and 10 ms to settle on one thread, after
  52 ms rebuilding the adjacency (`fa2_multilevel`'s new `grow` mode;
  `ursa-viz/BENCH.md`). In `ursa-viz`, `LiveLayout::grow` and
  `LiveLayout::from_positions`, and `Layout.grow` and `Layout.fromPositions`
  in the wasm API; expanding a node to degree 16 in a 500-node view moves
  the old nodes 0.003% of the view's width on average. The same additions
  in the same order give the same bits on any thread count. A layout that
  uses none of this has the bits it had (`tests/layout_golden.rs`).
- **Rings and layers: fixed layouts for neighbourhoods and paths** (#436).
  `ursa_core::algo::layout_rings` draws a `hop` result from each node's
  distance: the seed at the centre, distance `d` on the circle of radius
  `d`, a crowded ring widened so that no two nodes are nearer than a
  quarter of a unit, and several seeds as one ring system each, side by
  side. `layout_layers` draws paths from each node's position along them:
  layer `l` on the line at `x = l`, one path alone a straight line. The
  order on a ring or a line is chosen by four barycentre sweeps (ties by
  node index), and each node is then placed as near its neighbours' mean as
  its spacing allows. Neither iterates: 2 ms for 2,048 nodes and 8,334
  edges, 0.3 s at 1M edges, on one thread (`ursa-viz/BENCH.md`). Both are
  serial, so the same input gives the same bits on any thread count;
  layers are the same bits on every platform. In `ursa-viz`,
  `LiveLayout::rings` and `LiveLayout::layers` (done at once, and they
  grow like any layout), `Layout.rings`, `Layout.layers` and `Layout.kind`
  in the wasm API, and the shell's layout worker takes
  `layout: {kind, level}` and posts one message. On karate, two hops from
  node 0 are two rings of 16 and 9 nodes, and all shortest paths from 16 to
  26 are six layers, drawn without a crossing. No existing layout changes.
- **Layouts in SQL: `layout_fa2` and `layout_fr`** (#395). Both are table
  functions of `(id, x, y)`, like the algorithms, and work inside
  `algorithms(g, …)`, where their columns are `x` and `y`, or
  `<name>_x` and `<name>_y` (`pos => layout_fa2()`). `layout_fa2` is
  ForceAtlas2 coarse to fine by default (`layout_fa2_multilevel`);
  `multilevel => false` runs it flat. Its named arguments are
  `iterations` (NULL: 300 flat, the size-based schedule coarse to fine;
  given, coarse to fine, the graph's own iterations, the levels above more),
  `k`, `gravity`, `strong_gravity`, `lin_log`, `theta` (NULL: 1.0 coarse to
  fine, 0.5 flat), `jitter_tolerance` and `seed`; `layout_fr` takes
  `iterations`, `k`, `gravity` and `seed`. Positions are `ursa-core`'s, bit
  for bit, and the same on any thread count, so they can be saved with
  `COPY … TO 'layout.parquet'`. The layouts take no weight. A graph with a
  vertex table gives every vertex a position. `layout_random` and
  `layout_circle` stay hidden. The catalog gains `layout_fa2` and an
  `OptionalCount` parameter type; the Python library has
  `ursa._graph.layout_fa2`, not yet exported, as the other layouts.
- **A graph-result model and a wire format for it, in a GPU-free
  `ursa-viz`** (#424). `ursa_viz::model` is the data every drawing will be
  made of: `GraphResult` (nodes identified by a label and a typed key, so two
  vertex tables may reuse a key; edges with a label and their row; `f32`,
  `u32` and dictionary columns for both; paths, seeds and distances;
  encodings; the SQL and the rule that drew it) and `GraphDelta` (add,
  remove and restore nodes and edges, set columns, highlights, encodings and
  positions). Indexes are append-only and a removed node keeps its slot;
  every op carries its inverse, so `apply(&delta)` then
  `apply(&delta.invert())` restores a result bit for bit, with no query.
  `to_bytes` and `from_bytes` speak UGR (`ursa-viz/UGR.md`): a JSON header
  and aligned little-endian arrays, which `ursa-viz/ui/ugr.js` reads as
  typed arrays over the buffer without a copy. A million edges are 8.5 MB.
  wgpu is now the crate's `render` feature, on by default: with
  `default-features = false` it builds with no GPU dependency, for the
  engine to produce results with. The view and the shell draw as before.
- **Search in the Graph view: `/`, `.find` and `f`** (#445). `.find TEXT`
  selects the nodes of the drawn graph whose key starts with the text, then
  those whose label column (the vertex table's first text column) contains
  it; `.find WHERE condition` selects by any SQL condition on the vertex
  table's columns (`.find WHERE club = 'Officer'`). The view selects the
  matches and moves the camera to fit them (200 ms, or at once under
  `prefers-reduced-motion`). At most 1,000 are selected, and the status says
  how many matched. Matches that are not drawn are named in the terminal and
  listed under the pane's header; a hidden one has a button that shows it
  again. In the pane, `/` opens a search box that runs `.find`, and `f` fits
  the selection. `--sql` prints the search's SQL. The engine's side is
  `ursa_engine::graph::view::find`, run by `Shell::find` and
  `WebShell.find(command)`.

- **Web Shell: double-click a node and its neighbours appear** (#443). The
  Graph view now draws what the explore commands change. A double-click on a
  node (a double tap, or Enter in the pane with nodes selected) runs
  `.expand ID` in the terminal as if typed: it is echoed after a dimmed
  `from the graph`, answered in one line, kept in `.history`, and replayed
  by a shared link, which now includes `.graph` drawings and the explore
  commands that changed them. Shift expands with `LIMIT 5000`; a
  double-click on empty space still fits; `.graph echo off` runs these
  commands without writing them. The new nodes start beside their
  neighbours and the layout grows warm, the nodes already drawn held or
  slow. `.hide` and `.show` are drawn too, `.undo` puts every node back
  where it was before the step, in one frame, and `.redo` draws the step
  where it had settled. While a command waits its turn its node carries a
  busy ring. A node with edges in the graph that lead to something not
  shown says `+N`, in its tooltip and in the header when it is selected (no
  badge is drawn: there is no label overlay yet); the count is the engine's
  (`Session::not_shown`, `Shell::not_shown`, `WebShell.notShown()`). Each
  expansion is an action in `graphTimings()`. On the million-edge R-MAT
  dataset, from a `hop` result, a double-click's frame comes 118 to 190 ms
  after it in headless Chromium. The pane's view is now made with
  `createViewFromResult`, so that deltas apply to it. Such a view also
  draws the result's own highlights: a path's route is highlighted, with
  the rest dimmed, and a `hop`'s seeds are ringed (a seed alone dims
  nothing, so a neighbourhood and what is expanded from it stay at full
  strength). It costs more for a whole
  graph: at 1M edges the view's heap is 60 MiB (it was 16) and decoding the
  result is one 63 to 92 ms task on the page's thread.
- **Exploring a drawn graph from the terminal: `.expand`, `.hide`, `.show`,
  `.undo`, `.redo` and `.graph history`** (#440). The engine now keeps an
  explore session for the graph `.graph` opened
  (`ursa_engine::graph::view::Session`): the graph as it stands, with its
  `(label, key)` → node map and what is shown, and the history of steps.
  Each command is a line in the Web Shell's terminal, answers in one line
  (`+16 nodes, +41 edges`, or why nothing changed) and gives the change as a
  UGR delta for a view to apply. `.expand ID [in|out|both] [LIMIT n]` adds a
  node's neighbours that are not shown (`hop`), the 100 of highest degree
  first and then by key, so the same command always adds the same nodes, and
  the graph's edges among every node (`induced_edges`); expanding again adds
  the next ones. `.hide ID…` and `.show ID…|all` hide nodes and bring them
  back with their edges; `.undo` applies the inverse of the last step with
  no query, and `.redo` the step again. `--sql` prints a command's SQL
  instead of changing anything, and `.graph history` lists the steps. With
  no open graph, or an id that is not a node of it, the command says so.
  `ursa-shell` lists the commands in `.help` and runs them
  (`Shell::open_graph`, `Shell::explore`); `ursa-wasm` adds
  `WebShell.explore(command)` and the engine worker an `explore` op. The
  page's pane draws the deltas since #443.
- **`.graph … AS edges(…) | nodes(…) | path(…) | hops(…)`, `ON graph` and
  `LAYOUT`** (#434). The Web Shell's `.graph` takes three more clauses, in
  any order after its source, beside `NODES`, `SIZE BY` and `COLOR BY`.
  **`AS …`** says what a result's rows are and names the columns, in place
  of the rules (it is rule 0, and nothing is inferred), so a result whose
  columns have any names is drawn: `.graph SELECT a.id AS x, b.id AS y FROM
  … AS edges(x, y)`. The forms are `AS edges(src, dst [, weight])`, `AS
  nodes(id)`, `AS path(nodes [, edges])` and `AS hops(seed, id, distance)`;
  the refusal of a result that is no graph already named them. **`ON
  graph`** names the property graph the ids belong to: where `AS nodes` and
  `AS hops` read their edges, and what `SIZE BY pagerank` runs on for rows
  drawn as edges. **`LAYOUT force|rings|layers`** sets the layout, whatever
  the rule chose. A column that is missing or of the wrong type is an error
  that names it, lists the result's columns and their types, and says what
  the form needs; every other misuse (a form that is not one, the wrong
  number of columns, a clause given twice, a graph that is not there, rings
  for a drawing with no distances, a clause on a property graph) says what
  to write. `.help graph` lists the clauses. `ursa-engine`'s `graph::view`
  gains `As`, `Style::{shape, on, layout}`, `interpret_with` and `USAGE`.
- **`.graph` draws what a result means** (#433). After a graph query, the
  Web Shell's `.graph` (`ursa-engine`'s `graph::view`) now reads what each
  column is, from the `ursa.*` metadata the graph functions and `GRAPH_TABLE`
  write and else from its name and type, and draws the result by the first
  rule that matches: **paths** (`vertices(p)`, with `edges(p)` or
  `element_id(p)`, the steps of `shortest_path()`, or a list of ids) as the
  union of the rows' paths; a **`hop` result** (`seed`, `id`, `distance`) as
  its seeds and the nodes reached, with the graph's real edges among them
  and coloured by distance, where it drew a star; **edges** as before
  (`src`/`dst`, now also `source`/`target` and `from`/`to`, two pattern
  variables, or the first two id columns); **pattern matches** of three or
  more node variables as every edge of the pattern, where it drew only the
  first two columns; and **nodes** (`pagerank`, `algorithms`, a table with
  an `id`) with the graph's edges among them (`induced_edges`), sized by
  their first metric and coloured by their first category, where it refused
  or drew each id tied to its score. What is no graph says what its columns
  are and what would draw them. The pane's status line and the terminal say
  what the result was drawn as (`drawn as a path on karate (members,
  ties)`). A result's provenance (UGR) gains `roles` and `notes`, and its
  highlights carry the paths, the seeds and each node's distance or step,
  with the layout the rule asks for. A plain edge table is drawn as it was:
  the same nodes and edges, in the same order.
- **`.graph` is resolved in the engine** (#425). What turns a source and its
  `NODES`, `SIZE BY` and `COLOR BY` clauses into a graph moved from
  `ursa-wasm` to `ursa-engine` (`graph::view`), so the CLI and the notebook
  can draw what the web shell draws. It writes a `ursa_viz::model::GraphResult`:
  the ids as nodes of one label with typed keys, the edges, a node column
  for `SIZE BY` and a dictionary column for `COLOR BY` (every category, the
  largest first) which the encodings name, and the SQL and the rule that drew
  it (`edges`, or `graph` for a property graph). `GraphView::legend` gives
  the legend. `ursa-engine` depends on `ursa-viz` without its default
  features, so no GPU code is in the engine or the CLI; `ursa-viz` is now
  published with the engine's crates. SQL text is run through a `RunSql`
  the caller hands in (`ursa_sql::Sql`), since `ursa-sql` depends on the
  engine. In the web shell, `WebShell.graph` returns one UGR buffer, which
  the worker transfers and `graph.js` reads with `ursa-viz/ui/ugr.js` as
  typed arrays over it, in place of an array copied per getter. What
  `.graph` draws, its messages and its legend are unchanged.
- **An inspector in the graph view, and edge picking** (#444). Selecting a
  node in the web shell's Graph view opens a panel with its key, its degree
  as drawn and its neighbours in the whole graph, the values drawn, and its
  row of the vertex table, read with one query by key. A click within 4 px
  of an edge selects the edge, and the panel shows its ends and its row of
  the edge table. Several selected nodes show their count, the edges among
  them and a `WHERE id IN (…)` clause to copy. Buttons run `.expand`,
  `.hide`, a shortest path, and `.graph` with `COLOR BY` or `SIZE BY` a
  property, in the terminal; `i` moves the focus to the panel and Esc back.
  New: `ursa_engine::graph::view::inspect`, `Shell::inspect`,
  `WebShell.inspectNode` and `inspectEdge`, and in `ursa-viz`
  `interact::nearest_edge`, `pickEdge`, `selectEdge` and `selectedEdge`.
- **A spatial grid in the graph view: a pick reads the nodes near the
  pointer, and a zoomed-in frame draws the nodes in view** (#500). With the
  positions at rest, `ursa-viz` keeps a uniform grid over them and a pick
  or a hover tests the nodes in the cells around the pointer: 6 to 22 µs at
  a million nodes, where testing every node took 3.6 to 4.9 ms on every
  pointer move; the grid is built in 10 to 12 ms. An edge pick reads a grid
  of the edges by length. Zoomed in so that under half the nodes (and at
  most 65,536) are in view, the node pass draws those alone: under 3% of
  the instances at 1% of an R-MAT drawing. Every pick is the pick that
  tests everything, ties included, and the culled frame is the whole frame
  byte for byte; while a layout moves the nodes, picks test every node and
  frames draw every node, as before. A frame and a pick no longer add up
  every node's area to size the nodes. New in `ursa-viz`: the `spatial`
  module (`NodeGrid`, `EdgeGrid`, `Discs`), `View::prepare`,
  `View::pick_edge`, and in the wasm API `gridReady`, `rebuildGrid`,
  `nodesDrawn`, `setCulling`, `pickLinear` and `pickEdgeLinear`.
  `View::pick` takes `&mut self`.
- **Hover and selection in the graph view** (#438). In the web shell's
  `.graph` pane, a mouse or a pen over a node rings it and shows a tooltip
  (its key, label, `SIZE BY` and `COLOR BY` values and degree), looked up
  once a frame at most. A click selects a node, Shift+click adds one (or
  takes it out), and a click on empty space clears the selection; the
  selected nodes carry a ring and their edges are drawn wide. The pane's
  header, a live region, reads `Selected node 33: …` in place of the node a
  click named. Esc clears a selection before it closes the pane. The
  selection set is `ursa-viz`'s new `interact` module (no GPU), which the
  wasm view exposes as `select`, `selection`, `clearSelection`, `hover`,
  `hovered` and `selectionEdges`.
- **A highlight layer in the graph view** (#435): a path, a selection or a
  hover can be seen. `ursa-viz` keeps a flags byte per node (selected,
  hovered, pinned, dimmed, highlighted, hidden, seed) in a buffer of its
  own, and draws from it: a halo on highlighted nodes, a ring on a route's
  ends and on seeds, rings for the selection, the hover and pins, and
  nothing for a hidden node or its edges. Highlighted edges are instanced
  quads, 3 px wide with round ends, over the line list. While a highlight is
  set, everything else draws at 35%. `GraphView` gains `setHighlights`
  (UGR's path and seed sections), `clearHighlights`, `setSelection`,
  `setHovered`, `setPinned`, `setHidden`, `setFlags`, `flags`,
  `setHighlightEdges`, `nodePixel` and the `NodeFlag` bits; in Rust,
  `ursa_viz::highlight::HighlightState` (no GPU) and
  `View::set_result_highlights`, which reads a `GraphResult`'s highlights
  and removed nodes. `Theme` and `setTheme` gain `highlight`, `selection`
  and `pin`, at least 3:1 against the background in both built-in themes,
  and the shell's stylesheet the matching `--graph-highlight`,
  `--graph-selection` and `--graph-pin` tokens. It is all vertex buffers, so
  it draws on WebGL2 as on WebGPU. Setting a highlight uploads the flags
  that changed and 16 to 20 bytes for each highlighted edge and node, never
  the graph's edges; a selection of one node uploads 24 bytes. At 1M edges
  a frame with a path highlighted costs within 3% of one without
  (`ursa-viz/BENCH.md`). The shell does not drive the layer yet. `View`'s
  methods that upload (`step`, `set_positions`, `set_style`, `color_by`,
  `set_theme`) now take the device as well as the queue.
- **Making the graph view costs an upload, not a graph build** (#426). The
  page's view no longer builds a topology, an undirected adjacency and a
  layout state to read degrees and starting positions: degrees are counted
  from the edge list, the nodes start where a layout would seed them
  (`ursa_core::algo::fa2_seed_positions`), the edges go to the GPU a run at
  a time, and `createView` and `createViewFromResult` give the event loop a
  turn between compiling the shader, linking each pipeline and the uploads.
  At 46K nodes and 1M edges in headless Chromium, `createView` was one task
  of 190 to 350 ms on the page's thread and 50 MB of wasm memory; it is now
  no task over 50 ms and 16 MiB. `View::step` builds the adjacency on its
  first call. In Rust, `View::new` takes the queue as well as the device,
  `View::new_paced` and `View::from_result_paced` are what a page calls,
  `Renderer::new` takes the edge count and the caller writes the edges
  (`write_edges`), and `Graph::line_indices` takes a range.
  `tests/graph-timing.ts` prints the longest task while the view is made
  and fails over 60 ms. The shell keeps what its layout worker says while
  the view is being made, so a small graph's layout that ends first is not
  lost.
- **The graph view holds a million edges in 74 MB, not 164** (#501, with
  #492). On `.graph rmat` in the Web Shell (46,318 nodes, 1,000,000 edges)
  the page's view holds 17.9 MiB of WebAssembly memory where it held 59.6,
  and the layout worker 55.7 MB where it held 101; no task of the page's is
  over 60 ms while the view is made (decoding the result was one of 63 to
  92 ms); and a position update is copied twice on its way from the layout
  to the GPU, not six times. Layouts are the same, bit for bit.
  - **The page's view.** `createViewFromResult(canvas, bytes)` takes the
    `Uint8Array` and reads the result out of it a section at a time, with
    turns of the event loop between (`GraphResult::read_paced` over a
    `model::Source`, `View::from_ugr_paced`), so the buffer is never copied
    whole into the view's memory. A view made from a result keeps no second
    copy of the edges (`View::edges` reads the result's; `View::graph` is
    gone, for `n_nodes`, `n_edges` and `edges`). Edge labels and flags that
    are all zero hold nothing (`model::Sparse`, which `edge_label()` and
    `edge_flags()` now return); the key index is a table of node indexes
    over the result's own keys; `GraphResult::reserve` no longer doubles
    what it was asked to grow by a sixty-fourth; a paced view waits for the
    GPU to take each run of edges, so WebGL2's staging is freed as it goes;
    and `resultBytes()` writes the result into a `Uint8Array` a section at
    a time (`GraphResult::encoded`).
  - **The layout worker.** A layout reads a graph's undirected adjacency
    and nothing else, so that is all that is built
    (`UndirectedCsr::from_edges`, the same adjacency as
    `Topology::undirected` without the topology), and `Graph::topology` is
    `Graph::adjacency`. `Fa2Multilevel::new_lean`, which `LiveLayout` uses,
    holds the weights of a coarse level that grouping does not thin only
    while that level is laid out, and every level is released once the
    layout is past it: same positions at every step, for one more
    contraction for each such level between it and the graph (six at 1M
    edges on R-MAT, none for a graph whose levels shrink).
  - **An adjacency can travel with a result.** UGR has optional
    `edges.adjacency.offsets` and `.targets` sections
    (`GraphResult::to_bytes_with_adjacency`, `ugr::read_adjacency`,
    `ui/ugr.js`'s `edges.adjacency`), which `Layout.fromAdjacency` and
    `LiveLayout`'s `_on` constructors use as they are, checked in one pass
    (`UndirectedCsr::from_parts`) and with nothing sorted; the page hands
    one to its worker when a result has it. The engine does not write them
    yet: `.graph` numbers a drawing's nodes as it reads them, not as the
    graph's index does, so it has no adjacency in the drawing's numbering
    to give.
  - **Positions.** `Layout.positions()` and `GraphView.positions()` return
    a `Float32Array` filled straight from the layout's or the view's
    memory, and `setPositions` takes one and copies it once, into the
    positions the view keeps and uploads.
  - **The edge order of #495, within the same memory.** `Layout.edgeOrder`
    reads `src` and `dst` from the caller's `Uint32Array`s a run at a time,
    keeps the sort keys in a `BigUint64Array` outside its WebAssembly
    memory and sorts them there (`Fa2Multilevel::edge_order_keys` over an
    `OrderKeys`), so the worker's memory does not grow by the order (it
    grew by 11 MiB). On a lean hierarchy the weights it ranks by are
    counted again from the adjacency, two bytes an entry, and the order is
    the same; `edge_order` takes the input adjacency for that, and after
    the layout has come down a level gives the order by degree.
    `GraphView.setEdgeOrder` takes the `Uint32Array` and reads it a run at
    a time (`order::EdgeOrder`), and `orderEdges` writes 65,536 edges a
    call and waits for the GPU to take them, so the view does not hold the
    order or its staging (6 MiB). Ordering a million edges takes the worker
    510 to 620 ms where it took 285 to 325.
  - **Measured.** `graphTimings().memory` gives `{edges, view, layout}`,
    each instance's bytes and bytes an edge, and `tests/graph-timing.ts`
    fails over 20 MiB for the view or 60 MB for the worker on rmat.
    `ursa-viz/tests/memory_scale.rs` counts every allocation of a view and
    a layout at a million edges, in CI.
- **Scenes that change in place in the graph view** (#441): a view made
  from a graph result applies a delta in time proportional to the delta, not
  to the graph. `createViewFromResult(canvas, bytes)` takes a result as UGR
  and `GraphView.applyDelta(bytes, positions?)` a delta: new nodes and edges
  are written after the ones there are (the GPU buffers grow by doubling,
  what they held copied on the GPU), a removed node is hidden by its flag
  and a removed edge in its slot, and only the nodes whose radius or colour
  a delta changed are written. Sizes and colours follow the result's
  encodings (`size_by`, `color_by`; by degree without). Undo is the inverse
  delta (`invertDelta(bytes)`) with the positions saved before the step: no
  index changes, and a delta and its inverse leave the frame as it was, bit
  for bit, which the browser tests read back on WebGL2. `GraphView.info()`
  gives what a status line and a legend show (shown and hidden nodes and
  edges, what sizes the nodes, the colour legend with counts) and follows
  every delta. In Rust: `View::from_result`, `View::apply` and `apply_at`,
  `View::info`, and `ursa_viz::live::LiveResult`, the bookkeeping without a
  GPU. A delta of 100 nodes and 300 edges on a view of a million edges
  uploads 5 KB and takes 0.5 ms in Chromium (`ursa-viz/BENCH.md`).
  `scene::Graph` gains `append` and `truncate`, and builds its adjacency
  again only when a layout asks; `GraphResult` gains `reserve`, and taking
  nodes off its end no longer reads every edge. `Theme::colors` draws the
  category `u32::MAX` (none) in the node colour. The shell's `.graph` does
  not send deltas yet.
- **A benchmark for the graph view** (`ursa-viz/BENCH.md`). `bun run bench`
  in `ursa-viz/` runs the demo in Chromium on R-MAT graphs and grids of 1K
  to 1M edges, under WebGPU and WebGL2, and records time to first frame and
  to layout done (coarse to fine, and flat per iteration), synced frame times
  while panning and zooming (median and p95), pick latency, wasm and JS
  memory, and bytes uploaded; then the layout alone natively, on one thread
  and on all (`fa2_multilevel`'s new `bench` mode). It writes
  `bench/results.json`; `bun run bench:report` makes the tables. The
  baseline, from a container without a GPU: a first frame in 0.1 s up to
  100K edges and 1.1 s at 1M, a layout done in 8 s for a 1M-edge R-MAT
  graph and 32 s for a 1M-edge grid, wasm 1.4 times slower than native on
  one thread. Not in CI.
- **SQL: a result says what its columns are** (#431). Every graph function
  and `GRAPH_TABLE` marks the columns it returns with Arrow field metadata
  under an `ursa.` prefix, so a reader (the Graph view, a notebook) does not
  guess from names. No value, column name or type changes.
  - `ursa.role` is what a column is: `node` (an algorithm's `id`), `metric`
    or `category` (its output: `pagerank` is a metric, `louvain` a
    category), `seed`, `node` and `distance` (`hop`), `src`, `dst` and
    `step` (`shortest_path`), `walk`, `step` and `node` (`random_walk`), and
    in `GRAPH_TABLE` `node` (a node variable's key), `property`,
    `path_nodes` (`vertices(p)`), `path_edges` (`edges(p)`) and
    `path_elements` (`element_id(p)`). `ursa.graph` names the property
    graph, `ursa.label` the vertex or edge table, and `ursa.var` the pattern
    variable. A `GRAPH_TABLE`'s schema has `ursa.pattern`: the pattern's
    edges as JSON, each with its two node variables and its direction.
  - The metadata follows a column through `SELECT`, `AS`, `WHERE`,
    `ORDER BY`, `LIMIT`, `DISTINCT`, subqueries, views, joins, `UNION` and
    `GROUP BY` keys. A computed column (`round(pagerank, 4)`, `id + 1`) has
    none. In an inner join, a plain column equated with a node's key
    (`FROM members JOIN pagerank(g) USING (id)`) is marked as a node too.
  - `COPY … TO` a Parquet or an Arrow file keeps it: the file remembers its
    graph. `arrow_metadata(column, 'ursa.role')` reads it in SQL.
  - Docs: a "Result metadata" reference page.
- **SQL: `induced_edges(g, nodes => …)`, the graph's edges among a set of
  nodes** (#432). A traversal like `hop`: `nodes` is a list, a query of one
  column, or one id, and each row is an edge whose two ends are both in the
  set, as `src` and `dst` (in the direction the graph stores) and `edge`, its
  row in the edge table as `edges(p)` numbers it. Parallel edges are rows of
  their own, rows are ordered by `edge`, and an id that is not in the graph
  is on no edge. It reads the index (a stored one where there is one):
  the nodes are marked in a bitmap and each one's out-edges walked, so the
  time is the sum of the nodes' out-degrees, whatever the graph's size. The
  same rows from `WHERE src IN (…) AND dst IN (…)` on the edge table cost a
  scan of it. The columns carry the `ursa.*` metadata (`src`, `dst`, and a
  new role, `edge`). `ursa_core::algo::induced_edges` is the kernel.
  - In the browser's engine, on the 1M-edge R-MAT graph: the 4,832 edges
    among 5,000 nodes in 12 ms with the nodes from a query and 18 ms with
    them as a list, where the edge-table scan takes 190 ms; a two-ring `hop`
    neighbourhood and its 9,926 edges in 20 ms, where the scan form takes
    120 ms. From a stored index, natively, a fixed 20,000-edge answer among
    5,000 nodes takes 20, 21 and 27 ms on graphs of 125K, 1M and 4M edges
    (an unoptimized build; 32 times the edges, 1.3 times the time).
  - A list of 65 or more literal node ids (`seeds => [3, 17, …]`,
    `nodes => […]`, for every traversal) is planned as one column in memory
    instead of one expression per id: the same rows and the same errors,
    and 5,000 ids plan in a few milliseconds instead of 70. `EXPLAIN` shows
    it as `TableScan: node_ids`.
- **Parallel Louvain, opt-in: `louvain(g, parallel => true)`** (#387). In
  Python `ur.louvain(edges, parallel=True)`; in Rust a `parallel` argument
  to `ursa_core::algo::louvain` and `louvain_weighted`. Local moving runs in
  64 fixed sub-rounds of the seeded visit order: the nodes of a sub-round
  choose their community in parallel against the state at its start, and
  the moves are applied in order. The same seed gives the same labels on any
  number of threads, but not the labels the serial default finds, and
  NetworkX has no equivalent. The default stays serial and its results are
  unchanged, bit for bit.
  - Pinned instead by: the same labels and modularity bits on 1, 2, 3, 4 and
    8 threads; golden label hashes on karate, planted-partition and R-MAT
    graphs; and a mean modularity within 2% of the serial run's on the same
    graphs (measured: from 1.5% below to slightly above).
  - Two single-node communities in one sub-round could swap for ever, so a
    single node joins another single node of its sub-round only if that one
    has the lower id. A level stops when a sweep moves fewer than one node in
    1,000, or its real modularity gain (not the movers' estimates) is under
    1e-7, or after 64 sweeps.
  - Memory: each thread keeps a hash table sized to the degree of the node it
    is on (a dense array only for a hub as large as the graph), not one
    entry per node; each sub-round keeps a list of its active nodes, so late
    sweeps do not scan the graph; isolated nodes are skipped as in the
    serial run (#326). Peak memory is the serial run's.
  - On a shared 4-core machine: R-MAT at 80M edges in 22.3 s instead of
    41.9 s, and planted-partition graphs at 80M edges in 75.5 s instead of
    159.0 s (30% of edges between communities) and 123.3 s instead of
    333.9 s (60%), at 3.5 cores busy instead of 1.1, with the same peak
    memory and modularity from 0.7% below to slightly above the serial
    run's. On one thread it does about 1.7 times the serial run's work.
  - `examples/louvain_memory.rs` takes `--parallel`, and `--planted P` for a
    planted-partition graph with P% of edges between communities.
- **Parallel label propagation, opt-in: `label_propagation(g, parallel =>
  true)`** (#453). In Python `ur.label_propagation(edges, parallel=True)`;
  in Rust a `parallel` argument to `ursa_core::algo::label_propagation`. The
  frame of parallel Louvain: each sweep takes 64 fixed sub-rounds of the
  seeded visit order, the nodes of a sub-round vote in parallel against the
  labels at its start, and the new labels are written in order. The same
  seed gives the same labels on any number of threads, but not the labels
  the serial default finds (on a graph of at most 64 nodes it is the serial
  run), and NetworkX has no equivalent. The default stays serial.
  - Two neighbours of one sub-round would trade labels for ever (the
    two-colouring of synchronous label propagation), so a node does not
    read a higher label than its own from a node of its sub-round. Without
    that rule, 14 nodes of the R-MAT graph below still traded labels in the
    20th sweep; with it, the run stops after a sweep that changes nothing, in
    as many sweeps as the serial run (5).
  - Pinned by: the same labels on 1, 2, 3, 4 and 8 threads; golden label
    hashes on karate, planted-partition and R-MAT graphs, masked and not;
    and, on planted-partition graphs, a modularity no more than 1% below the
    serial run's and a community count within 2% of it (measured: within
    0.2% for both).
  - Each thread keeps a table sized to the degree of the node it is on, and
    each sub-round a list of its active nodes.
- **Serial label propagation is 2.7 to 3.1 times faster, with the same
  labels** (#453). A node votes again only once a neighbour has taken a
  label other than its own since its last vote; any other node would vote
  for the label it holds. On a shared 4-core machine, 32M edges, 20 sweeps
  allowed:

  | graph | before | serial now | `parallel => true` |
  |---|---|---|---|
  | R-MAT, 2^21 nodes | 11.0 s | 4.0 s | 2.3 s at 3.3 cores |
  | planted partition, 20% of edges between | 21.4 s | 7.5 s | 3.3 s at 3.6 cores |
  | planted partition, 50% between | 35.0 s | 11.2 s | 4.9 s at 3.7 cores |

  Peak memory is unchanged (605 MB, of which the graph is 575 MB) and
  8 MB more for the parallel run. Without a mask, a vote no longer reads
  the edge ids.

### Changed

- **SQL: graph function parameters and columns renamed, one name per role**
  (breaking, #415). The old names are not accepted. Each one gets a "did
  you mean" with its new name, and so do `k`, `max_hops` and `depth`:
  - `hop(n =>)` is `hop(steps =>)`, as in `random_walk`.
  - `random_walk(start =>)` is `random_walk(seeds =>)`, as in `hop`.
  - `random_walk(seed =>)` is `random_walk(random_seed =>)`.
  - The `node` column of `random_walk` is `id`, so `USING (id)` joins it.
  - The `hop` column of `shortest_path` is `step`, as in `random_walk`.

  `shortest_path` keeps `source` and `target`. A "did you mean" now names
  only a parameter that can take the value given:
  `random_walk(seed => [0])` points to `seeds`, and `seed => 7` to
  `random_seed`. The Python library's names are unchanged.
- **SQL: a literal node id that is not in the graph is an error** (breaking,
  #416). `hop(g, seeds => [99])`, `shortest_path(g, source => 0, target =>
  99)` and `random_walk(g, seeds => [99], …)` returned no rows, which looked
  the same as no path. They now fail and name the id: `hop(seeds =>): 99 is
  not a node of graph 'pg'`. For a list, the error names up to three
  missing ids and gives the count: `5 ids are not nodes of graph 'karate':
  95, 96, 97 and 2 more`. Ids from a subquery (`seeds => (SELECT …)`) are
  still skipped when they name no node. A notice on stderr says how many
  were skipped. To probe for a node, use a subquery or `g.nodes`.
  `induced_edges` still skips ids that are not nodes. `shortest_path` with
  `source` equal to `target` still returns no rows, since a path of no
  edges has no edge rows. Its reference entry now says so.
- **SQL: graph functions accept more argument forms** (#415). `direction`
  values are read in any case (`'BOTH'`, `'Out'`). `'undirected'` is
  refused with a hint to use `'both'`. `pagerank` and `betweenness` take
  `direction => 'in'`, which runs the same kernel on the reversed graph
  (SQL only: the Python verbs still take `'out'` and `'both'`).
  `connected_components(g, direction => …)` says to use `mode => 'weak'`
  or `'strong'`. Named arguments may be written `name = value` or
  `name := value` as well as `name => value`, as in `read_csv`, also inside
  `algorithms(…)`. The reference entry for `diameter` now says that its
  default (`approximate => true`) is a lower bound, and that
  `approximate => false` gives the exact value.
- **An empty `.parquet` file is an error naming it** (behaviour change: an
  empty Parquet file used to read as zero rows). DataFusion's listing
  skipped a 0-byte file before the footer check (#332) saw it, so
  `FROM 'empty.parquet'` returned no rows, and a glob or directory holding
  one read as if it were not there. Ursa now lists a Parquet table's files
  itself and stops at an empty one, as DuckDB and PyArrow do: `cannot read
  'empty.parquet': it is not a valid Parquet file: the file is empty`. It
  covers a file named directly and one found by a glob or a directory, in `FROM '…'`, `read_parquet`, `CREATE EXTERNAL TABLE … STORED
  AS PARQUET`, graphs over them and the Python scans, which name the file
  for a glob (`scan_edges('data/*.parquet'): 'data/b.parquet' is not valid
  Parquet (…)`). An empty CSV or JSON file is still skipped. A table is
  checked when it is created: an external table whose file becomes empty
  later reads it as no rows.
- **`hop`'s rows come back in no particular order** (behaviour change,
  #452). SQL `hop(…)` and Python `ur.hop(…).from_(…)` return the same rows
  as before, with the same distances, but not always in the same order: the
  nodes found at one distance from a seed may come back in another order,
  and the order can differ from one run to another (for example once the
  graph's in-adjacency has been built or read). Each seed's rows still come
  together, seeds in the order given, nearer nodes first, and the order does
  not depend on the number of threads. Add `ORDER BY` (in Python, `.sort`)
  where the order matters. `hop`'s reference entry says so.
- **Breadth-first searches switch direction on large levels: `hop`,
  `diameter`, `avg_path_length` and `bfs_distances` use 3 to 11 times less
  CPU on large graphs, with the same results** (#452). A level whose edges are a large
  share of the edges not yet read is now expanded bottom-up: each node not
  yet reached reads its edges the other way and stops at the first that
  leads to the level (direction-optimizing BFS, Beamer, Asanović and
  Patterson, 2012). A search from one source splits such a level across
  threads. Distances, reached sets, `diameter` and `avg_path_length` are
  unchanged: a new test pins hashes recorded before the change (karate, two
  R-MAT graphs, a disconnected graph, a sparse directed graph, a path; every
  direction, masked and not; several seed sets and depths; `hop`'s rows
  compared sorted), on one thread and four, and without `rayon`. Only the
  order of `hop`'s rows changes (above). In direction `out` a search goes
  bottom-up only when the in-adjacency is already built or stored; it never
  builds one for this. `shortest_path` keeps the top-down search, because
  which shortest path it returns depends on the order. On R-MAT graphs
  (shared 4-core machine, best of two runs, CPU-seconds):

  | graph | query | before | now |
  |---|---|---|---|
  | 64M edges, 4M nodes | full BFS from 3 sources, 1 thread | 2.30 s | 0.44 s |
  | 64M edges, 4M nodes | `hop`, n = 3, from the hub | 1.03 s | 0.14 s |
  | 64M edges, 4M nodes | `hop`, n = 3, `both`, 16 seeds | 28.8 s | 3.8 s |
  | 64M edges, 1M nodes | full BFS from 3 sources, 1 thread | 1.14 s | 0.10 s |
  | 64M edges, 1M nodes | `hop`, n = 2, from the hub | 0.34 s | 0.03 s |
  | 16M edges, 1M nodes | `avg_path_length`, 64 sources | 4.07 s | 1.06 s |

  A `hop` from many seeds that are not hubs gains less (16 seeds, n = 2:
  1.3–2.6×), as most of its time goes to the rows. Peak memory is the same
  within 1% (`avg_path_length` and `diameter` hold 1 byte per node per
  thread instead of 4).

- **A Parquet file's schema metadata is kept when Ursa reads it.** Ursa's
  sessions set `datafusion.execution.parquet.skip_metadata = false`, so the
  `ursa.*` column roles (#431) of a result written to Parquet come back with
  it when the file is read, as they do from an Arrow file, and `.graph` draws
  the file as it drew the result. DataFusion's default drops every Parquet
  file's metadata; `SET datafusion.execution.parquet.skip_metadata = true`
  restores that.

- **Graph function parameters are range-checked** (behaviour change, #416).
  A number with no meaning for its parameter was accepted and gave a
  plausible-looking result: `pagerank(g, damping => -1)` returned a negative
  PageRank, `max_iter => 0` the uniform start vector, `betweenness(g, sample
  => 2)` exact values and `sample => -1` wrong ones, `louvain(g, resolution
  => -1)` one community. Each is now an error that names the parameter, its
  range and the value: `pagerank(damping =>) must be between 0 and 1; got
  -1`. The ranges: `damping` between 0 and 1; `max_iter` (`pagerank`,
  `label_propagation`) at least 1; `tol` at least 0 (`tol => 0` still runs
  every iteration); `sample` (`betweenness`, `avg_path_length`) above 0 and
  at most 1; `resolution` above 0; and for the layouts `k` and
  `jitter_tolerance` above 0, `gravity` and `theta` at least 0. Every value
  inside its range computes what it did. The ranges are declared once, in
  the function catalog, so `ursa_functions()` has them (a `range` field in
  each parameter, NULL where any value is accepted), `.functions NAME` and
  the function reference show them, and the Python verbs that take these
  parameters (`ur.pagerank`, `ur.betweenness`, `ur.label_propagation`,
  `ur.louvain`) raise the same error, worded `pagerank(damping=) must be
  between 0 and 1; got -1`. Python's `ur.avg_path_length(sample=)` is
  unchanged.
- **SQL: a vertex table's key must identify one row** (behaviour change,
  #411). A vertex table with a duplicate or a NULL key is refused, with one
  message, by everything that reads it as a graph's nodes: the algorithms,
  statistics and traversals, `g.nodes`, and `GRAPH_TABLE` (`graph 'gs':
  vertex table 'v' has 1 row with a duplicate key (id = 1) and 1 row with a
  NULL key; a vertex table's KEY must identify one row. Deduplicate it in a
  view …`). SQL/PGQ requires a unique, non-null key, and DuckPGQ takes it
  from a primary key. Before, the graph was accepted and the three disagreed:
  the algorithms counted a duplicated key once and skipped a NULL key, while
  `g.nodes` and `GRAPH_TABLE` returned every row, so one node was two matches
  and `g.nodes JOIN degree(g)` repeated it; only `neighbors_agg(attribute
  =>)` noticed, with a message about `values =>`. `CREATE PROPERTY GRAPH`
  still accepts the table (it is read when a query runs); queries over it
  now fail until it is deduplicated, for example in a view with `SELECT
  DISTINCT ON (key) *`. An index build counts the rows as it numbers the
  keys; `g.nodes` and a `GRAPH_TABLE` node count the key column when the
  query runs (`EXPLAIN` reads nothing), once per version of a table's
  files: the count is kept for the session and, with a database, recorded
  beside its stored indexes (`indexes/vertex_keys.json`), and a stored index
  built from the same keys stands for it, so a later process, read-only
  included, reads only the files' metadata. A changed file is counted
  again; a table that does not read only files is counted by each query.
  Stored indexes of graphs with a vertex table are
  built again once, under a new key, so none built before the check is
  reused. Not covered: the keys of an edge table between two vertex tables
  are checked where a pattern reads those tables' rows, not in its index.
- **SQL: `GRAPH_TABLE` refuses a node label that contradicts its edge**
  (behaviour change, #410). An edge matches only between the vertex tables
  its edge table `REFERENCES`. `(a:Person)-[k:knows]->(b:School)`, where
  `knows` goes from students to students, joined `know.dst` to
  `School.school_id` on values that happened to be equal and returned rows
  for edges that are not in the graph. It is now an error that names the
  edge table, its vertex tables and the pattern as written. The standard
  gives such a pattern no rows; Ursa refuses it, as DuckPGQ does, since it
  is almost always a mistake, and an empty result would hide it.
- **SQL: `GRAPH_TABLE` refuses text left over after a `WHERE` condition or a
  `COLUMNS` item** (behaviour change, #409). `WHERE a.id = 0 b.id = 3` ran as
  `WHERE a.id = 0`, and `COLUMNS (a.id AS a nonsense, b.id AS b)` returned
  one column: the SQL parser stopped at the first token it could not use and
  the rest was dropped. Both are now syntax errors that name the token and
  its position in the pattern, for the pattern's `WHERE`, a node's or edge's
  `WHERE`, and `COLUMNS`. `KEEP …` and `ONE ROW PER …`, which were ignored
  the same way, are refused as not supported yet. Only queries that were
  already wrong are affected.
- **SQL: more of SQL/PGQ's and DuckPGQ's `GRAPH_TABLE` forms run**
  (#413, #414). Each was an error before, so no query that ran changes.
  - `COLUMNS` may be left out, or written `COLUMNS (*)`: every property of
    each named node and edge, in pattern order (`a.*, k.*, b.*`), as DuckPGQ
    returns them. A repeated name gets a suffix (`id`, `id:1`).
  - `<-[e]->` and `<->`, the standard's "left or right", mean `-[e]-` and
    `-`, since every edge of an Ursa graph is directed. The undirected `~`
    forms are refused: "Ursa's edges are directed; use -[e]- to follow them
    either way".
  - `element_id(a)` of a node is its key; `element_id(e)` of an edge is its
    row in the edge table, the number `edges(p)` lists (for the edge of a
    path with a variable; an edge read by a join is refused for now).
  - Graph predicates in `WHERE` and `COLUMNS`: `SAME(a, b, …)`,
    `ALL_DIFFERENT(a, b, …)`, `x IS [NOT] LABELED l`, and `a IS [NOT]
    SOURCE OF e` / `IS [NOT] DESTINATION OF e`.
  - `KEEP <selector or path mode>` after a pattern of one path is its prefix
    form: `MATCH p = (a)-[e]->*(b) KEEP ANY SHORTEST` is `MATCH p = ANY
    SHORTEST (a)-[e]->*(b)`. `ONE ROW PER MATCH`, the default, is accepted.
  - `CREATE PROPERTY GRAPH`: `REFERENCES t` without a column list names
    `t`'s key, when it is known (its `KEY`, its primary key, or another
    `REFERENCES`).
  - Clearer errors for what is not supported yet, in place of parser
    errors, debug dumps or a wrong variable: `KEEP` over several paths,
    `ONE ROW PER VERTEX` / `STEP`, aggregates in `COLUMNS`, a subquery in
    the pattern that reads a table the statement does not name, `LATERAL
    GRAPH_TABLE` and other references to tables outside the `GRAPH_TABLE`,
    the properties of a quantified edge variable ("stands for several
    edges"), and Cypher's property maps (`{name: 'x'}`) and ranges
    (`*1..3`), each with the SQL/PGQ to write. The label-expression error
    now points at #412.
  - A SQL/PGQ and DuckPGQ conformance suite (#299), `tests/conformance/`,
    in sqllogictest's format, with a reviewed list of known differences;
    `cargo test -p ursa-sql --test conformance` runs it.
- **Triangle counting uses about a third of the CPU, with the same counts**
  (#420). `triangle_count`, and so `clustering_coefficient` and the SQL
  functions over them, was the slowest step on the full Bluesky graph (1,828 s
  on 16 cores). The kernel still orients each edge toward its higher-ranked
  end, by `(degree, id)`, and finds each triangle once. Now the nodes are
  numbered by rank and each list holds ranks, so for an edge `u → v` only the
  entries of `u`'s list after `v` are read; a list of 32 entries or more is
  marked once in a per-thread position table and the lists it meets are looked
  up there; of two lists, one 8 times the other's length is searched, not
  merged; and each node's credits are added once per list entry, not once per
  triangle, so threads no longer write the hubs' counters all the time.
  Per-node counts are bit for bit the old kernel's: a new test pins them on
  ten graphs (hubs, a clique with leaves, R-MAT, self-loops, parallel and
  reciprocal edges, vertices with no edge, masks), recorded before the change,
  and the old kernel is kept in the tests as a reference. On R-MAT graphs on a
  shared 4-core machine: 16M edges (384M triangles) 35.3 to 12.6 CPU-s, 64M
  edges (6.19B triangles) 376 to 120 CPU-s. Nodes of degree under 2 get no rank, so the
  pass costs the same among 16M vertices with no edge (38.0 to 13.9 CPU-s).
  It adds 4 bytes per node of degree 2 or more, plus up to as much again per
  thread for the position tables.
- **Betweenness with a small sample holds half the scratch memory** (#454).
  With fewer than 64 sources per thread, the kernel ran `2 × threads` sources
  at a time, each with its own state of 24 bytes per node (more when
  weighted), all kept for the whole run: about 30 GB at Bluesky's size on 16
  threads. It now runs `threads` at a time, which keeps every thread as busy.
  Results are bit for bit the same (each node's sum is taken in source order
  whatever the window; the reference-kernel and thread-count tests cover it).
  On a 32M-edge, 2.1M-node R-MAT graph with 105 sources on 4 threads: peak
  RSS 1,019 MB to 814 MB (the graph alone is 576 MB), time unchanged (61 s
  and 60 s, within the noise of a shared machine).
- **Unweighted closeness uses a sixth of the CPU or less, with the same
  results** (#422). `closeness` ran one breadth-first search per node. It now
  runs 64 sources per pass, one bit of a 64-bit word per source (multi-source
  BFS, Then et al., VLDB 2014), so a node's adjacency list is read once per
  level on which any of the 64 searches reaches it, not once per search. Each
  source's distance sum and reach count are the same integers as before, so
  every score is the same `f64`, bit for bit, in every direction and under an
  edge mask: a new test pins golden hashes recorded before the change (karate,
  R-MAT, a disconnected graph with isolated nodes, a sparse directed graph, a
  long path; masked and not) and compares with a per-source search, and the
  thread-count test now covers unweighted closeness. Weighted closeness
  (Dijkstra) is unchanged. On R-MAT graphs of 65,536 nodes on a shared 4-core
  machine (best of two runs):

  | graph | before | now |
  |---|---|---|
  | 1M edges, `out` | 38.3 s, 119 CPU-s | 6.4 s, 19.8 CPU-s |
  | 1M edges, `in` | 62.8 s, 123 CPU-s | 14.0 s, 20.5 CPU-s |
  | 1M edges, `both` | 87.5 s, 309 CPU-s | 13.0 s, 34.9 CPU-s |
  | 2M edges, `out` | 92.6 s, 213 CPU-s | 15.9 s, 29.5 CPU-s |

  Each thread holds 16 bytes per node (was 4), plus its frontier list.
- **Unweighted Louvain holds about half the memory, with the same
  communities** (#450). An unweighted run's level-0 working graph stored an
  8-byte `f64` per adjacency slot for a weight that counts parallel edges
  (1, or 2 for a reciprocal pair). It now stores that count in one byte, 5
  bytes a slot instead of 12; a graph with more than 255 parallel edges
  between two nodes, a weighted run, and every aggregated level keep `f64`s.
  Local moving (serial and `parallel => true`) and the aggregation read
  either store through the same code, compiled once for each. Results are
  unchanged, bit for bit. On R-MAT graphs (4 shared cores), Louvain's peak
  heap went from 488 to 227 MB at 20M edges and from 1,295 to 630 MB at 50M
  (peak RSS 1.72 → 1.11 GB), serial or parallel, at the same speed or
  slightly faster; weighted runs are unchanged.
- **SQL: a new process no longer hashes every node id of a stored index
  before its first query** (#421). Loading a stored index rebuilt the
  id-to-node hash table from the stored ids, one id at a time on one core:
  0.4 s for 2M string ids, 5.5 s for 20M, in every new process, even for a
  `hop` from one seed, which undid most of the gain of mapping the file
  (#382). Now the table is stored in the index file and used as it lies
  there, and the id column is borrowed from the mapped file instead of
  copied to the heap. On a graph of 20M nodes with 32-byte string ids and
  30M edges (4 shared cores), in a new process each time: a 1-step `hop`
  from one seed takes 0.29 s (was 7.0 s) and 1.06 GB at peak (was 1.80 GB);
  `count(*) FROM degree(g)` 0.57 s (was 6.95 s); PageRank 22.6 s (was
  32.5 s) and 3.21 GB (was 3.95 GB). What a load still reads is the
  per-node sections, to check their CRCs and that the ids are UTF-8, on all
  cores. Results and node numbering are unchanged.
  - **Index file format version 4**: version 3 plus one section, the ids'
    lookup table (an open-addressing table of `u32` node indexes, 6 bytes a
    node; its layout and hashes are fixed and documented in
    `ursa_core::id_map`). The file of the graph above grows from 1.52 GB to
    1.64 GB, and building and storing its index takes as long as before.
  - **Indexes stored by 0.11 (version 3) and 0.10 (version 2) keep
    loading.** They have no table, so one is built in memory, but only when
    a query first looks a node up by its id (seeds, sources, a join on ids):
    an algorithm over the whole graph never builds it, and a `hop` on the
    version 3 file of the graph above takes 2.1 s. The first writer to load
    such a file rewrites it as version 4, with the notice `rewriting the
    stored index for g in club.ursa (…) in the current format: …`.
  - `ursa_core::IdMap::from_stored_ids` and `IdMap::lookup_table` are the
    two halves of this; `IdMap::from_user_ids` still interns eagerly.
- **SQL: `GRAPH_TABLE` path searches are about twice as fast from one start
  node, and run in parallel from several, with the same rows** (#451). The
  search copied each node's adjacency list (two lists, merged into a third,
  for an undirected edge) before reading it, and looked up and counted a
  per-edge state, through a `match` on how the states were stored, before
  the cheap test that rejects most edges. Now it reads the lists where they
  lie (an undirected step merges the two as it reads them), tests first, and
  is compiled once per kind of state table, with the loop's branches decided
  per search. `ANY SHORTEST` keeps one bit per state instead of 8 bytes, so
  its table is dense at any size; the other tables stay dense up to 16 bytes
  a node of the graph (or 512 MiB) instead of a fixed 2^26 states, and the
  map past that, the target slots and the per-target counts use FxHash
  instead of SipHash. Each query no longer copies the index's whole id column
  to build its result (`concat` of the starts and every node's id): a
  point query on a stored index reads only the ids of the nodes its paths
  pass. From several start nodes, the searches run on all cores, one walker
  per thread, each with its own state table (at most 1 GiB of them
  together), and their rows are appended in start order; when
  `ursa.max_paths` stops the query, and with which error, is what searching
  one start after another gives (each start is checked against the exact
  count of the paths before it). Rows, their order and the `expanded`
  metric are bit for bit as before: a new test pins every row of a matrix
  of searches (directions, selectors, modes, bounds, start sets, targets,
  limits, four graphs), recorded before the change, on one thread and on
  four, and another the rows of SQL path queries from a built and a stored
  index. On R-MAT graphs with a stored index, in a new process each time
  (wall, shared 4-core machine): from node 0, `ANY SHORTEST ->{1,3}`
  0.88 → 0.44 s at 32M edges, `ANY SHORTEST ->*` 0.87 → 0.39 s (with
  `vertices(p)` 0.98 → 0.55 s), undirected `{1,2}` 1.22 → 0.62 s; one pair
  0.10 → 0.03 s with 30-byte string ids; from 16 start nodes, `{1,3}`, 16.4M
  paths, 12.7 → 2.2 s (12.7 → 5.5 CPU-s); 64 starts that reach the limit
  fail after 7.6 → 1.1 s. Peak memory is about the same.
- **Louvain aggregates its first level in less memory** (#359). Collapsing
  each community into a super-node ran while the level-0 graph was held, and
  grew its output in per-block vectors that were then concatenated. It now
  counts each community's neighbouring communities first and writes the
  aggregated graph straight into arrays of its exact size. And when every
  weight is a whole number (any unweighted run, or integer weights), each
  node's edges are first collapsed in place to one entry per neighbouring
  community and the level-0 arrays shrunk, before the aggregated graph is
  allocated: every sum there is exact, so the regrouping changes no bit.
  Results are unchanged, bit for bit. On an R-MAT graph of 100M edges
  (4.3M nodes), Louvain's peak heap went from 3,704 MB to 2,594 MB
  unweighted and from 4,928 MB to 3,757 MB weighted, and peak RSS from 4.13
  to 3.42 GB and from 5.50 to 5.36 GB, at the same speed. (Much of the old
  vectors' slack was never written, so it was never resident: RSS falls
  less than the heap.) Unweighted, the peak is now local moving on the
  level-0 graph; weighted with inexact weights, it is still the first
  aggregation, now holding just the level-0 and level-1 graphs.

### Fixed

- **Shell: the DuckDB dot-commands people reach for first** (#418).
  - `.mode markdown` writes a Markdown table, as DuckDB does (names centred,
    a number column's separator ending in `:`, `NULL` for a null; a `|` in
    a value is `\|`). `.mode line` writes one `column = value` a line, a
    blank line between rows. Both are `--format markdown` and `--format
    line` too.
  - DuckDB's mode names work: `duckbox` and `box` are `table`, `jsonlines`
    is `ndjson`, `lines` is `line`, in `.mode` and `--format`.
  - `.output FILE` sends what the shell prints to a file until `.output`;
    `.once FILE` for the next command only, so the output of `SHOW GRAPHS`
    or `DESCRIBE GRAPH` can be saved too.
  - `.schema ?PATTERN?` prints the statements that define the database's
    views, external tables and graphs (the session's views without a
    database file), each ending with `;`.
  - `.headers on|off` turns the header row of `csv` and `tsv` on or off.
  - `.help` names the DuckDB aliases. `.nullvalue`, `.separator`,
    `.databases` and `.shell` are not added.
- **SQL: loose ends of unavailable objects** (#401, after #381).
  - `g.edges` and `g.nodes` of an unavailable graph fail with the graph's
    message, as its functions, `GRAPH_TABLE` and `DESCRIBE GRAPH` do; they
    said "table not found".
  - The notice's remedy follows the cause: `or restore the file` for a
    missing file, `or fix the cause and open the database again` for
    anything else (expired `s3://` credentials, a network error, a file
    without the columns a view reads).
  - Repairs reach dependants: after `CREATE OR REPLACE` or `DROP` of an
    object, the objects unavailable because they use it are defined again
    from their catalog statements, so repairing a view brings back the views
    and graphs over it without reopening the database. One that still
    fails says why, and is tried again after the next change.
  - `CREATE OR REPLACE EXTERNAL TABLE` over an unavailable table, with a
    definition that fails too, keeps the table (unavailable, as it was); it
    disappeared for the rest of the session.
- **SQL: `SHOW GRAPHS` lists unavailable graphs, with a `status` and a
  `reason`** (behaviour change, #401). A graph of the database that could
  not be defined when it was opened (a file it reads was moved) was left
  out, so it looked lost, and `CREATE PROPERTY GRAPH` with its name said
  "already exists" for a graph nobody could see. It is now listed from its
  stored definition, as DuckDB lists a view over a missing file, and two
  columns are added after `vertex_key`: `status`, `ok` or `unavailable`,
  and `reason`, NULL for a usable graph and otherwise the notice's message
  after `graph g is unavailable: ` (`no file found at '…'; DROP PROPERTY
  GRAPH g or restore the file`). A vertex key the stored definition leaves
  out is NULL for such a graph. `.graphs` shows the same. `SHOW TABLES`
  already listed unavailable views and tables.
- **A truncated or fake `.parquet` file is an error, not a crash** (#332).
  A file whose footer claims more metadata than the file holds (a
  truncated download, a file still being written, `PAR1PAR1`) made the
  parquet crate subtract with overflow: a panic in a debug build, a garbage
  read in a release build. Ursa now checks each Parquet file's ends before
  the parquet crate reads it (at least 12 bytes, `PAR1` at both ends, a
  metadata length that fits) and names the file: `cannot read 'x.parquet':
  it is not a valid Parquet file: it is 8 bytes, and a Parquet file is at
  least 12`. It covers `FROM 'x.parquet'`, globs, `read_parquet`, `CREATE
  EXTERNAL TABLE … STORED AS PARQUET`, graphs over them, and the Python
  scans (`scan_edges('x.parquet')`: `the file is not valid Parquet (…)`),
  in the CLI, Python and the browser alike. arrow-rs fixed the overflow in
  parquet 60; Ursa is on 59 until DataFusion moves.
- **SQL: `DESCRIBE FROM t` lists the columns** (#417). It returned a table
  of no rows, for a table or a file (`DESCRIBE FROM 'edges.csv'`): the
  FROM-first rewrite did not run under `DESCRIBE`, so the statement described
  a query of no columns. `DESC FROM t`, `EXPLAIN ANALYZE FROM t` and
  `EXPLAIN VERBOSE FROM t`, which failed to parse, work too.
- **SQL: an edge table's endpoints may be integers of different widths**
  (#416). `SOURCE KEY (src) DESTINATION KEY (dst)` with an `INT` and a
  `BIGINT` column was refused ("must have the same type"), though a vertex
  key of another width was accepted and node ids are `BIGINT` whatever the
  stored type. Any two integer types are now one graph, as are two string
  types; an integer against a string is still an error.
- **Ursa Web Shell: `.graph` no longer draws scores or paths as nodes**
  (#427). The two columns `.graph` reads as each edge's ends must hold ids:
  integers, strings or dates, and, when they are the first two columns
  rather than `src` and `dst`, both of one kind. A float, a boolean, a list
  or a struct is refused, naming the columns and their types and what to
  type instead. After `SELECT * FROM pagerank(karate) LIMIT 5`, `.graph`
  drew five edges from each id to its score; after an `ANY SHORTEST` query,
  one edge from a number to a list. Now: `cannot draw the first two columns
  (id: Int64, pagerank: Float64) as edges: 'pagerank' is a number that is
  not whole (Float64). … To draw an algorithm's result, draw the graph and
  size or colour it: .graph NAME SIZE BY pagerank. To draw other rows, name
  the ends: .graph SELECT … AS src, … AS dst FROM …`. Columns named `src`
  and `dst` of those types are refused the same way. Two integer or two
  string columns draw as before.

## [0.11.0] — 2026-11-19

### Added

- **Ursa Web Shell: a guided tour, and "Try it live" links from the docs**
  (#391, and the discoverability half of #390). The Datasets menu's first
  item, `Tour: the karate club` (also `.tour`, or `?dataset=tour` in the
  URL), tells one story in five steps, each with a comment for a newcomer:
  the club's data and its property graph, PageRank (the two leaders come out
  on top), Louvain (its two factions match the club's real split for 33 of
  34 members), a drawing of the club, and every shortest path between the
  two leaders with `GRAPH_TABLE … ALL SHORTEST`. Its tables fit a phone. The
  karate dataset stays as it was, next to it. Each dataset now ends with a
  comment that says how to draw it (`.graph lesmis`; for rmat, that the
  layout takes a few seconds), and `.help` starts with `.tour` and `.graph`.
  The README, the SQL docs' landing page and the website (its landing page,
  the docs' overview, Introduction and Quickstart) link to the shell with
  their example preloaded, as a Share link that shows its statements and
  runs them on `y`, or with `?dataset=`. `web/scripts/share-link.ts` makes
  such links, encoded as the shell's Share does. The e2e test runs the tour
  on a phone and replays every docs link.
- **Ursa Web Shell: a start hint.** Under the banner, one line points to the
  sample graphs: `Pick a sample graph from the Datasets menu, or type
  .dataset karate` (broken between words on a narrow screen).
- **Ursa Web Shell: the browser e2e suite runs in CI** (#392). The "Ursa
  Shell (browser e2e)" job builds the engine and the page, stages the sample
  datasets locally, serves them as the Worker does and runs `web/tests/e2e.ts`
  in headless Chromium, on pull requests that touch the shell or the crates
  in it; screenshots and logs are uploaded when it fails.
- **Ursa Web Shell: the Graph view.** `.graph` draws the last result as a
  graph in a pane beside the terminal (under it on a phone), and so does
  the new Graph button: each row is an edge from its `src` column to its
  `dst` column, or else from its first column to its second, with ids of
  any type. `.graph QUERY` draws a query's result and `.graph NAME` a
  property graph (every edge table, and every vertex, edges or not) or a
  table. The shell says what it draws, `Drawing 78 edges, 34 nodes (Esc
  closes)`, and keeps the keys: queries can be typed while the graph shows,
  and the terminal refits to its half. The drawing is `ursa-viz`'s (WebGPU,
  or else WebGL2), its ForceAtlas2 layout converging live in a worker,
  nodes sized by degree: drag or the arrow keys pan, the wheel or `+` and
  `-` zoom, a double-click or `0` fits, and a click names a node. It is
  ink on white by day and starlight by night. Esc or the close button
  closes it; New and the Datasets menu do too. It is loaded on the first
  `.graph` only (about 1 MB gzipped), and draws at most 2,000,000 edges.
  `WebShell.graph(text)` gives the page the graph: node ids mapped to
  dense indexes in the order they are first seen, with clear errors when
  there is nothing to draw.
- **Ursa Web Shell: sizes, colours and a legend for the Graph view**
  (#389). `.graph [SOURCE] [NODES (query)] [SIZE BY x] [COLOR BY y]`:
  `.graph karate SIZE BY pagerank COLOR BY louvain` sizes nodes by PageRank
  and colours them by Louvain community. x and y name a column of `NODES
  (SELECT id, … FROM …)`, a vertex column of the property graph, `degree`,
  or a per-node algorithm, run on the graph with defaults through
  `algorithms(G, …)` and joined on id. A query or the last result takes
  `NODES` and `degree` only. Errors say what fits: an unknown name lists the
  graph's columns and the algorithms, `SIZE BY` text suggests `COLOR BY`,
  and too many categories suggests `SIZE BY`. `COLOR BY` colours the eight
  largest categories and draws the rest as "other"; the pane's legend names
  what sizes the nodes and each colour's category and count. The engine does
  it all (`WebShell.graph` returns `size`, `color` and the legend; with no
  clause, the graph as before).
- **Ursa Web Shell: the Graph view in each theme's own colours.** The view
  draws on the theme's background with its own edge ink and a categorical
  palette stepped for white and for the dark sky, so the CSS inversion is
  gone; switching the theme recolours an open view. `ursa-viz` has
  `setTheme({background, edge, node, palette})` and a `Theme` in Rust, and
  its `Layout` a `levels` getter.
- **Ursa Web Shell: the Graph view says how far it is, and draws sooner**
  (#390). The pane shows "Loading graph view…" within a moment of Enter,
  then "Laying out · level k of n", then the counts and "Done". `ursa-viz`
  and the layout worker start loading while the engine runs the query, the
  layout gets the graph before the view is built, and nothing is drawn
  before its first positions: `.graph rmat` (1M edges) first draws 0.95 s
  after Enter in headless Chromium, from 4.6 s, and finishes its layout at
  6.0 s, from 12.1 s.
- **A new website for Ursa SQL, in `site/`**:
  a landing page at `/` and the docs at `/docs/`,
  built with Astro and Starlight and laid out after duckdb.org's docs, ready
  to deploy as Workers static assets (worker `ursa-site`; not deployed yet).
  The docs are the eight `docs/sql/` pages, regrouped under Get started and
  Topics. `docs/sql/` stays, served by the Zensical site, until the cutover.
  - `ursa-cli`'s docs test runs the SQL on the new pages too
    (`site_docs_run`, with `{/* skip */}` for MDX), and
    `function_reference_is_current` checks the site's copy of the function
    reference as well. CI builds the site.
  - Zensical builds into `zensical-site/` instead of `site/`, which is now
    the new website's source.
- **Coarse-to-fine ForceAtlas2, and the graph view lays out with it.**
  `ursa_core::algo::layout_fa2_multilevel` and its incremental form
  `Fa2Multilevel` coarsen the graph (heavy-edge matching, with a hub's
  leftover leaves joining it, and isolated nodes set aside on a ring), lay
  out its 50-node top level, then refine each finer level in a few
  iterations. The output is the same bits on any thread count, and however
  the work is split into steps. On one core a 10,000-node grid comes out as
  a flat sheet in 2 s, where flat ForceAtlas2 leaves it folded after 1,500
  iterations; a 16K-node R-MAT graph is as good in 3.5 s as flat after 17 s;
  clustered graphs separate as well as flat. The `ursa-viz` worker uses it by
  default (`&multilevel=0` in the demo for flat), drawing every node from the
  first frame: a 1M-edge R-MAT graph takes shape in about 8 s in the browser,
  where flat needs minutes. `Fa2State` gains `step_weighted` (an attraction
  weight per edge) and `from_positions` (start positions and masses);
  `layout_fa2` and `layout_fr` give the same bits as before.

### Changed

- **SQL: a stored graph index is memory-mapped, not read whole** (#382).
  Loading one read the whole file on one core, so at full scale (2.42B
  edges, an 18.6 GiB index) every query in a new process paid 15 s, even a
  `hop` that touches a few thousand edges. Now the index file is mapped
  (Linux, macOS): a traversal or path search reads only the adjacency lists
  it visits, and an algorithm over the whole graph reads the file at the file
  cache's speed, on all cores. On a 250M-edge graph (a 1.9 GiB index), a
  1-step `hop` in a new process takes 0.16 s (was 6.6 s) and 0.2 GB of
  memory (was 2.4 GB); `degree` 0.33 s (was 6.7 s); PageRank 2.8 s (was
  18 s). Results and node numbering are unchanged. On Windows, which cannot
  replace a mapped file, the index is read whole as before, but on all
  cores.
  - **Index file format version 3.** The layout is version 2's (raw
    little-endian arrays at 64-byte-aligned offsets); each section now has
    its own CRC-32 in the section table, and the trailer's CRC covers the
    header, key and table. Loading checks those and the per-node sections
    (offsets, node ids) at once; the edge arrays' CRCs are checked, in
    parallel, before a whole-graph algorithm runs, and a mismatch drops the
    stored index and builds it again, with a notice. A traversal relies on the
    checked offsets and the kernels' bounds checks instead.
  - **Indexes stored by 0.10 keep loading** (read whole and checked, as
    before), and the first writer to load one rewrites it as version 3, with
    a notice (`rewriting the stored index for g in club.ursa (…) in the
    current format: …`). Version 1 files are still built again.
  - A stored index is still never changed in place (a new one is renamed
    over it, an eviction removes it, a chunk is only appended), so a process
    keeps reading the index it mapped while another process replaces it.
    Mapped pages count in a process's RSS once read, as shared, reclaimable
    file cache.
- **SQL: an index build interns a vertex table's keys while it interns the
  edges, not before them** (#385, N49). With the edge scan parallel (#351),
  reading the keys first was the serial part of a build with a vertex table:
  a `.csv.gz` decompresses on one core, and the edges waited for it. Now the
  keys and the edges are read and interned at once, on threads of their
  own: the edges with a provisional numbering, until the last key is in;
  then those are renumbered into the keys' numbering (one lookup per
  distinct endpoint, then in place, in parallel) and the rest go straight
  into it. The node numbering, the edges kept and the stored index are byte
  for byte the ones interning the keys first gives, wherever the switch
  falls; a test checks it with the keys in CSV, gzipped CSV and Parquet. On
  4 cores, 96M edges behind a filter over 160M rows of zstd Parquet and a
  40M-key vertex table: 19.8 s → 18.6 s with the keys in a 1.1 GiB
  `.csv.gz` of three columns (its single-core decompression, about 14 s, is
  now most of the build); a small `.csv.gz` or Parquet of the keys is as
  before, within noise. The browser still reads the keys first.
- **SQL: the build's read-ahead is a setting, scaled and capped**
  (#385, N45). The partitions an index build decodes ahead of the one it is
  interning held up to a fixed 1 GiB, which raised a build's peak memory by
  about 0.7 GB. It is now `ursa.build_read_ahead`: `auto` by default, 256 MiB
  per partition of the source (so 1 GiB from 4 partitions up, as before), at
  most an eighth of the memory available to the process (`MemAvailable`, or
  the cgroup's limit if lower), or a size `SET` for the session; `0` reads
  the partitions one after another. A smaller read-ahead costs time: on the
  96M-edge build above (4 cores), 1 GiB took 8.6 s at 4.2 GB peak RSS, 512
  MiB 9.5 s at 3.8 GB, 256 MiB 9.7 s at 3.4 GB, and `0` 10.4 s at 3.1 GB.
  The index is the same under any value.
- **Weak and strong connected components run in parallel, with the same
  labels** (#383). Both kernels ran on about one core (63 s and 82 s on the
  full Bluesky graph, on 16 cores). Weak components now find, per thread and
  range of edges, the edges that join two union-find sets, and replay only
  those through the serial union-find, so every root is the one the serial
  kernel picks. Strong components are found in parallel by trimming and
  colouring rounds, over out-edges only (no transpose), and a serial DFS in
  Tarjan's order, testing one bit per edge, then names each by Tarjan's root.
  Labels are bit for bit the serial kernels', which tests pin per node and
  compare at several pool sizes. On a 256M-edge R-MAT graph on a shared
  4-core machine: weak 10.4 s to 6.3 s, strong 21.1 s to 13.8 s (the strong
  kernel's serial DFS takes 0.25 s of it), with 120 MiB more heap at most
  for weak and 70 MiB less for strong, on a 2 GiB graph. The serial kernels
  still run on one thread, below 65,536 edges, and without the `rayon`
  feature. `Linked::of`, run before every compact kernel, also no longer
  makes an atomic update per edge.
- **SQL: a database always opens** (#381, N44). A catalog statement that
  fails when the database opens, such as a view over a data file that was
  moved, renamed or deleted, or a database copied without its files, no
  longer makes the database unopenable (`cannot open m.ursa: statement 1 of
  its catalog failed`), with every statement, `DROP` included, failing the
  same way. The object it defines is unavailable instead, and one notice
  says why: `ursa: view v is unavailable: no file found at '…/t.csv'; DROP
  VIEW v or restore the file`. Everything else works, in a writable or a
  read-only open; `SHOW TABLES` and `.tables` still list it, and using it
  fails with that message, as a broken view does in DuckDB. A view or graph
  that uses an unavailable object is unavailable too, with its own notice.
  `DROP` (with or without `IF EXISTS`) and `CREATE OR REPLACE` repair it.
  Its statement stays in the catalog as it was, so restoring the file and
  opening the database again brings it back.
- **SQL: `SHOW ursa.index_storage_limit` shows just the value** (behaviour
  change, #381, N46), `21GiB` or `8GiB`, like every other setting, not
  `21GiB (the default: …)`. Where it comes from starts its description,
  which `SHOW ursa.index_storage_limit VERBOSE` and `SHOW ALL VERBOSE` show.
  The default limit is rounded down to a multiple of 4 GiB (it was a whole
  GiB), so it no longer moves between runs as the free space changes a
  little.
- **SQL: storing an index's reverse adjacency is said** (#381, N47). When
  the database closes and appends the reverse adjacency (or evaluated
  weights) to a stored index, `ursa.notices = 'all'` says `stored the
  reverse adjacency of g in club.ursa (+1.0 GiB, 2.3 GiB in all)`, and
  `'on'` says it too when it brings the stored indexes to 90% of
  `ursa.index_storage_limit` or more. A chunk that cannot be written is
  said at `'on'`.
- **`ursa`: a string inside a list, struct or map is quoted in its text**
  (behaviour change, #386), as in DuckDB, so different values print
  differently in CSV, TSV and the table: `['a, b', 'c']` is `['a, b', c]`
  and `['a', 'b', 'c']` is `[a, b, c]`, which both were `[a, b, c]`, and
  `['x]', NULL, 'NULL']` is `['x]', NULL, 'NULL']`, which was
  `[x], NULL, NULL]`. A string is quoted when it is empty, is `NULL` in any
  case, starts or ends with whitespace, or holds any of
  `' " \ , : = [ ] { } ( )`; a `'` or `\` in it is escaped with `\`. Struct
  field names and map keys follow the same rule, and a null inside a nested
  value is `NULL` in the table too. The browser shell's table and CSV export
  do the same. JSON stays the lossless format for nested results.
- **SQL: `EXPLAIN` no longer draws the scans a held index skips** (#384,
  N48). Under a path search whose index the session holds, the edge and
  vertex scans are now counted on its line rather than drawn as its
  children: `PathSearchExec: graph=g, search=…, index=stored, sources: 2
  files, not read`. A path search over an index not held, and `EXPLAIN
  ANALYZE`, are as before.
- **SQL: `ANY SHORTEST` counts the paths it keeps, and the path limit is a
  setting, `ursa.max_paths`** (#384, N50). A path search stopped at a fixed
  10M paths, counting every partial path it held, and told an `ANY
  SHORTEST` query to use `ANY SHORTEST`: from one well-followed Bluesky
  account, the `{1,3}` histogram failed, where `hop` answers at once. Under
  `ANY SHORTEST` (and `SHORTEST k`), whose search holds at most one (`k`)
  partial path per node, the limit now counts the paths kept, never fewer
  than one (`k`) per node of the graph, so one start node is never refused.
  The limit is `SET ursa.max_paths = …` (default 10000000; 0 for none), and
  the error names it, with the remedy that fits the query: a lower upper
  bound or `ANY SHORTEST` without a selector, `hop(…)` with one.

### Fixed

- The browser shell's accessibility, look and onboarding. Tab and Shift+Tab
  move the focus out of the terminal (they inserted spaces, so the keyboard
  could not leave it), and the Datasets menu is a menu button: arrow keys,
  Home, End, Enter, Space and Escape. A click on the theme toggle, Import,
  Share, New or a dataset hands the keys back to the terminal; from the
  keyboard the focus stays put. The grey text (types, footers, nulls) is
  5.5:1 on white (it was 3.6:1). The logo is drawn at a legible size, the
  favicon has no white tile and follows a dark browser, and the scrollbars
  take the theme. On a phone the bar is one row (icons for New, Share and
  Import under 420px), the terminal's input is 16px so iOS does not zoom
  in, and a dataset's SQL is broken at spaces to fit the screen rather than
  wrapped mid-word. Each dataset explains its steps in `--` comments at the
  prompt, and the R-MAT dataset turns `.timer on`.

- The browser shell's line editor:
  - CJK and emoji take two cells and combining marks none, so the cursor is
    where the characters are, and a long CJK line that wraps is drawn once
    (it left a copy of its prompt for each edit). An emoji sequence (a ZWJ
    family, a skin tone, a flag) is one character on screen, and Left,
    Right, Backspace and Delete move over and delete what is seen as one
    character whole; they split emoji into broken halves.
  - A line of several that fills the terminal's width exactly no longer
    leaves an empty row after it.
  - Resizing the window redraws what is being typed for the new width at
    once; it was left as the terminal rewrapped it until the next key.
  - A line typed and run before the highlighter answered is coloured in the
    scrollback; it stayed plain. Late replies for text since changed are
    dropped.
  - Shift+Enter adds a line without also sending the line to the shell.
  - `.help shortcuts` lists every key the editor knows, and only those:
    Left and Right, Home and End, Backspace and Delete, Tab and the Ctrl
    keys were missing, and Up and Down move between the lines typed first.

### Security

- **The browser shell is safer to open from a link.** A shared link
  (`#run=`) lists its commands and asks `Run N shared commands? [y/N]`; only
  `y` runs them, and a link's `.export` is skipped, so it cannot download
  files. Control characters (ESC above all) in a replayed command are shown
  as escapes (`\u{1b}`), and `.print` writes them so in the CLI too, keeping
  lines and tabs, so text cannot move the cursor or restyle the terminal.
  Import takes any file name (`données.csv`, `a#b.csv`, `order.csv`), and
  its errors print below the prompt instead of over it. The Worker answers
  a path with a malformed `%` escape with 404, not 500, and every response
  carries a Content Security Policy (`frame-ancestors 'none'`, the page's
  own scripts, fonts and fetches only), `X-Content-Type-Options: nosniff`
  and `Referrer-Policy: no-referrer`; the local preview server sends the
  same, and the e2e test checks them and that the page runs with no
  violation.

## [0.10.0] — 2026-11-17

### Added

- **`ursa`: shell fixes.**
  - A null in a column of type `Null` (`SELECT NULL AS n`) shows `NULL`, as
    other nulls do; it was a blank cell. So does a dictionary's null value.
  - A table too wide for the screen is narrowed only as much as it needs:
    its widest values are cut first, and no shorter than the column's name,
    before any column is left out. Before, every long value was cut to 20
    characters even when two would do. When columns are left out, a column
    too wide to fit no longer stops the others: the columns after it on the
    other side are still shown.
  - The footer stays as wide as the table: the column count goes on a line
    of its own when the two counts do not fit on one, and is left out when
    nothing was left out. The space between the counts is at least two.
  - `--max-width N` sets the table width from the command line, as
    `.maxwidth N` does, and wins over an init file's `.maxwidth`.
  - Values are drawn as they are: bidirectional overrides, zero-width
    spaces, line and paragraph separators and byte order marks are written
    as escapes (`\u{202e}`), as control characters were, and so are a
    column name's. Zero-width joiners are not: emoji sequences and the
    scripts that use them stay as they are.
  - A dot-command may end with `;` (`.tables;`, `.mode csv;`), as
    `.describe` could. The start of a command (`.q`, `.tab`) gets a
    suggestion, `did you mean '.quit'?`, and is not run.
  - `.describe NAME` finds a table or view in any case, as it found graphs
    (`.describe Mixed` for a table created as `"Mixed"`), and reads NAME as
    a name: `.describe v; SELECT 99` is an error instead of two statements.
  - What is typed is coloured as part of the statement typed so far, in the
    terminal and the browser: a string or comment left open on one line
    goes on in the next, and a next line starting `.5` is SQL, not a
    command. `E'…'` strings, `$$…$$` and `$tag$…$tag$` strings and nested
    `/* /* */ */` comments are coloured as they are read.
  - Ctrl-C during a `.read` no longer counts it as still running; after 16,
    every `.read` failed as nested too deep.
  - `--format arrow` with no query that returns a result is an error, not an
    empty output that exits 0, and `.mode arrow` says to give
    `--format arrow` on the command line, in the shell and in a script.

### Changed

- **`ursa`: JSON and NDJSON write `null` for a null** (behaviour change,
  #350). Every row object has every column, in column order, as DuckDB
  writes them: `SELECT NULL AS a, '' AS b` is `[{"a":null,"b":""}]`, which
  was `[{"b":""}]`, so a missing key no longer stands for a null. The
  browser shell's JSON export does the same.
- **`ursa`: CSV and TSV write an empty string as `""`** (behaviour change,
  #350), as DuckDB does, so it can be told from a null, which is still an
  empty field: `SELECT NULL AS a, '' AS b` is `,""`, which was `,`. The
  browser shell's CSV export does the same.
- **SQL: an index build decodes its source's partitions in parallel**
  (#351, N30). The build read its edge plan one partition at a time to keep
  the order that numbers the nodes, so a filtered view over a large Parquet
  file spent its build in zstd decompression on one core while the other
  scan workers waited. Each partition now runs as its own task, and its
  batches are interned in partition order, so the node numbering, the CSR and
  the stored index are byte for byte the ones a serial read gives (a test
  checks it over a multi-partition, multi-row-group source). Partitions ahead
  of the one being interned hold at most 1 GiB of decoded batches between
  them. The vertex keys, and the weights read beside an index, are read the
  same way. On a synthetic 120M-row zstd Parquet (1M-row row groups) behind a
  filter no statistics prune (`t < 5000`, 5% kept, 6M edges), on 4 cores:
  3.66 s → 1.55 s, against 1.2 s for the parallel SQL scan of the same view.
  `cargo run --release -p ursa-engine --example filtered_build` measures it.
- **SQL: the build notice no longer guesses at a filtered view's edges**
  (#351, N29). Over a filter the statistics cannot settle, DataFusion's
  estimate is its default 20% selectivity, so a view keeping 1K of 1M rows
  was announced as `about 200.0K edges`, and Bluesky's 95.7M-edge view as
  2.4B. Such a build now says what it reads: `reading about 1.0M rows to
  build the index for g2…`; an edge count is given only when the statistics
  have one, exact or unfiltered. The `built` notice gives the real count, as
  before. `ursa_engine::graph::BuildInfo` holds a `BuildSize` in place of
  its `edges` pair.
- **SQL: `EXPLAIN` marks a path search over a held index** (#351, N38).
  `PathSearchExec: graph=g, search=…, index=stored (sources not read)` (or
  `index=cached`, for one already in the session) says that the edge and
  vertex scans drawn under it will not run, where the plan read as if the
  index were not used.
- **Louvain builds its working graph in less memory** (#352). The graph was
  scattered into padded `(u32, f64)` pairs, 16 bytes an entry, and copied
  out while they were still held, so building it peaked at about the sum of
  two copies of the adjacency (5.9 GB on the Bluesky follows graph, 95.7M
  edges). Now the scatter buffers become the final arrays, compacted in
  place; targets and weights are separate arrays (12 bytes an entry); and an
  unweighted run scatters 4-byte targets and counts its parallel edges for
  their weights. Results are unchanged, bit for bit. On an R-MAT graph of
  100M edges (4.3M nodes), Louvain's peak heap went from 5,734 MB to
  3,704 MB unweighted and to 4,928 MB weighted (peak RSS 6.50 → 4.08 GB and
  7.28 → 5.57 GB); the building step itself fell from about 5.5 GB to about
  2.4 GB, and the peak is now aggregating the first level. `cargo run
  --release -p ursa-core --example louvain_memory` measures it.
- **SQL: `SET` lasts for the session** (behaviour change, #353; reverses
  #327's persistence). `SET` and `RESET` change only the current session, in
  any database, writable or read-only, as in DuckDB, Postgres and
  DataFusion: nothing is written to the catalog. Since 0.8, `SET
  ursa.index_storage_limit = '50MiB'` in a writable database was saved for
  good, and a limit tried "for now" evicted gigabytes of indexes at the next
  build. To keep a setting, put the `SET` in `~/.ursarc` (the shell) or an
  `-init` file (scripts too). A limit 0.8 or 0.9 saved is no longer applied:
  opening the database says so once (`ursa: club.ursa has a saved
  ursa.index_storage_limit = 50MiB, which is no longer applied; …`), and a
  writable open removes it from the catalog.
  - **Lowering the limit never removes a stored index.** A limit decides
    only whether a new index is stored; eviction makes room for a new index
    under the session's limit, least recently used first, never more than it
    needs. If the stored indexes already take more than a lower limit, no new
    index is stored and nothing is evicted, and the `SET` says so (`ursa:
    3.8 GiB of indexes are stored in club.ursa, more than the 50MiB limit;
    they are kept, and new indexes won't be stored`).
  - **The default limit follows the disk** (N32): 25% of the free space on
    the database's disk, counting the indexes it stores, in whole GiB, at
    least 4 GiB (the old default) and at most 64 GiB. At 4 GiB, three graphs
    over the same 95.7M edges evicted each other, each eviction costing a
    30 s rebuild later. The setting's value is `auto` until `SET`, and
    `SHOW ursa.index_storage_limit` says the limit in effect and where it
    comes from (`8GiB (SET for this session)`, or `25GiB (the default: 25%
    of 100.2 GiB: …)`).
  - The `stored` notice says how the index grows once an algorithm adds its
    reverse adjacency (about 1.75×): `stored in club.ursa (768.0 MiB; about
    1.5 GiB once an algorithm adds the reverse adjacency)`, or `(…, with its
    reverse adjacency)` when it is already in it.
- **SQL: `ursa.index_storage_limit` belongs to the database** (behaviour
  change, #327; its persistence is reversed by #353 above, and `SET` now
  lasts for the session). `SET` in a writable database is stored in the catalog
  (a new `settings` object; older versions ignore it), applied when the
  database is opened and shown by `SHOW`; `RESET` goes back to the default.
  Stored indexes obey only the stored limit or the default: a read-only or
  in-memory session's `SET` lasts for that session and never evicts, so a
  temporary small limit can no longer delete a large stored index. Eviction
  runs only to make room for an index being stored, least recently used
  first, evicting no more than it must and never an index a running query
  uses; if those leave no room, nothing is evicted and the new index is not
  stored.

### Fixed

- `ursa --format csv` and `tsv` write lists, structs and maps, as DuckDB
  does, as their text form, quoted where CSV needs it (`"[1, 2]"`, with
  `NULL` for a null inside one). They failed with "Nested type List(Int64)
  is not supported in CSV", so `vertices(p)`, `edges(p)`, `array_agg` and
  `random_walk` paths could not be written (#350).
- A table shows an untyped null (`SELECT NULL AS n`, of type `Null`) as
  `NULL`, as it shows a typed one; the cell was blank (#350).
- The skill and the shell page say which format to read results in (`json`
  or `ndjson`), that a table shows at most 40 rows while CSV and JSON write
  every row, and that piped output is never cut to a width (#350).
- Ctrl-C in the `ursa` shell prints `Interrupted` (stderr) and draws the
  prompt again at once. The signal was waited for on the query's own
  runtime, so a statement that kept every worker busy (an index build, a
  large join) could hold it back; it said `^C (cancelled)` when it was seen
  (#354).
- An error names the file it cannot read once: `cannot read 'x.csv': Csv
  error: …`, not `cannot read 'x.csv': cannot read /…/x.csv: Csv error: …`.
  For a glob or a list it names the file that failed. A Parquet error says
  `Parquet error: …`, not `Parquet: Parquet error: …` (#354).
- The docs and the skill take the top k before joining attributes
  (`WITH top AS (SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 5)
  SELECT … FROM top JOIN g.nodes USING (id)`), and say why: an
  `ORDER BY … LIMIT` is not moved below a join, so joining first sorts every
  node's attributes too, about twice the memory on a large graph (#354).
- The docs' landing page leads with Ursa SQL: the install one-liner and a
  `CREATE PROPERTY GRAPH` and `pagerank` example, run in CI with the SQL
  docs. The Python library is the second path (#354).

## [0.9.0] — 2026-11-10

### Added

- **`ursa`: tables and prompt as DuckDB's.** A table is a box drawn with
  line characters, each column's type under its name (Arrow's name for it,
  as `DESCRIBE` and `arrow_typeof()` give it), numbers aligned right and
  `NULL` for a null. In a terminal it fits the terminal's width:
  long values are cut short and middle columns left out, with a `…` column
  and a footer, `17 columns (10 shown)`; `.maxwidth N` sets the width. Types
  and nulls are dimmed unless `NO_COLOR` is set. The prompt names the
  database, `memory U` or `club U` for `club.ursa`, and a statement's next
  lines are indented to line up with it instead of starting ` ...>`, so a
  statement copied from the terminal is still SQL. The browser shell draws
  tables with the same code, the new crate `ursa-shell`.
- **`ursa`: the shell is a library, and the browser runs it.** The shell
  (dot-commands, SQL a line at a time, output formats) moves from `ursa-cli`
  to `ursa-shell`, and `ursa-wasm`'s `WebShell` is that shell for a page's
  terminal, as DuckDB's web shell is DuckDB's CLI: fed the Getting Started
  script a line at a time it prints what `ursa` prints. `.help` lists the
  commands as DuckDB does, `.help PATTERN` the matching ones, `.help graph`
  is a page on the graph SQL and `.help shortcuts` the keys. New `.version`
  and `.print`. In a colour terminal what is typed is highlighted (keywords,
  strings, comments, dot-commands), the prompt is orange, and errors are red.

### Changed

- **The crates `ursa-cli` installs from crates.io** (`ursa-core`,
  `ursa-io`, `ursa-engine`, `ursa-sql`, `ursa-cli`, and since 0.9.0
  `ursa-shell`) are released together at one version, since 0.7.0.
  `ursa-core` and `ursa-io` no longer follow the Python package's version,
  and the release workflow refuses a tag where any of them differ. A
  development build's `ursa --version` names its commit, for example
  `ursa 0.7.0-dev (a1b2c3d4e)`. Releases publish to crates.io by
  Trusted Publishing, with no stored API token.
- **Stable and nightly channels for `ursa-cli`** (#323, after 0.8.0). A stable release now
  starts by itself when a release PR is merged: the merge to `main` that sets
  a new release version builds every target, tags the commit, publishes to
  crates.io with no approval step, and makes the GitHub Release. Every merge
  to `main` at a `-dev` version also refreshes one rolling GitHub prerelease,
  `nightly`, with binaries only (nothing on crates.io). Install it with
  `curl -fsSL https://cldixon.github.io/ursa/install.sh | URSA_CHANNEL=nightly sh`
  (or `sh -s -- --nightly`), or `$env:URSA_CHANNEL = 'nightly'` before the
  PowerShell installer. The default stays stable. A nightly's
  `ursa --version` names its version, date and commit, for example
  `ursa 0.9.0-nightly.20261107 (a1b2c3d4e)`.

### Fixed

- The browser shell no longer crashes on a fixed-length `GRAPH_TABLE`
  pattern from a bound node (`MATCH (a WHERE a.id = 0)-[e]-(b)`). rustc
  miscompiled the path search's target check at `opt-level` "s" and "z",
  the browser engine's build, and indexed past the end of an empty list;
  the check is written without the nested `Option` it miscompiled. CI's
  browser test now builds at "z" too, and runs a `GRAPH_TABLE` step.

## [0.8.0] — 2026-11-07

### Added

- **`ursa`: CLI and semantics polish** (#328).
  - A table shows at most 40 rows, as DuckDB's does: a longer result shows
    its first 20 and last 20 rows, three rows of `·` between them, and a
    footer, `39,650,447 rows (40 shown)`. `.maxrows N` (in the shell, a
    script or an init file) and `--max-rows N` change it, with 0 for every
    row; `--max-rows` wins over an init file's `.maxrows`. CSV, TSV, JSON,
    NDJSON and Arrow still write every row. Before, `FROM degree(g)` on a
    39.65M-node graph printed 39.65M lines.
  - SIGINT (Ctrl-C) cancels a `-c`, `-f` or stdin run: `Error: interrupted`
    on stderr, nothing more on stdout, exit status 130, and the database's
    lock released. Before, a `louvain` sent SIGINT ran to completion,
    printed its result and exited 0. In the shell, Ctrl-C still cancels the
    running statement and returns to the prompt, now also for an algorithm,
    and the shell exits at once afterwards.
  - `.timer` reports `Run Time (s): real … user … sys …`, as DuckDB does:
    CPU time in user code and in the kernel, over all threads, as well as
    wall time.
  - A syntax error names a place in the text you wrote. Before, its line and
    column pointed into the text the `GRAPH_TABLE` and FROM-first rewrites
    made of it. A reserved word used as a name says to quote it
    (`` `from` is a reserved word; to use it as a name, quote it: "from" ``).
  - `SOURCE KEY (from) DESTINATION KEY (to)` works: the FROM-first rewrite
    no longer reads `(from)` as a query, which gave "Expected: ), found: *".
  - An unknown column that is part of a name with a `-` in it (`date` from an
    unquoted `date-created`) says to quote the name.
  - A date out of a nanosecond timestamp's range in `date_trunc` (or another
    timestamp function) says to filter the dates or use `extract(year FROM
    …)`, after arrow's cast error.
  - Docs: `degree` counts each parallel edge, and its reference shows how to
    count distinct neighbours; integer division and decimals in "Differences
    from DuckDB"; convert large vertex CSV files to Parquet once, in the
    database and statements pages.
- **`GRAPH_TABLE` through the graph index** (#325). The results are the
  same; what changes is how a match runs.
  - A node is *bound* when a condition on it alone names its keys:
    `a.id = 7`, `a.id IN (1, 2)` or `a.id IN (SELECT …)`. From a bound node,
    the fixed-length edges of its path are followed on the graph index, the
    one `hop` uses, each from the nodes the one before reached, rather than
    joined to the whole edge table: `MATCH (a WHERE a.id = 7)-[]->(b)-[]->(c)`
    reads only the edges at the nodes it reaches. On a 20M-edge R-MAT graph
    with a stored index, one edge from a bound node takes about as long as
    `hop` (see the PR for the numbers).
  - A node the query reads only the key of is not joined to its vertex
    table: its key comes from the index. A vertex table is scanned only for
    the properties the query reads.
  - A path search whose last node is bound (`(b WHERE b.id = 9)`) stops once
    it has that node's paths: `ANY SHORTEST` from one node to another takes
    about as long as `shortest_path`.
  - `EXPLAIN` shows each edge followed on the index as a `PathSearchExec`
    of one edge (`-[]->{1,1}`), and `, targets` on a search that stops at
    its last node; `EXPLAIN ANALYZE` counts the path prefixes each search
    extended (`expanded`).
  - Edges are still joined when no node is bound, when the query reads an
    edge's columns, and when the edge table or its vertex tables are not
    files or views over files (an in-memory table's index is not kept).
  - A missing property is named in the pattern's terms: "node 'a' has no
    property 's'; its properties are club, id", with a hint to name an edge
    to read its columns, where DataFusion named an internal relation
    (`__ursa_1.s`).

### Changed

- **Isolated vertices cost the algorithms next to nothing** (#326). A vertex
  table's keys with no edges are nodes, and on real data they can be most of
  them (37.2M of the Bluesky follows graph's 39.65M). `pagerank`, `louvain`,
  `label_propagation`, `connected_components` (weak and strong) and the
  triangle pass behind `triangle_count` and `clustering_coefficient` now run
  on the nodes with at least one edge, and fill in each isolated node's
  result, which is closed-form: its own component or community, no
  triangles, and for PageRank its share of the teleport and of the dangling
  score (an isolated node is dangling too). Results are unchanged, bit for
  bit, label values and order included: PageRank carries every isolated node
  as one value and adds it into its sums where a run over every node does,
  and the community kernels visit the other nodes in the order their seeded
  permutation of every node gives. The Python library shares the kernels, so
  a subgraph (a filtered edge frame) whose nodes lose every edge gains too.
  On an R-MAT graph of 5M edges with its 180K nodes spread among 20M (99%
  isolated), the kernels' time and peak memory, before → after: PageRank
  4.84 s / 828 MB → 0.44 s / 194 MB, Louvain 18.1 s / 2,342 MB → 2.6 s /
  283 MB, label propagation 4.8 s / 240 MB → 1.3 s / 169 MB, weak
  components 180 MB → 88 MB, triangle count 258 MB → 105 MB; the memory left
  is mostly the result, one value per node (0.06 s / 5 MB and 1.3 s /
  276 MB for PageRank and Louvain without the isolated nodes). What remains
  per isolated node is the result and, for the community kernels, the seeded
  permutation of every node, whose order they keep. `cargo run --release -p
  ursa-core --example isolated_vertices` measures the kernels, and
  `benchmarks/sql_scale/isolated.py` the `ursa` binary end to end. The function
  reference says what isolated nodes still change: PageRank's scores sum to
  1 over every node, so more keys give lower scores, and each isolated node
  is a community, so `count(DISTINCT louvain)` counts them; count
  communities of more than one member with `GROUP BY louvain HAVING
  count(*) > 1`.
- **SQL: `hop` returns `(seed, id, distance)`** (breaking, #328). It
  returned `(src, dst)`, but its rows are nodes reached from a seed, not
  edges: `seed` is the seed, `id` a node reached and `distance` (Int64) the
  fewest steps from the seed to it. Rename `src` to `seed` and `dst` to `id`
  in queries over `hop`. The Python library's `ur.hop` is unchanged: it still
  returns an `EdgeFrame` of `(src, dst)`.
- **SQL: notices about stored indexes and slow builds** (#327). The engine
  says, one line each, what it does on its own that a user waits for or
  loses; `ursa` prints them on stderr as `ursa: …`, so stdout holds only
  results. At `ursa.notices = 'on'` (the default): an index build that runs
  for more than a second (`building the index for g (95.7M edges)…`, then
  `built … in 30.7 s; stored in club.ursa (1.4 GiB)`), and every index not
  stored (larger than `ursa.index_storage_limit`, with the `SET` that keeps
  it; or the database is read-only), evicted, or whose write failed. `'all'`
  adds every build, load and store; `'off'` and `ursa --quiet` (`-q`) print
  none.
- **SQL: the lock error names the other process** and suggests
  `ursa --readonly` to query meanwhile (#327).

- **SQL: a portable stored-index key** (#327). Paths inside the database's
  directory are part of the key relative to it, so a database moved with its
  data keeps its stored indexes; a file named in `FROM` is keyed by what it
  reads rather than the name it was written as, so a view defined in this
  process and the same view replayed later share an index; and only the file
  options that change what is read are in it, not DataFusion's `Debug` text
  of every listing option, so an unrelated setting or a DataFusion upgrade no
  longer invalidates every index. The manifest is version 2: indexes stored
  by earlier versions are removed once by the first writer (with a notice)
  and built again when first used, never read under the old key.

### Fixed

- A CSV file DataFusion cannot read is named by its path, with its leading
  `/` (`cannot read /Users/me/x.csv: …`), not by its object store location
  (`Error when processing CSV file Users/me/x.csv`); stored index keys keep
  local paths whole too (#327).
- `RESET ursa.<setting>` works; DataFusion refused it for Ursa's settings.

## [0.7.0] — 2026-11-06

### Added

- **Ursa SQL: SQL/PGQ graphs as DuckPGQ defines them, `GRAPH_TABLE`
  pattern matching and FROM-first queries** (#295, #296, #297, #306,
  #307; these extend 0.6.0's `CREATE PROPERTY GRAPH`).
  - Graphs are defined with SQL/PGQ `CREATE PROPERTY GRAPH`: any number of
    vertex and edge tables, `AS` names, `LABEL`, `PROPERTIES`, and a vertex
    `KEY` that may be left out (the primary key, or the column the edges
    `REFERENCES`, as DuckPGQ infers it), so DuckPGQ graph definitions run as
    written (#295), DuckPGQ's `PROPERTIES (…) LABEL x` order included
    (#307). Ursa adds optional vertex tables. A graph of one edge
    table is a schema: `g.edges` and `g.nodes`. An algorithm runs on one
    vertex table and one edge table, named as DuckPGQ names them when a graph
    has several: `pagerank(g, person, knows)`. `DROP PROPERTY GRAPH`,
    `SHOW GRAPHS` and `DESCRIBE [PROPERTY] GRAPH` manage them.
  - SQL/PGQ pattern matching: `GRAPH_TABLE (g MATCH (a)-[e]->(b) WHERE …
    COLUMNS (…))` with labels, every edge direction, element and pattern
    conditions, and several paths sharing variables, planned as joins
    (#296). Quantified edges (`-[e]->{1,3}`, `->*`, `+`, `?`), path
    variables, `ANY SHORTEST`, `ALL SHORTEST`, `SHORTEST k`, the path modes
    `TRAIL`, `SIMPLE` and `ACYCLIC`, and `path_length(p)`, `vertices(p)`,
    `edges(p)` and `element_id(p)`, searched breadth-first on the graph
    index rather than joined; among equally short paths, the one whose edges
    come first in the edge table (#297).
  - DuckDB's FROM-first queries work: `FROM t [WHERE …]` is
    `SELECT * FROM t …` (#306).

- **Ursa SQL: DuckDB familiarity** (#313).
  - `.jsonl` and `.ndjson` files, and compressed ones (`.jsonl.gz`,
    `.ndjson.zst`, `.bz2`, `.xz`), are read as newline-delimited JSON, as
    `.json` is, by path, glob, directory or URL. `COPY … TO 'out.jsonl'`
    writes them.
  - `read_parquet(path)`, `read_csv(path, header =>, delim =>, quote =>,
    compression =>)` and `read_json(path, compression =>, format =>
    'array')` read a file in the format they name, whatever its extension.
    The path may be a glob, a directory, a URL or a list of paths; options
    are named with `=>` or DuckDB's `=`. `read_csv_auto`, `read_json_auto`
    and `read_ndjson` are other names. A view over one, in a database,
    keeps its paths relative to the database file.
  - `SHOW TABLES` leaves out `information_schema`'s own views.
  - Docs: a "Differences from DuckDB" page, the file formats and `read_*`
    functions in the statements page, and `COPY`'s row count.
- **`ursa` for agents and scripts** (#312):
  - `-f` files, `-c` and SQL on stdin take dot-commands, as `-init` files
    and `.read` do, and as in DuckDB: `.timer on`, `.mode csv`, `.read`. In
    a script, `.quit` and `.exit` end the run with status 0, and an unknown
    dot-command is an error. With `--format arrow`, a dot-command's text
    (the timer's, say) goes to stderr, so stdout stays one Arrow stream.
  - `ursa --skill` prints the agent skill (`skills/ursa-sql/SKILL.md`),
    built into the binary. `--help` ends with examples, a
    `CREATE PROPERTY GRAPH` line, `ursa_functions()`, `--format json`,
    `--skill` and the docs URL; the shell's `.help` and the installers point
    to the docs too.
  - `.functions NAME` shows one function's summary, its parameters one a
    line (type, default, what it does, the values it takes) and its output
    columns. A name that is not a function gets a suggestion.
  - DuckDB statements Ursa does not have (`SUMMARIZE`, `PIVOT`, `UNPIVOT`,
    `INSTALL`, `LOAD`, `PRAGMA`) and the `USING SAMPLE` clause are refused
    with what to write instead, not with a parser error.
  - `TABLESAMPLE` is refused. DataFusion parsed it but read every row, so a
    sample silently returned the whole table.

### Changed

- **SQL: a vertex table defines the graph's node set** (behaviour change,
  #311). With `VERTEX TABLES`, every algorithm, statistic, traversal,
  `neighbors_agg` and `GRAPH_TABLE` path search runs on the vertex table's
  keys, as SQL/PGQ and DuckPGQ do: a node on no edge is a node (degree 0, a
  row in every result, a seed that reaches nothing), and a subgraph over a
  filtered edge view keeps every vertex, as a filtered edge frame in Python
  keeps its parent's nodes (parity tests cover it). Before, the algorithms saw
  only the edges' endpoints, so isolated vertices were missing and
  `describe(g, nodes => 'all')` and `'touched'` agreed. An edge whose source or
  destination is not a key is now left out, as DuckPGQ's inner join leaves it
  out; `describe` reports how many in a new column, `n_dropped_edges` (0
  without a vertex table). `g.nodes` lists the vertex table's rows only (it
  used to add such endpoints with NULL attributes); `g.edges` is still every
  row. Graphs without a vertex table are unchanged. The vertex keys are read
  as one column, streamed and interned before the edges, and are part of a
  stored index's key, so changing the vertex table rebuilds the index;
  indexes stored before this change stay valid for graphs without a vertex
  table.
- **Behaviour change (SQL):** `neighbors_agg`'s `count` and `n_unique`
  return `UInt32`, as `degree` does, not `Float64`. `min` and `max` take
  strings, dates, times and timestamps too, and return a value of the same
  type (#313). The Python library is unchanged.
- `ursa-cli` releases can start from GitHub: Actions -> Release ursa-cli ->
  Run workflow on `main`, with `release` and the version. The run builds and
  tests every target, then tags the commit it built; publishing still waits
  for the maintainer's approval. Pushing a tag works as before.
- **Behaviour change:** `.functions` lists each graph function's name,
  family and the first sentence of its summary; before, it printed every
  column of `ursa_functions()`, too wide to read. A statement that returns
  rows prints its
  header even with no rows, and DDL and `SET` print nothing; a test now
  holds every kind of statement to that (#312).
- `CREATE PROPERTY GRAPH` errors put their hint after the main clause:
  "multi-column keys are not supported yet at Line: 2, Column: 36; KEY,
  SOURCE KEY, DESTINATION KEY and REFERENCES take one column". Before, the
  hint sat in parentheses in the middle of the sentence (#312).

### Fixed

- `ursa --format csv … | head` (and `tsv`) ends quietly with status 0 once
  the reader is gone, as the other formats do. Before, it printed "Error: Csv
  error: Broken pipe" and exited 1 (#317).

## [0.6.0] — 2026-11-06

### Added

- **Ursa SQL 0.6: a SQL engine for graph analytics, and the `ursa`
  command-line tool** (crate `ursa-cli`; the engine crates are
  `ursa-engine` and `ursa-sql`). This is its first release. It is
  versioned apart from the Python package.
  - Any Parquet or CSV file is a table: `SELECT * FROM 'edges.parquet'`,
    with globs, directories, compressed CSV, and `s3://`, `gs://`, `az://`
    and `https://` URLs. Built on DataFusion 55.2.
  - Graphs are defined with SQL/PGQ `CREATE PROPERTY GRAPH`, with an
    optional vertex table. A graph is a schema: `g.edges` and `g.nodes`.
    `DROP PROPERTY GRAPH`, `SHOW GRAPHS` and `DESCRIBE GRAPH` manage them.
  - Every algorithm and statistic of the Python library (not the layouts or
    the neighbour aggregations) is a table function with named parameters
    (`pagerank(g, damping => 0.9)`), with the same names, defaults and
    values. `algorithms(g, …)` runs
    several over one index in one call. `hop`, `random_walk` and
    `shortest_path` are traversals, with seeds from a list or a subquery.
    `weight =>` takes any expression over the edge columns.
  - `SELECT * FROM ursa_functions()` lists every graph function with its
    parameters, defaults, accepted values, outputs and NetworkX equivalent.
  - A `.ursa` database file keeps views, external tables and graphs, and
    stores the graph indexes it builds, so a later process does not rebuild
    them. A changed source file is noticed and its index rebuilt. `ATTACH`,
    `--readonly`, and `SET`/`SHOW ursa.index_storage_limit`.
  - An interactive shell with DuckDB-style dot-commands, `-init` files,
    `~/.ursarc` and history; output as table, CSV, TSV, JSON, NDJSON or
    Arrow (`--format`); `-c`, `-f`/`--file` and stdin run SQL and exit,
    as in DuckDB; `ursa --version`.
  - Docs: a new SQL section on the docs site, with a function reference
    generated from `ursa_functions()`. Every SQL example in it runs in CI.
  - An agent skill for writing Ursa SQL, in `skills/ursa-sql/`.
  - Prebuilt binaries for Linux (x86_64, aarch64), macOS (x86_64, Apple
    silicon) and Windows (x64) on the GitHub Releases page, and a one-line
    installer for them that checks each download's SHA-256 checksum:
    `curl -fsSL https://cldixon.github.io/ursa/install.sh | sh`, or
    `irm https://cldixon.github.io/ursa/install.ps1 | iex` on Windows.

### Changed

- A weighted algorithm over `scan_edges` reads the file as a stream. It
  builds the index and evaluates the weights one batch at a time, so the
  rows are never all held in memory. Before, it collected every row first.
  Weighted PageRank on a 20M-edge R-MAT graph now peaks at 615 MB, down
  from about 1,040 MB; the SQL engine peaks at 589 MB. Results are
  bit-identical (#267).
- The node-id rules for an in-memory table now run in Rust, in
  `ursa_io::ids`, the same code a scan and the SQL engine use. These rules
  are: which column types hold ids and what they canonicalize to,
  `string_view` columns read as strings, and the rows `on_null="drop"`
  removes. Before, `python/ursa/_io.py` held its own copy. Errors, warnings
  and drop counts are unchanged. With `on_null="drop"` and no null
  endpoints, the table's columns are no longer copied (#269).
- Source reading moved out of the `ursa-plan` crate into a new workspace
  crate, `ursa-io`: Parquet and CSV scans, the CSV options and type
  inference, the Parquet statistics guard, object-store and URL handling, and
  building a topology from a scan. It does not depend on `ursa-plan`, so any
  engine built on Ursa reads files as the DataFrame library does.
  `ursa-plan` depends on it and re-exports what it used, so nothing else
  changes: the Python API, results and error messages are the same (#233).
- The graph functions' specs and dispatch moved into `ursa-core`, as
  `ursa_core::catalog`: each algorithm's, layout's, neighbour aggregation's
  and statistic's parameters, defaults, accepted values, directions, output
  columns and NetworkX equivalent, the validation of a call's arguments, and
  the kernel dispatch (with the work sharing between `triangle_count` and
  `clustering_coefficient`, the symmetric views and a layout's two columns).
  `ursa-plan` resolves and runs every graph column through it, so the
  DataFrame library and the SQL engine share one implementation. The Python
  API, results, row order and error messages are unchanged (#236).
- Upgraded DataFusion 54 → 55.2, arrow, `arrow-pyarrow` and parquet 58 → 59.3
  and pyo3 0.28 → 0.29 (object_store stays on 0.13, the line DataFusion 55
  uses). Results, row order and error messages are unchanged. Building from
  source now needs Rust 1.94 or later (DataFusion 55's minimum; was 1.88).
- **Behaviour change:** `shortest_path` takes one node id for `source` and
  one for `target`. A list, tuple, array or other sequence of several ids (or
  of none) raises `ValueError` where `shortest_path` is called, naming the
  parameter and how many ids it got: `shortest_path(source=) must be one node
  id; got 2 ids. …`. It raised `NotImplementedError: seed ids must be all
  integers or all strings.` at `collect()`. A sequence of exactly one id is
  that id, as the SQL engine reads it; it raised the same
  `NotImplementedError` (#252).
- **Behaviour change:** a traversal's node ids (`hop(...).from_()`,
  `random_walk(start=)`, `shortest_path(source=, target=)`) are integers or
  strings, as in SQL. A float, a bool, a date or any other value raises
  `TypeError` where the traversal is called (`hop(...).from_() must be node
  ids, integers or strings; got 1.5`); it was converted with `int()`, so `1.5`
  ran as `1` and `True` as `1`. Ids are fitted to the graph's id type when the
  plan runs: on a graph of integer ids, a string that spells an integer
  (`'7'`) is that integer, where a list of only strings raised; on a graph of
  string ids, an integer is its string, where it raised. A string that is not
  an integer, on a graph of integer ids, raises `ComputeError: the node id
  'a' is not an integer, but the graph's node ids are int64; …`, which said
  `the node ids given are string but the graph's node ids are int64; …` (#271).

### Security

- The upgrade clears RUSTSEC-2026-0435 (`thrift` 0.17, a parquet 58
  dependency that parquet 59 no longer has) and RUSTSEC-2026-0176/0177
  (`pyo3` 0.28), and drops `paste` (RUSTSEC-2024-0436) from the tree. Bumped
  `zstd` 0.13.3 → 0.13.4, `zstd-safe` 7.2.4 → 7.4.0 and `zstd-sys` 2.0.16 →
  2.1.2, the patched releases on the 0.13 line, for
  RUSTSEC-2026-0391/0398/0403/0410. Their waivers are gone from `deny.toml`;
  only `quick-xml` 0.39 (RUSTSEC-2026-0194/0195, via object_store 0.13)
  remains waived.

## Python package `ursa-graph`

The Python library's own releases (distribution `ursa-graph`, import
name `ursa`). It was retired in 0.16.0 and its code removed; the SQL engine
and the `ursa` CLI above grew out of it.

## [0.5.0] — 2026-10-31

### Added

- CSV options on `scan_edges`, `scan_nodes`, `read_edges` and `read_nodes`:
  `delimiter`, `has_header`, `quote`, `escape`, `null_value` and `comment`,
  passed to DataFusion's CSV reader. The defaults read a file as before
  (comma-separated, a header row, `"` quotes, an empty field as null). The
  options are checked where the scan is made: each character option is one
  ASCII character other than a line break, the four must differ, and an
  option on a scan with no `.csv` path raises `ValueError`. `escape` applies
  inside a quoted field, as in the CSV reader DataFusion uses; in an unquoted
  field it is an ordinary character. `null_value` reads that text as null, as
  an empty field is read. DataFusion 54 applies a null pattern when it infers
  a schema but not when it reads rows, so with a `null_value` Ursa reads each
  file with the same arrow-csv reader, options and inferred schema, plus the
  pattern: every value parses (or fails to parse, with the same error) as it
  does without a `null_value`; only which fields are null differs. Such a
  file is read whole rather than in byte ranges. The tests compare each
  layout with `pyarrow.csv` given the same options, with empty fields read as
  null in both (`strings_can_be_null=True`) and pyarrow's headerless column
  names (`f0`, `f1`, ...) renamed to Ursa's (`column_1`, `column_2`, ...) (#216).
- A scan of a list of paths collects: the paths (files or globs) are read as
  one table, in the order given, as the files read into memory and
  concatenated would be. Every graph operation sees that table, weighted
  algorithms included: one index over the union of the files, with the
  weights read from the same rows. The reshaped-topology cache keys such a
  scan by every file it reads. A tuple works as a list, and a path may be a
  `pathlib.Path`. The paths must have the same columns and types (their
  nullability may differ), and be on one store; otherwise `collect()` names
  each column that differs, its type in each file, and what to do. Each CSV
  path infers its own types, so a column of `1`s in one file and `0.5`s in
  another is such a difference, as it is for a glob (#216).

- `ur.density`, `ur.avg_path_length` and `ur.diameter` take `lazy=True`, which
  returns a lazy one-row frame like `ur.describe`: one non-null column named
  after the stat (`density` and `avg_path_length` are `float64`, `diameter`
  `int64`), with `schema()`, `explain()` and the relational methods. Called as
  before they still return a Python `float` / `int`: they now collect that
  frame (#213).
- `ur.describe(edges, nodes="touched")` describes only the nodes the view
  touches, those at an end of a kept edge: over a filter or a traversal result,
  `n_nodes` counts them, `density` and `avg_degree` divide by that count, and
  `n_components` leaves the other nodes out. These are the figures a new frame
  over the kept rows gives. The default, `nodes="all"`, keeps the parent's node
  set as before; over a whole graph the two agree. Any other value raises
  `ValueError: describe(nodes=...) is not supported; use 'all' or 'touched'.`
  where `describe` is called (#213).
- `frame.schema()` returns the schema `collect()` returns, as a
  `pyarrow.Schema` (names, types, nullability and metadata), on every frame:
  sources and scans, graph columns, joins, `group_by`, traversals, walks and
  `describe`. It runs nothing: the plan is built over empty inputs, so a scan
  reads its file's schema and no rows, and no graph index is built.
  `frame.explain()` now shows the plan's steps (one line each, with the frames
  a step reads indented under it), that schema, and the DataFusion
  logical plans a collect runs, optimized; `explain(physical=True)` adds their
  physical plans. Both are generated in Rust. The text is for reading, not a
  stable format (#193).
- Criterion micro-benchmarks for the `ursa-core` kernels (`cargo bench -p
  ursa-core`, `ursa-core/benches/kernels.rs`): topology build and views, id
  interning, and every kernel family on seeded Erdős–Rényi and R-MAT graphs up
  to 1M edges. A `Bench` workflow runs them weekly and on demand;
  `benchmarks/README.md` describes comparing two commits (#187).

### Changed

- **Behaviour change:** every function that takes an edge frame checks it
  where it is called: `density`, `avg_path_length`, `diameter`, `describe`,
  each graph algorithm (`degree`, `pagerank`, `connected_components`,
  `triangle_count`, `clustering_coefficient`, `betweenness`, `closeness`,
  `label_propagation`, `louvain`), `neighbors`, `hop`, `shortest_path` and
  `random_walk`. A node frame, a graph verb, a `describe`, stat or
  `random_walk` result, a collected result, a table or any other value
  raises `TypeError`, which names the function, what it got and what to
  pass: `density() takes an edge frame (from ur.from_arrow(..., src=, dst=)
  or ur.scan_edges); got a node frame (ur.degree(...)); pass the edges the
  verb was built from.` Before, a frame raised `NotImplementedError` about a
  call the user did not make (`with_columns() of a graph verb is not
  supported on an edge frame ...`, or `collect() needs edges from
  ur.from_arrow(...) ...`), and any other value raised `AttributeError`
  (`density() takes an EdgeFrame (the graph) as its edges; got int`). A graph
  algorithm raised only when its frame was used or collected; it now raises
  where it is called, and the edges are checked before the other arguments.
  An edge frame of any kind, a `hop` or `shortest_path` result included,
  gives the same result as before (#223).
- **Behaviour change:** an unknown keyword argument to `scan_edges`,
  `scan_nodes`, `read_edges` or `read_nodes` raises `TypeError` naming the
  function called (`read_edges() got an unexpected keyword argument 'foo'.`),
  with the option to use for another library's name for one (`sep` and
  `separator` → `delimiter`, `header` → `has_header`, `na_values` and
  `null_values` → `null_value`, `quotechar` → `quote`, `escapechar` →
  `escape`), or the closest option it takes for a misspelling
  (`delimter` → `did you mean delimiter=?`). It raised
  `NotImplementedError: scan format options (...) are not supported yet`
  (#216).
- **Behaviour change:** a scan's paths are checked where it is made. A path
  with an extension a scan does not read, or an HTTP URL with a query string,
  raises the error (class and message) `collect()` raised. A path that is
  not a string, a `pathlib.Path` or a list or tuple of them raises
  `TypeError` (#216).
- `sample(n)` without a seed is documented as deterministic: it draws with a
  fixed default seed, so it keeps the same rows on every call and every run.
  Pass a different `seed` for a different draw. Results are unchanged (#216).
- A `pathlib.Path` works as a scan path. It raised `NotImplementedError` at
  `collect()` (#216).

- **Behaviour change:** `group_by` keys, `distinct`, `n_unique` and join keys
  compare floats in the total order filters and `sort()` use: `-0.0` equals
  `0.0`, every NaN equals every NaN whatever its sign and payload, and NaN joins
  NaN. They compared raw bits, so the same column grouped one way and filtered
  another. This covers top-level `float16`, `float32`, `float64` and
  dictionary-of-float columns, every join `how` (including right/outer key
  coalescing, where a right key fits the left type in total order: `-0.0` fits
  an integer key as `0`) and engine frames. A float nested in a struct or list
  column still compares by its bits. Nulls are unchanged: one group in `group_by` and `distinct`, and never
  a join match. A group or distinct row shows its first row's value, matching
  first-appearance row order; a joined row keeps its own key value, and an
  aggregate over a key column folds the original values. With `k = [-0.0, 0.0,
  NaN, -NaN, null]` (`-NaN` is what `0/0` gives on x86), `v = [1, 2, 3, 4, 5]`:

  | call | before | after |
  |---|---|---|
  | `group_by("k").agg(s=col("v").sum())` | `-0.0: 1`, `0.0: 2`, `NaN: 3`, `-NaN: 4`, `null: 5` | `-0.0: 3`, `NaN: 7`, `null: 5` |
  | `select("k").distinct()` | 5 rows | `-0.0, NaN, null` |
  | `group_by(...).agg(u=col("k").n_unique())` | 4 | 2 |
  | `join(other, on="k")`, `other.k = [0.0, NaN]` | `0.0` and `NaN` match once each | `-0.0` and `0.0` match `0.0`, `NaN` and `-NaN` match `NaN` |

  Results without a `-0.0` or a NaN other than the positive quiet one are
  unchanged, byte for byte. The key is canonicalized once, as a hidden copy,
  before anything hashes it, so the parallel order-preserving partition (#212)
  and the exact float folds are unchanged (#215).
- **Behaviour change:** error messages no longer show the engine's internals
  (#214). A message names the step or argument, says what was wrong and what to
  do; no message contains DataFusion's `?table?` qualifier, a private
  `__ursa_` column, serde's or pyo3's wording, or a DataFusion/Arrow variant
  prefix (`Execution error:`, `Arrow error:`, `Error during planning:`,
  `This feature is not implemented:`, `Schema error:`). Where Ursa rewords an
  engine error, the engine's text is the exception's `__cause__` (a
  `RuntimeError`); in Rust, `PlanError::source()` returns it. Every exception
  class is unchanged, and so is every result. The messages that changed (old →
  new; `…` is the rest of the new message):
  - comparisons: `Function 'greater' has no kernel matching input types
    (string, int64)` → `cannot compare string with int64 (string > int64);
    compare values of one type` (every operator and type pair), and `Integer
    value N not in range: LO to HI` → `the integer N does not fit the type both
    sides are compared as (range LO to HI), so the comparison would not be
    exact; …`;
  - DataFusion's planning errors: `Error during planning: Cannot coerce
    arithmetic expression Utf8 * Int64 to valid types` → `cannot apply '*' to
    string and int64 (string * int64); arithmetic needs numeric operands`;
    `… logical boolean operation Boolean AND Int64` → `'&' combines boolean
    predicates (comparisons such as ur.col('a') > 1); got bool and int64` (and
    `'|'`); `… Int64 IS DISTINCT FROM Boolean` (from `~`) → `'~' negates a
    boolean predicate …; got int64`; `Function 'sum' failed to match any
    signature, errors: …` → `sum() needs a numeric column, and got a string
    column; sum() and mean() take numbers only, while min(), max(), count()
    and n_unique() take strings too` (and `mean()`, with the column's type;
    another aggregation reads `<fn>() cannot aggregate a <type> column`);
    `Cannot get result type for temporal operation Timestamp(µs) *
    Timestamp(µs): …` → `cannot apply '*' to timestamp[us] and timestamp[us]
    (…); this arithmetic is not defined for these types`; type names in these
    messages are pyarrow's (`dictionary<values=string, …>`, `decimal128(10,
    2)`, `timestamp[us]`), never DataFusion's (`Dictionary(Int32, Utf8)`);
    `Physical plan does not support
    logical expression AggregateFunction(…)` (an aggregation in a weight) →
    `an aggregation (.sum(), .mean(), ...) is not allowed here; …`;
  - Arrow errors: `Arrow error: Divide by zero error` → `division by zero in an
    integer expression; …`; `Arrow error: Cast error: Cannot cast string 'a' to
    value of Int64 type` → for join keys, `join(on=): the left and right keys
    have different types (the string 'a' cannot be read as int64); cast one
    side's key to the other's type first`, and for a graph column over a frame
    whose ids are of another type, `with_columns(): the frame's id column and
    the graph's node ids have different types (…); build the frame with ids of
    the graph's id type`; `join(on=): key 'k' keeps the left frame's type
    (Int64), which can't hold every value of the right frame's key (Utf8); …`
    names the types `int64` and `string`; `Arrow error: Invalid argument error: must
    either specify a row count or at least one column` → `select() needs at
    least one column`;
  - schema errors: `Schema error: No field named x. Valid fields are
    "?table?".a, …` → `unknown column 'x'; the frame has ['a', …].`, and
    `Schema error: Schema contains duplicate qualified field name "?table?".a`
    (a graph column named like an existing one) → `the result would have two
    columns named 'a'; …`;
  - graph verb arguments: `Execution error: invalid columns spec: invalid type:
    string "x", expected f64` → `pagerank(damping=) must be a number; got 'x'`,
    and `… invalid value: integer -1, expected u32` → `pagerank(max_iter=)
    must be a non-negative integer below 2**32; got -1` (every parameter of
    every verb); `ValueError: invalid plan: a plan argument is NaN, which has no
    JSON form` → `pagerank(damping=) must be a finite number; got NaN`;
    `This feature is not implemented: direction must be 'out', 'in', or 'both';
    got "x"` → `degree(direction='x') is not supported; use one of 'out', 'in',
    'both'` (also `closeness`, `neighbors().agg`, `hop`, `shortest_path`);
    `weight expression must be numeric; it produced a column of type Utf8` →
    `… of type string`; `weight expression references unknown edge column(s):
    ['x']` gains `; the edges have [...]`;
  - integer arguments: `argument 'n': 'str' object cannot be interpreted as an
    integer` → `hop(n=) must be an integer; got a str`, `out of range integral
    type conversion attempted` → `hop(n=) must be a non-negative integer; got
    -1` or `hop(n=) is too large; it must be below 2**32`, `can't convert
    negative int to unsigned` → `random_walk(seed=) must be a non-negative
    integer; got -1`, `int too big to convert` → `… is too large; it must be
    below 2**64` (also `random_walk(steps=)` and `walks_per_node=`);
    `head("x")`/`sample("x")`: `invalid literal for int() with base 10: 'x'`
    → `head(n=) takes an integer row count; got 'x' (str)`; `sample(-1)`:
    `Sample larger than population or is negative` → `sample(n=) must be a
    non-negative row count; got -1`;
  - plan arguments: `ValueError: invalid plan: invalid type: integer 1,
    expected a string` → `join(how=) must be a string; got 1` (also
    `hop(direction=)`, `shortest_path(direction=)`, `describe(direction=)`);
    `rename({"a": 1})` → `a rename() column name must be a string; got 1`;
    a plan argument of a type with no JSON form, `TypeError: Object of type X is
    not JSON serializable` → `<argument> cannot take a value of type 'X'` (as
    `pagerank(damping=) cannot take a value of type 'object'`), with the
    original exception as its `__cause__`; `rename(["a"])`/`rename(None)` → `rename() takes a
    dict of {old: new} column names; got …`; `TypeError: Object of type X is
    not JSON serializable` (a filter literal) → `a literal of type 'X' is not
    supported in a filter expression; use a bool, int, float, str or None, …`;
  - frames and edges: `AttributeError: 'str' object has no attribute 'kind'`
    → `filter() takes an ursa expression, such as ur.col('x') or
    ur.col('x') > 1; got 'age' (str)` (also `weight=`); `'NodeFrame' object has
    no attribute 'nodes'` / `'int' object has no attribute '_node'` → a
    `TypeError` that names the function, what it got and what to pass (every
    verb, traversal and stat; see the edge-frame entry under Changed, #223);
    `cannot pickle 'ursa._ursa.PlanNode'
    object` → `EdgeFrame objects cannot be pickled or deep-copied: a frame is a
    lazy plan over live data. …`; `argument 'src': 'int' object is not an
    instance of 'str'` → `src= must be a column name (a str); got 1 (int)`
    (`scan_edges(src=)` for a scan; `id=` raised `expected bytes, int found`);
    `KeyError: 'Field "x" does not exist in schema'` → `src column 'x' is not
    in the table; it has [...]`; `argument 'storage_options': …` →
    `storage_options= must be a dict of option names to string values; got …`;
  - seeds of another id type: `src and dst node-id columns must have the same
    type (both int64 or both string)` → `the node ids given are string but the
    graph's node ids are int64; pass ids of the graph's id type`;
  - unsupported shapes, now raised where the step is added: `collect() does not
    yet support the 'with_columns' step on an edge frame.` → `with_columns() of
    a graph verb is not supported on an edge frame; graph columns belong on the
    node frame: edges.nodes().with_columns(...).`; `… step after a
    random_walk.` → `with_columns() after random_walk() is not supported yet;
    collect() the walk and build a new frame from it with ur.from_arrow(...)
    first.`; `… step after describe().` → `with_columns() after describe() …`;
    `… step in a composed pipeline.` → `<step>() is not supported at this point
    in the pipeline yet; …`; `select(col("x").sum())` named `with_columns()`
    and now names `select()` (and `sort()`);
  - scans, now led by the scan and its path (`scan_edges('edges.parquet'):
    …`): `Error during planning: No files found at file:///…. Cannot infer
    schema …` → `no file matches the path; check it (a glob must match at
    least one file)`; `Execution error: scan_edges: endpoint column "x" not
    found in edge file "…"` and `Schema error: No field named x …` → `src
    column 'x' not found in the file; it has [...]` (`id column` for
    `scan_nodes`); `Parquet error: Parquet error: Invalid Parquet file. Corrupt
    footer` → `the file is not valid Parquet (corrupt footer)`; `Error when
    processing CSV file …\ncaused by\nObject Store error: Generic
    LineDelimiter error: …` → `could not read the file as CSV: …`; `This
    feature is not implemented: scan_edges supports .parquet and .csv in v0.1;
    got path "…"` → `only .parquet and .csv files can be scanned; …`;
    `scan: unsupported URL scheme "ftp" (…)` → `unsupported URL scheme 'ftp';
    use a local path or a file://, …`; `edge source "…" resolved but contained
    no rows; …` → `the file has no rows; …`;
  - more scan and storage messages: `src and dst node-id columns must be the
    same type (both int or both string); got Int64 and Utf8 in "…"` → `the src
    and dst columns must have one id type (both integer or both string); got
    int64 and string`; `node ids must be an integer or string column; Float64
    is not a supported id type` → `node ids must be an integer or string
    column; got double` (and `unsupported node-id type …; node ids must be
    int64 or string (Utf8)` → `node ids must be an integer or string column;
    got …`); `scan: bad object-store url: …` → `not a valid URL: …`; the http
    query-string message loses its `scan_edges:` prefix and trailing `got
    "…"` (the label names the scan and its path); object_store's `Generic HTTP
    error: Error performing HEAD <url> in …, after 10 retries, … - HTTP error:
    <cause>` → `could not read <url>: <cause>`, `Configuration key: 'k' is not
    valid for store 'S3'.` → `storage_options key 'k' is not an option of the
    S3 store; …`, and other `Generic S3 error: …` messages lose that prefix;
  - classes: every class is as before, with one fix: an engine error is a
    `ColumnNotFoundError` by its structure (a schema error, or Ursa's own
    "column … not found"), so a storage error whose path holds the word
    "column" (`s3://b/columns/x.parquet` not found) is now the `ComputeError`
    it is. An exception that is a subclass (`UnicodeEncodeError` for a string
    with no UTF-8 form) is raised as it is, and a reworded exception keeps the
    one it replaced as its `__cause__`;
  - the stats as plan nodes (#217): a `sample=` or `approximate=` of the wrong
    type, `argument 'sample': 'str' object cannot be converted to 'PyFloat'`
    → `avg_path_length(sample=) must be a number or None; got 'x' (str)`, and
    `diameter(approximate=) must be a bool; got 'x' (str)`. #217's own
    messages (`bool(expr)`'s `TypeError`, `describe(nodes=...)`, the stats'
    `direction=`, steps after a stat or on a bare `nodes()`) were already in
    this form and are pinned by the tests;
  - Ursa's own messages lose the variant prefix DataFusion put before them
    (`Execution error: output column name 'id' is reserved …`, `This feature is
    not implemented: neighbors().agg() needs a node attribute table …`, and
    the rest of the `weight expression …` and `neighbors().agg() …` family);
  - the scan messages #216 adds, in the same form (pinned in
    `tests/test_error_messages.py`): a list of paths is labelled with the list
    (`scan_edges(['a.csv', 'b.csv']): the paths in a list are read as one
    table, so each needs the same columns, with the same types, in the same
    order. Column 'w' is int64 in 'a.csv' and double in 'b.csv'. Write the
    files with matching types …`, and `… 'a.parquet' has the columns [s, d, w]
    and 'b.parquet' has [s, d]. Give every file the same columns …`; `… the
    paths in a list must be on one store …`), the CSV options name the call
    (`scan_edges(): delimiter must be one ASCII character; got ';;'. Pass a
    single character, such as ';'.`, `read_edges(): the CSV options
    (null_value=) only apply to .csv files, …`), and an unknown keyword names
    the function and the option to use (`read_edges() got an unexpected
    keyword argument 'sep'; use delimiter= instead.`). A stack too small for a
    plan raises `UrsaError: collect(): the frame's plan has N relational
    steps, more than the 65280 one plan can run. …`;
  - a CSV value that does not parse as its column's inferred type (#222):
    `scan_edges('g.csv'): Parser error: Error while parsing value 'yes' as
    type 'Boolean' for column 2 at line 1001. Row data: '[2,3,yes]'` →
    `scan_edges('g.csv'): column 'f' was inferred as bool from the first 1000
    rows, but line 1002 has 'yes', which is not a valid bool. Fix the value,
    pass null_value='yes' if it marks a missing value, or read the file with
    pyarrow.csv (column_types=) and pass the table to ur.from_arrow().` The
    message names the column, its type in pyarrow's spelling (`bool`,
    `int64`, `double`, `date32[day]`, `timestamp[s]`, ...), the value, and
    the value's line in the file, counted from 1 with the header as line 1.
    arrow-csv counted from 0, and from the start of each byte range when
    DataFusion split a large file across cores, so its line depended on the
    core count. Ursa now reads the failing column again, file by file in path
    order, and reports the first value that does not parse. The value and
    line are the same on any core count, and the message is the same with or
    without `null_value`. A glob or a list of paths also names the file
    (`line 9 of 'data/b.csv'`). When the engine's text for a timestamp has no
    value, the message says `has a value that is not a valid timestamp[s]`.
    The class is `ComputeError`, as before, and the engine's text is the
    `__cause__`.
- **Behaviour change:** a standalone graph verb is a full `NodeFrame` (#213).
  `ur.degree(e)`, `ur.pagerank(e)` and the other node-valued verbs called on
  their own are `edges.nodes().with_columns(<verb>=...)` with every frame
  method: `join`, `group_by`, `rename`, `sample` and `limit` now work (they
  raised `AttributeError: 'GraphExpr' object has no attribute 'join'`), and
  `isinstance(ur.degree(e), ur.NodeFrame)` is true, so a verb is also a
  `join`'s right side and a seed set. The methods return a plain `NodeFrame`.
  Inside `with_columns(...)` a verb is still an expression and builds no frame
  of its own; its `repr` and operators are unchanged.
- **Behaviour change:** `edges.nodes()` with no columns collects to its node
  set: one `id` column, the rows `with_columns(degree=ur.degree(edges))` has in
  the same order (the parent graph's nodes over a filtered frame, the nodes of
  the rows after a reshaping step). Relational steps and joins after it run on
  those rows, and a `join` whose right side is a bare `nodes()` now builds. It
  raised `NotImplementedError: collect() on this NodeFrame needs a source ...`
  (#213). A first `with_columns` of scalar expressions runs on that node set
  too (`e.nodes().with_columns(y=ur.col("id") + 1)`), as do the steps before
  and after it. Over a filtered frame or a traversal result the node set is
  the parent graph's (`ur.hop(e, 1).from_([0]).nodes()` has every node), as
  `degree` and `describe` read it; `describe(f, nodes="touched")` counts the
  touched ones. The row is gone from `docs/limits.md`.
- **Behaviour change:** an ursa expression has no truth value. `bool(expr)`
  raises `TypeError: the truth value of an ursa expression is ambiguous ...`,
  as Polars does, so `if ur.col("a") == 1:`, `ur.degree(e) in frames` and
  `a and b` over expressions fail instead of always passing. `==` still builds
  an expression; combine predicates with `&`, `|` and `~` (#213).
- `ur.density`, `ur.avg_path_length` and `ur.diameter` run as plan nodes, as
  `describe` does (`Plan::Stat`). `ursa._ursa.graph_density`,
  `graph_avg_path_length`, `graph_diameter` and `PlanNode.graph_index` are gone.
  Over a whole graph or a reshaped edge set the values are byte-identical.
- Frames hold Rust plan objects (#193, the last item of #189). An `EdgeFrame`
  or `NodeFrame` holds one `ursa._ursa.PlanNode`, as a Polars `LazyFrame` holds
  its plan: each method converts its arguments, calls into Rust, which builds
  and validates the next step (`ursa_plan::lazy`, `ursa_plan::infer`), and wraps
  the new node in a frame of the same type. `collect()`, `schema()` and
  `explain()` run there, and so do the caches: a frame's topology index (with
  its weights, masks and symmetric views) and a scanned node table live on the
  Rust state a frame shares with the derivations that keep its rows, so a
  derivation made before a build still sees it. Python keeps the API surface,
  input conversion (pandas/polars/numpy/lists to Arrow, expressions and
  arguments to the plan IR), interop egress and the datasets, plus four small
  callbacks (`ursa._execute`): a seed iterable's conversion, the stdlib's
  seeded draw for `sample`, the `on_null="drop"` warning and an in-memory
  table's identity token. Nothing in Python lists the engine's steps, verbs,
  aggregations, joins, directions or modes any more; a test fails if a module
  does. `ursa._ursa.run_plan`, `resolve_index` and `scan_build_index` are gone.
  Results are byte-identical: three parity harnesses (10,928 plans) give the
  same schema, values (floats by their bits), row order and errors as before,
  on one core and on four. Building a step, its validation included, takes
  about 8 µs (2.3 µs before, when nothing was checked), however long the chain
  before it and however wide the frame: a check reads its input's results, and
  a frame joined with itself is checked once per side, not once per path. A
  20-step pipeline on karate builds and collects in 5.8 ms, as before, and a
  small collect is 0.18 ms against 0.21 ms (4 cores, medians of 5 interleaved
  runs). A frame drops its chain a step at a time, so a long one drops on a
  small thread stack.
- **Behaviour change:** a step that cannot run raises on the line that adds it,
  not at `collect()`. The exception class and message are the ones `collect()`
  raised. What moved:
  - an unknown column in `filter`, `select`, `with_columns`, `rename`, `sort`,
    `group_by` or `agg` (`ColumnNotFoundError: sort() references unknown column
    'x'; the frame has [...]`), a `join` key missing from either side, the node
    id column a graph column attaches by, a weight's edge column, and an edge
    frame whose steps dropped `src` or `dst` under a graph op;
  - two output columns with one name (`select`, `rename`, a join's non-key
    columns), and a graph column named `id`;
  - a filter that is not a boolean predicate, an operator or expression node a
    filter does not take, a role (`ur.src()`, `ur.dst()`, `ur.id()`) the frame
    does not have, and a comparison between types that do not compare
    (`ComputeError: ... has no kernel matching input types (string, int64)`, or
    the `ValueError` for an aware against a naive timestamp);
  - every unsupported shape (`NotImplementedError`): a step after `describe()`
    or a `random_walk` other than a relational step or a join, a graph verb in
    an edge frame's `with_columns`, `reverse()` after a traversal, a traversal of
    a traversal result, a step between a traversal and a graph op over it, a
    `with_columns` after another step on `edges.nodes()`, an unknown `how`, a
    graph verb's unsupported `mode=`, `dtype=`, `weight=` or `neighbors()` form,
    and a `join` whose right side does not collect;
  - an argument the step could not take: `sort([])`, a `descending` list of the
    wrong length, a `select` item that is not an expression, `group_by` keys or
    aggregations of the wrong form, `join(on=None)`, a non-integer `head(n)` or
    `sample(n)`, a non-frame `join(other)`, and a literal with no JSON form.

  These stay at `collect()`, since only the rows (or the files) tell: a null
  endpoint, an integer divide by zero, a value out of range, a right or outer
  join key the left type cannot hold, a missing or empty file, a scan's columns
  (the file is read then, and may change in between), `store=`, a scan of
  several files, and an invalid graph verb parameter value. When a
  plan has a step the plan alone shows is wrong and also an error only the rows
  show earlier in it, the step's error is now the one raised. A step on an edge
  frame is checked even where a later use reads only the frame's topology:
  `ur.degree(e.select("s", "d", "nope"))` and
  `e.filter(ur.col("nope") > 1).nodes()` used to run, skipping the step, and
  now raise where the step is added. One message reads differently: a NaN or
  infinite graph-verb parameter raises `ValueError: invalid plan: a plan
  argument is NaN, which has no JSON form` (it quoted a JSON parser offset).
  The guard on steps on a traversal's edges before `nodes()` is raised by the
  first `with_columns` after `nodes()`, which raises the graph op's own guard
  instead when its edges are those, as `collect()` did. Two other errors read differently. A role column that is not a string
  (`scan_edges(path, src=1, dst="d")`) raises `TypeError: argument 'src': 'int'
  object is not an instance of 'str'` where the frame is made (`collect()`
  raised `ValueError: invalid plan: invalid type: integer \`1\`, expected a
  string`). An argument the plan could not read keeps that message but no longer
  ends with the JSON parser's `at line 1 column N`.
- `collect()` now hands the whole query to Rust as one plan. The frame is
  serialized to a plan IR in `ursa-plan` (`ursa_plan::plan::Plan`), and a single
  entry point, `execute_plan` (`ursa._ursa.run_plan` in Python), picks which
  executor runs it and rejects unsupported shapes, with the same error messages
  as before. The Python layer no longer decides which of the engine's seven entry
  points to call. Results are unchanged. Caches, subgraph masks, plain-source
  reads and the steps the engine's tail can't run in written order still run in
  Python, called back from the executor as it needs them. `run_node_query`,
  `run_join_query`, `run_hop_query`, `run_path_query`, `run_walk_query` and
  `graph_describe` are gone from `ursa._ursa`. `ursa-plan` gains plan
  conformance tests: JSON plans over karate and other small graphs, with
  expected output recorded from the Python package (#190, part of #189).
- One expression evaluator: every `filter` now runs in Rust through the same
  DataFusion lowering, wherever it sits. Before, `pyarrow.compute` evaluated
  filters on plain frames, subgraph-view masks and steps after the engine's
  tail. Subgraph masks are built in Rust, in dense id space; a traversal
  result's mask comes straight from the reached node set. Plain sources are
  DataFusion scans: `scan_edges(...).filter(...)` pushes its leading filters
  into the read, so Parquet skips row groups whose statistics rule them out.
  Masks are cached on the graph index, keyed by the view, so two frames with
  the same filter share one. A `scan_nodes` frame keeps one table, the union
  of the columns read so far, instead of one table per projection (#178).
  Results are unchanged, except for NaN (next entry) (#192, part of #189). On 10M
  edges (4 cores): the first masked `degree` over a scan, 0.24s to 0.11s; the
  mask of a 2-hop traversal result from 2,000 seeds, 0.92s to 0.24s; a
  1%-selective filter on a 10M-row Parquet file sorted by the filtered column,
  0.12s to 0.010s.
- **Behaviour change:** NaN compares in total order in every filter: NaN equals
  NaN and is greater than every number, as in `sort()`. Filters inside an
  engine query already did; filters on plain frames, subgraph masks and steps
  after the engine's tail compared IEEE-style (any comparison with NaN false,
  `!=` true). With `f = [0.5, NaN, null, 2.0, -1.0]`, a plain frame keeps:

  | filter | before | after |
  |---|---|---|
  | `f > 1` | `2.0` | `NaN, 2.0` |
  | `~(f > 1)` | `0.5, NaN, -1.0` | `0.5, -1.0` |
  | `f == nan` | none | `NaN` |
  | `f != nan` | `0.5, NaN, 2.0, -1.0` | `0.5, 2.0, -1.0` |
  | `f != f` | `NaN` | none |
  | `f / 0 > 1` | `0.5, 2.0` | `0.5, NaN, 2.0` |

  Nulls are unchanged: a comparison with null is null, and the row is dropped
  (#199).
- Filters inside an engine query (after graph columns, a join or a traversal)
  accept every literal a plain-frame filter does: datetimes, dates, times,
  timedeltas, `numpy.datetime64`/`timedelta64` (a unit of a day or finer),
  `Decimal` (up to 76 digits), `bytes`, NaN, infinity and `None`. They used to
  raise `TypeError: Object of type ... is not JSON serializable` (or
  `ComputeError` for NaN and infinity, "unsupported literal type" for `None`).
  A day-unit `numpy.datetime64` now works on plain frames too (it raised a
  `TypeError`); a month or year unit raises a `TypeError` that says so (#192).
- Every filter compares the way plain frames did: operand types pyarrow had no
  comparison kernel for stay errors, timestamps, durations and times compare
  at the finer unit, an integer past 2**53 against a float and a `uint64` past
  2**63 against a signed integer stay "not in range" errors. Engine filters
  used DataFusion's coercion, which parsed `ur.col("n") == "1"` as a number and
  compared timestamps at the coarser unit (#192).
- Such errors are `ursa.ComputeError` on every path. Plain frames and subgraph
  masks used to raise pyarrow's exceptions: `ArrowNotImplementedError` (a
  `NotImplementedError` subclass) for a type mismatch such as
  `ur.col("n") == "x"`, and `ArrowInvalid` (a `ValueError` subclass) for an
  integer divide by zero or a value "not in range". The engine already raised
  `ComputeError`. A timezone-aware against a naive timestamp of the same unit
  stays a `ValueError` (#192).
- A `string_view` column compares with a string literal; pyarrow had no kernel
  for it (#192).
- `ursa._ursa` no longer has `hop_reached_nodes_query`,
  `shortest_path_nodes_query`, `scan_edges_arrow`, `scan_edges_table_arrow` or
  `scan_nodes_arrow`; the plan reads and masks itself (#192).
- **Behaviour change:** `louvain` partitions differ from 0.4.1 for the same
  seed. Local moving now revisits only the neighbours of nodes that moved, and a
  level stops when a sweep's worth of work gains less than 1e-7 modularity (with
  a hard cap of 64 sweeps' worth), instead of sweeping until no node moves.
  Modularity is equal or higher on most graphs; results stay deterministic for a
  given seed and identical on any thread count. Louvain is now near-linear in
  graph size: 1M edges takes 2.2s, down from about 6 minutes (#125, #185).
- Faster and leaner; outputs are byte-identical unless noted. Timings on a
  4-core machine:
  - Repeated weighted collects over a `scan_edges` frame no longer rescan the
    file and rebuild the index. The evaluated `weight=` vector is cached on the
    index (up to two expressions), so a repeat skips the read entirely: weighted
    PageRank over a 10M-edge scan, 2.2s to 1.4s, and peak memory 1.0 to 0.68 GB
    (#179).
  - `direction="both"` builds its symmetric graph once per index, straight from
    the cached undirected adjacency, and it is its own transpose; the weighted
    view is built flat and shared within a query. PageRank with
    `direction="both"` on 10M edges: 0.91s to 0.34s; weighted, 4.3s to 1.4s and
    1.9 to 1.2 GB peak (#180).
  - A filtered or traversal-result edge frame computes its edge mask once and
    reuses it on later collects: a repeated masked `degree` over a 10M-edge scan,
    0.19s to 0.03s (#181).
  - Graph columns on a node attribute frame are attached by a dense-id gather
    instead of a hash join and a re-sort into table order: degree onto a
    1M-node table, 0.10s to 0.02s (#182). A float `group_by().agg(mean)` over
    such a frame now sums in table order; it previously followed the join's
    emit order, which varied in the last bits between runs.
  - Queries and scans reuse their DataFusion session, and scans of one object
    store with the same `storage_options` reuse one client and its connection
    pool. Local Parquet footers and statistics are cached across collects and
    revalidated by size and modification time, so a file rewritten in place is
    read afresh (#183).
  - Weighted closeness sums only the nodes each source reaches, so sparse
    graphs no longer pay O(n²): 80k nodes, 1.27s to 0.23s. `avg_path_length`
    and `diameter` reuse per-thread BFS scratch: about 12× faster on sparse
    graphs. Betweenness reduces its partial sums in bounded windows, so exact
    runs no longer hold O(sources/64 × n) memory; small samples run their
    sources in parallel, and unweighted Brandes reads predecessors from the
    in-adjacency (#184).
  - Building the index over compact integer ids (`0..n`, or any dense range, in
    any order) interns through a direct table instead of a hash map: about 1.4×
    faster in memory and up to 1.7× from a Parquet scan, with a smaller id map.
    Sparse ids switch to the hash map automatically. Id lookups over columns with
    no nulls skip per-row null checks (#186).

- Every relational step now runs in the engine, lowered to one DataFusion plan
  in the order written: `filter`, `select`, `with_columns`, `rename`, `sort`,
  `head`, `distinct`, `sample` and `group_by().agg()`, on any frame. Before,
  the engine ran a fixed-order tail of them (`filter → group_by → distinct →
  sample → sort → head → rename`) and pyarrow ran whatever didn't fit, after the
  engine returned. The order guarantees (unsorted output in input order, stable
  sorts, `distinct` and `group_by` at first occurrence, `sample` in input order)
  are implemented once, and cost an ordinal only above an operator that
  reorders rows (#191, part of #189). This lifts these limits:
  - two `with_columns` steps in one plan, and `with_columns` after any other
    step: it computes over the rows and columns the steps before it leave, and
    an algorithm's column attaches to them by the node id column;
  - `with_columns` of expressions other than graph verbs, such as
    `with_columns(v2=ur.col("v") * 2)`; a keyword naming an existing column
    replaces it in place;
  - a tail (`filter`, `sort`, `head`, ...) after `describe()`;
  - `sort` by an expression, such as `sort(ur.col("v") * -1)`;
  - `select` of an expression, named by its `.alias()` or else its first
    column.

  On a 1M-node graph (4 cores, medians of 6 interleaved runs): a `filter` after
  an algorithm, 6.8 ms to 5.7 ms; a `head`, 2.3 ms to 2.5 ms (within noise); a
  `filter` + `group_by` (a count, a float sum and a float max) + `sort` tail over
  a 1M-row attribute frame, 26 ms to 39 ms. The float aggregations now fold each
  group's values in input order, as a plain frame always has, which keeps every
  bit of a sum reproducible but runs them less in parallel.
- Joins run in the engine, anywhere in a plan (#191, part 2 of 3, part of
  #189). The right side of a `join` is built like any frame, with its steps
  lowered, instead of being executed as a separate plan; both sides are put in
  order, numbered and joined in one DataFusion plan, and the steps after the
  join lower onto it. This lifts these limits:
  - any number of `join` steps in one plan (`a.join(b).join(c)`), before or
    after any other step, `with_columns` included;
  - `join` on a traversal result (`hop`, `shortest_path`), after a
    `random_walk`, and after `describe()`, on either side of the join;
  - a right side that is any frame: a graph column, an algorithm result, a
    traversal or another join.

  `how` takes `"right"`, `"outer"` (also spelled `"full"`, Polars' name),
  `"semi"` and `"anti"` as well as `"inner"` and `"left"`. The output is the
  left frame's columns, then the right frame's non-key columns (none for
  `semi`/`anti`); each key appears once, holding the right key on a row only the
  right frame has, with the left key's type for every `how` (a `right` or
  `outer` join whose right key holds a value that type can't raises a
  `ValueError`). Null keys never match. The row order is fixed:
  - `inner`, `left`, `semi`, `anti`: the left rows in order, each followed by
    its matches in right-frame order (as before for `inner` and `left`);
  - `right`: the mirror image, the right rows in order, each followed by its
    matches in left-frame order;
  - `outer`: `left`'s order, then the unmatched right rows in right-frame
    order.

  An unknown `how` now says which are supported: `join how='cross' is not
  supported (use ['anti', 'full', 'inner', 'left', 'outer', 'right', 'semi']).`
  On a 4-core machine (medians of 6 interleaved runs): a plain join of two
  1M-row tables, 71 ms to 68 ms (within noise); a 1M-row attribute frame
  joined to a degree result, 74 ms to 73 ms. A two-join pipeline over them
  runs as one plan in 98 ms, against 115 ms as two collects with the first
  result re-ingested, the only way to write it before.
- Graph ops run over reshaped edge sets (#191, part 3 of 3, part of #189). A
  graph algorithm, traversal, `random_walk` or `describe` over an edge frame
  after `distinct`, `sample`, `join`, `group_by().agg()`, `sort` or `head` runs
  over the graph of that frame's rows: exactly what collecting the rows and
  building a new frame with `ur.from_arrow(...)` gives, node order and row
  order included. For example `ur.pagerank(e.group_by("s", "d").agg(w=ur.col("w").sum()),
  weight=ur.col("w"))`, `ur.degree(e.join(allowed, on="s", how="semi"))` or
  `ur.hop(e.distinct(), 2).from_([0])`. A `filter` written after the reshaping
  step is a subgraph view of the reshaped graph, as on any edge frame;
  `select`, `rename` and `with_columns` keep the rows, so a weight or filter
  after them reads the columns they leave. The edges must keep their `src` and
  `dst` columns; a step that drops one raises `ColumnNotFoundError` naming the
  step (a `rename` does not move a role).

  The topology of a reshaped edge set is cached for the session under a
  fingerprint of its edge plan: the plan as written, an in-memory table's
  identity, and a local file's size and modification time (a rewritten file is
  read again). Repeated collects reuse it, with its weight, mask and
  symmetric-view caches, as a source frame's index is reused (#179). The cache
  holds four topologies, least recently used evicted, each a whole graph index
  with its weights and masks, for the life of the process; a plan over a
  remote file, or a `sample` whose seed has no exact JSON form (bytes, an int
  past 64 bits, a non-finite float), builds its topology on every collect. This lifts these limits:
  - a graph algorithm over a `distinct`, `sample`, `join` or `group_by` result;
  - a step other than `filter` on an `EdgeFrame` before `nodes()`:
    `e.head(100).nodes()` has the node set of those rows;
  - graph columns over different edge frames in one `with_columns`
    (`nodes.with_columns(pr=ur.pagerank(e), d=ur.degree(e.filter(...)))`). Each
    edge frame's columns attach to the frame's rows by node id, as an attribute
    frame's always have; a node another graph lacks gets null there. On
    `edges.nodes()` the first graph column's edges give the node set (or the
    reshaped edges `nodes()` was called on);
  - `with_columns` of scalar expressions on an `EdgeFrame`.

  On a 4-core machine (medians of 5 interleaved runs): weighted pagerank over a
  10M-edge frame aggregated by `group_by("s", "d")` takes 6.0s on its first
  collect and 1.7s repeated, against 6.2s for collecting the aggregate and
  re-ingesting it every time. A `with_columns` of pagerank over 10M edges and
  degree over a filtered view of them, on a 1M-row attribute frame, takes 0.25s
  in one collect against 0.27s as two.
- **Behaviour change:** a graph op over an edge frame whose `select`, `rename`
  or `group_by` dropped its `src` or `dst` column raises `ColumnNotFoundError`:
  `a graph op needs the edge frame's src column 's', but rename() renamed it to
  'a'; a rename does not move the src role, ...`. A traversal, `random_walk` or
  `describe` over such a frame used to ignore the step (#191).
- **Behaviour change:** a step behaves the same wherever it runs. Before, the
  same step could give different results on a frame the engine ran (after a
  graph algorithm, a traversal or a join) than on a plain frame, depending on
  where it fell in the fixed-order tail. Every step now has the plain frame's
  semantics:
  - `sample(seed=)` after a graph algorithm, join or group_by now picks the
    same rows as on a plain frame; picks for a given seed differ from 0.4.x.
    Rows are drawn with the stdlib's seeded generator over the row positions,
    so any seed Python's `random` accepts works there too (a negative, string
    or very large seed used to raise).
  - `group_by().agg()` float `sum`, `mean`, `min` and `max` follow pyarrow's
    rules on every frame: values are added in input order, `min`/`max` skip NaN
    unless every value is NaN, and ties keep the first value. On an engine
    frame `max` could return NaN, or a value that was not the maximum, when the
    group had NaNs. An integer or boolean `mean` adds its values as floats in
    input order too, so it gives the same bits on any number of cores.
  - Every `group_by().agg()` output column is nullable, as on a plain frame (an
    engine frame marked `count`, `n_unique` and keys that held no null as
    non-nullable).
  - An unknown column raises `ColumnNotFoundError` on every frame and every
    step (`filter`, `select`, `with_columns`, `rename`, `sort`, `group_by`,
    `agg`), with one message shape: `sort() references unknown column 'x'; the
    frame has ['a', 'b'].` Before, the class depended on the step and the frame:
    `ValueError`, `ColumnNotFoundError` or `ComputeError`, with differing
    messages. `ColumnNotFoundError` now subclasses `ValueError` as well as
    `UrsaError`, so `except ValueError` still catches it.
  - `head(n)` with a negative `n` keeps no rows on every frame; an engine frame
    raised `OverflowError`.
  - A `select` or `rename` that would give two columns one name raises
    `ValueError` before the plan runs: `select() would produce duplicate column
    'f'.` A plain frame returned both columns (`select("f", "f")`, or
    `rename({"f": "g"})` when `g` exists).
- `group_by().agg()` with a float `sum`, `mean`, `min` or `max` (or an integer
  or boolean `mean`) no longer reads its rows through one serial hash
  repartition (#204). The rows are cut into fixed-size chunks, each chunk is
  hash-partitioned by the group key in parallel, and every partition reads its
  chunks' rows back in chunk order. Each group still folds its values in input
  order, so results are unchanged, bit for bit, on any number of cores. On 10M
  rows (4 cores, medians of 5 interleaved runs), before → after (the release
  before #191 part 1 in brackets):

  | `agg` | ~1k groups | ~1M groups | one group holds half the rows |
  |---|---|---|---|
  | float `sum` | 0.083s → 0.067s (0.100s) | 0.69s → 0.21s (0.46s) | 0.57s → 0.28s (0.43s) |
  | `count` + `sum` + `max` | 0.106s → 0.072s (0.108s) | 0.95s → 0.28s (0.64s) | 0.81s → 0.36s (0.61s) |
  | `count` alone | unchanged, 0.027s | unchanged, 0.19s | unchanged, 0.20s |

  PageRank over edges grouped by `(s, d)` with a float sum (10M edges), 3.96s
  to 2.08s, with peak memory 2.29 GB to 1.71 GB. The `filter` + `group_by` +
  `sort` tail over a 1M-row attribute frame, 23 ms to 22 ms (17 ms before #191
  part 1): its ~50 groups spread over 4 partitions only as evenly as they hash.

### Fixed

- **Behaviour change:** a CSV column of numbers whose first 1,000 rows hold a
  float spelling that arrow-csv's type inference reads as text (`+5`, `+.5`,
  `Inf`, `-nan`, `NAN`, `Infinity` and the other cases and signs of `nan`,
  `inf` and `infinity`) is `double`, as pyarrow reads it. It was `string`
  (even its `1.5`s), so a weight column with one such value failed in a
  weighted algorithm with a type error. Each value parses to pyarrow's bits:
  `+5` is `5.0`, `-nan` keeps its sign. `1e400` (`inf`), `-0` next to a float
  (`-0.0`), `nan`, `inf` and `-inf` already read as pyarrow reads them. A
  column of integers only, or with any other text in it, keeps its type, and
  so does every column without such a spelling. This holds with and without
  a `null_value`. `nan` still reads as NaN, as before; pyarrow's default
  options read it as null. Pass `null_value="nan"` to read it as null. A scan whose sample has a column of text reads that sample a
  second time, to check its spellings (#221).
- Long chains no longer crash the process (#216). `ur.degree` over 20,000
  chained filters segfaulted on the default stack (a recursive clone of the
  plan), and collecting a 20,000-step chain segfaulted on a 256 KB thread
  stack (a recursive drop). A plan's inputs are now shared, so cloning a plan
  copies one step, and dropped a step at a time; the reshaped-topology
  fingerprint walks the chain in a loop; plan (de)serialization and `Debug`
  move onto a heap-allocated stack segment when the thread's runs low. A
  frame with more than 64 relational steps runs its `collect()`, `schema()`,
  `explain()` and graph index build on a stack sized to it, since DataFusion's
  optimizer and planner recurse once per operator: a node frame filtered
  10,000 times after a graph column segfaulted on the default stack there.
  Plans of up to 64 steps run as before; the stack a plan may reserve is
  capped at 1 GiB (about 65,000 relational steps), past which `collect()`,
  `schema()` and `explain()` raise `UrsaError` naming the limit and saying to
  collect part of the chain first. `collect()`, `schema()`, `explain()` and
  graph ops over 20,000-step chains now work on a 256 KB thread stack.

- **Behaviour change:** `ur.density`, `ur.diameter` and `ur.avg_path_length`
  over a filtered edge frame or a `hop` / `shortest_path` result read its
  subgraph view, as `describe` and every graph op do (#210). They used to
  compute over the whole parent graph, ignoring the filter: on the issue's
  repro `ur.density(f)` was 0.333 (now 0.1667), `ur.diameter(f,
  approximate=False)` 2 (now 1) and `ur.avg_path_length(f)` 1.333 (now 1.0).
  The view is the parent's node set and only the kept edges, so
  `ur.density(f) == ur.describe(f).collect()["density"][0]`, and an exact path
  stat equals its value over a new frame of the kept rows. A sampled estimate
  (`avg_path_length(sample=)`, the default approximate `diameter`) picks its
  sources among the nodes at an end of a kept edge. Since the view's filter
  now runs, an error only the filter's rows show (an integer divide by zero) is
  raised by the stat too.
- `group_by()` by a dictionary (categorical) column with `int8`, `int16`,
  `uint8` or `uint16` codes, and `distinct()` over one, raised "Dictionary key
  bigger than the key type" when the result had more groups than the codes
  index: a key whose batches carry dictionaries of their own, or a second key
  that multiplies the groups. The aggregate now indexes such a key with
  `int32` codes and the result narrows them back to the column's type when its
  values fit; a result with more distinct values than the type indexes keeps
  `int32` codes.
- `describe()` over a filtered edge frame reported the unfiltered graph: every
  edge was counted, while `degree()` over the same frame read the filter as a
  subgraph view. It now reads the same view: the parent's node set, and only
  the kept edges for `n_edges`, `density`, `avg_degree` and `n_components`. A
  traversal result is described as the subgraph its reached nodes induce, and a
  filter above a reshaping step (`e.distinct().filter(p)`) masks the reshaped
  rows' graph. For `s = [0, 0, 1, 2]`, `d = [1, 2, 2, 3]`,
  `w = [0.1, 0.9, 0.9, 0.1]`, `ur.describe(e.filter(ur.col("w") > 0.5))` was
  `n_nodes=4, n_edges=4, density=0.333, avg_degree=1.0` and is now
  `n_nodes=4, n_edges=2, density=0.167, avg_degree=0.5` (#207). As with
  `degree`, the node set stays the parent graph's. So over a traversal result
  `n_nodes` is the whole graph's, every unreached node is its own component,
  and `density` divides by the parent's node count. A 10-node neighbourhood of
  a large graph has a density near 0.
- A Parquet scan could read a column as a single repeated value. With row
  groups `[NaN, NaN]` and `[1.0]`, or one row group `[NaN, 1.0, 1.0]`,
  `ur.scan_edges(p, ...)` read float column `r` as `[1.0, 1.0, 1.0]`; with
  string row groups `["a", "a"]` and two strings over 4 KiB, it read all four
  rows as `"a"`. A weight, filter or graph op over the column saw the same
  wrong values; `pq.read_table` and an in-memory frame read what was written,
  as the scan now does. Parquet statistics carry no min/max for an all-NaN
  float row group or a string past pyarrow's 4 KiB limit, and leave NaN out of
  float bounds. DataFusion 54 still marked the file's bounds exact, and read a
  column whose exact min equalled its exact max as that constant. Scans now
  keep a column's file-level min/max exact only when every row group backs
  them, and never for a float column: the bounds still prune, but no longer
  stand in for the values (#202).
- A comparison on a dictionary-encoded float column (`ur.col("w") > 1` on a
  categorical of floats, in memory or from Parquet) raised "Unsupported data
  type Dictionary(Int32, Float64) for function isnan". It now compares by
  value under the same total order as a plain float column (#199): NaN is
  above every number (#202).
- `sort()` orders floats as filters compare them (#201): every NaN is above
  every number whatever its sign bit, and `-0.0` equals `0.0`, so they tie and
  keep input order, dictionary-encoded float columns included. A NaN with the
  sign bit set, the usual result of `0/0`, used to sort before every number
  after a graph algorithm or a join. A descending sort now puts NaN first on
  every frame; a plain frame used to put it last in either direction. Nulls still come last. For `r = [1.0, NaN, None,
  2.0]`, `sort("r", descending=True)` was `2.0, 1.0, NaN, None` on a plain frame
  and is now `NaN, 2.0, 1.0, None`.
- On a frame the engine ran (after a graph algorithm or a join), a second
  `distinct()` over a dictionary-encoded (categorical) column could return
  duplicate rows (`f.distinct().select("c").distinct()`), and a `distinct()`
  after `group_by().agg()` raised "Schema contains duplicate unqualified field
  name" (#191).
- `hop`, `shortest_path` and `random_walk` over a filtered edge frame ignored the
  filter: `ur.hop(e.filter(ur.col("w") > 5), 2)` reached nodes through edges
  the filter removed. They now follow only the kept edges, and a graph op over
  such a traversal result (`ur.degree(ur.hop(e.filter(...), 1).from_(s))`)
  stays inside the filtered subgraph (#192).
- A graph op over a traversal of a reshaped scan
  (`ur.pagerank(ur.hop(ur.scan_edges(p).sample(100), 1).from_([1]))`) ran over
  the whole file's index; it now runs over the sampled rows' graph, as the
  in-memory equivalent does (#190, #191).
- `hop`, `shortest_path`, `random_walk`, `describe` and a graph column on an
  attribute frame ignored a `sort` or `head` on their edges, and ran over the
  whole graph: `ur.random_walk(e.head(3), ...)` walked edges `head` dropped.
  They now run over the graph of the kept rows (#191). A `sort` also changes
  the order rows come back in: `ur.hop(e.sort("w"), 2)` and
  `ur.shortest_path(e.sort("w"), ...)` follow the sorted rows' node and edge
  order (as a frame built from those rows does), not the unsorted frame's.
- The same graph ops ran over the original endpoints after a step that wrote
  new values into the `src` or `dst` column: `e.rename({"s": "d", "d": "s"})`
  or `e.with_columns(s=ur.col("s") + 10)`. They now read the endpoints from
  the rows the step leaves, as a frame built from those rows does (#191).
- A weight, or a filter on the edges, read the source's column where a
  `with_columns` on the edges had replaced it, or a column `select` had
  dropped: `ur.shortest_path(e.with_columns(w=ur.col("w") * 2), a, b,
  weight=ur.col("w"))` used the original `w` (#191).
- Graph columns on a 0-row in-memory node frame return an empty frame with the
  table's columns plus the computed ones, instead of raising "No field named
  __ursa_gid" (#153, #182).

### Security

- Bumped `rustls-webpki` 0.103.15 → 0.103.16 (RUSTSEC-2026-0382) and `tokio`
  1.53.1 → 1.54.1 (RUSTSEC-2026-0386). RUSTSEC-2026-0391/0398/0403/0410 in
  `zstd` 0.13 are waived in `deny.toml`: the fixes need zstd 0.14, which arrow,
  parquet and DataFusion 54 do not accept yet, and none of the affected code is
  reached (#188).

## [0.4.1] — 2026-10-19

### Fixed

- Unsorted output now has a fixed row order on the engine paths that had none:
  an attribute frame with graph algorithms (`ur.from_arrow(attrs, id=...)
  .with_columns(pr=ur.pagerank(edges))`) returns the attribute table's row
  order, and `join()` returns the left rows in order, each followed by its
  matches in right-frame order. `group_by().agg()` and `distinct()` return rows
  in order of first appearance, and `sample()` keeps its picks in input order,
  on every path including plain frames. `head(n)` takes the first `n` rows of
  that order. Before, the order changed with the number of CPUs (DataFusion's
  partition count) on large inputs (#168).

## [0.4.0] — 2026-10-18

### Added

- `sort()` takes several keys, Polars-style: `sort(["club", "pagerank"],
  descending=[False, True])` or `sort("a", "b")`. `descending` is one bool for
  every key or one per key; later keys break ties; nulls sort last for every
  key; dictionary-encoded keys sort by value. Works on plain, scanned and edge
  frames, grouped and joined results, graph-derived frames and traversal
  outputs (#163). The sort is stable on every path: rows that tie on every key
  keep their input order (#165).

- `direction=` on `density`, `avg_path_length`, `diameter`, `describe`,
  `pagerank`, `closeness` and `betweenness`. The default stays `"out"`, so
  existing results are unchanged. `direction="both"` reads the rows as a simple
  undirected graph: each pair of nodes joined in either direction is one edge,
  and self-loops are dropped. It matches NetworkX on `G.to_undirected()`: on
  Zachary's karate club, density 0.139, `avg_path_length` 2.41 and diameter 5,
  against 0.0695, 1.27 and 3 with the default (#124). `closeness` also takes
  `"in"`; `pagerank` and `betweenness` reject it. See *Semantics vs NetworkX*.
- `join()` and `group_by().agg()` now compose in one lazy pipeline, in either
  order, and run as written: `join(...).group_by(k).agg(...)` groups the joined
  rows, and `group_by(k).agg(...).join(...)` joins onto the grouped result.
  Previously this raised `NotImplementedError` and needed two `collect()` steps.
- `from_networkx(..., symmetrize=)` controls whether reverse rows are written.

### Fixed

- A `sort()` after a graph algorithm or traversal returned rows that tie on
  every key in an order that depended on the machine's core count, not in
  input order. Ties now keep their input order, as on a plain frame: node
  order (or the attribute table's row order) after a graph algorithm, and the
  traversal's own output order after `hop`/`shortest_path`/`random_walk`
  (#165).
- `select("c").distinct()` kept duplicate rows on plain frames, because
  `distinct` ran over every column before `select` narrowed them (#162).
  Other orderings that were silently reordered are fixed too: `head` before
  `sort`/`filter`/`distinct`/`sample`/`join` now takes the first rows as
  written, a rename that swaps two names no longer mislabels the columns, and
  two `sort`s on a graph-derived frame no longer drop the first.
- `rename(...).sort(new_name)` (and `filter`/`select`/`group_by` on the new
  name) failed with "unknown column", because rename was applied last (#164).

- A plain `collect()` on a `scan_edges` frame returned only the endpoint
  columns, so `filter`/`sort`/`select`/`group_by` on any other edge column
  failed with "unknown column", and `sink_parquet`/`sink_csv` wrote endpoints
  only. A scanned edge frame now has every column of the file, in file order
  and with the file's types, exactly like the same table loaded in memory;
  a `select()` is pushed down into the scan. Graph ops still read only the
  columns they need, so index-build memory is unchanged (#160). Scanned
  endpoints also keep their file type in relational output (an `int32` column
  stays `int32`) instead of being widened to `int64`.
- Weight expressions on a `scan_edges` frame can reference the `src`/`dst`
  columns; previously they failed with "No field named ..." (#154).
- `sort()` on a dictionary-encoded (categorical) column raised
  `ArrowNotImplementedError`, and so did `sum`/`mean`/`min`/`max` over one in
  `group_by().agg()`. Sorting now orders by the values (not the dictionary
  indices), and the column keeps its dictionary type in the output (#159).
- `scan_edges` and `scan_nodes` now return rows in file order on every run.
  A file large enough to be read as several parallel partitions previously
  came back in a run-dependent order, so dense ids, component labels,
  `edge_ids` and PageRank's last bits changed between runs over the same
  file. Output over a scan now matches `from_arrow` over the same table
  exactly (#148).
- `scan_edges` and `scan_nodes` over a Parquet file with string ids failed
  with "Utf8View is not a supported id type", even for a plain `string`
  column, because DataFusion reads Parquet strings as `Utf8View`. Scans now
  read string columns as the file declares them, and the id map reads
  `Utf8View` natively (no cast, so the 2 GiB `Utf8` cap is not involved).
- Every string layout now works as node ids, scanned or in memory: `string`,
  `large_string`, `string_view` (including tables that came from polars
  through the Arrow C stream) and dictionary-encoded (categorical) ids, which
  previously raised `TypeError` or "Dictionary(Int32, Utf8) is not a supported
  id type".
- `filter()`/`sort()` on a `scan_nodes` frame with a string attribute column
  failed with `ArrowNotImplementedError` (no `string_view` kernel); string
  attributes now arrive as `string`. `neighbors().agg(n_unique=...)` over a
  dictionary-encoded string attribute is treated as a string, not cast to a
  number.
- A kernel that asked for the lazily built transpose or undirected view from
  inside a parallel loop could deadlock, e.g. `neighbors().agg()` or `hop` with
  `direction="in"`/`"both"` on graphs above 65,536 edges.

### Changed

- **Behaviour change:** relational steps (`filter`, `select`, `rename`,
  `sort`, `head`, `distinct`, `sample`, `group_by().agg()`, `join`) now take
  effect in the order they are written, as in Polars, on every collect path.
  Previously each path applied them in a fixed internal order, which gave
  wrong results for some orderings (see Fixed) and rejected others. Orderings
  that used to raise now run as written: `sort`/`head`/`rename` before
  `group_by`, a `filter` after `group_by` (SQL `HAVING`), `select` after
  `group_by`, chained `rename`s, and `rename` then `join` on the new key. A
  few pipelines that used to succeed incorrectly now raise: a `filter` on a
  column's old name after `rename`, a `filter` on a column that an earlier
  `select` dropped, and a non-filter step on the edges before `nodes()`. The
  common filter/sort/head/select tail on graph-derived frames still runs in
  DataFusion.

- **Behaviour change:** `from_networkx` now writes each edge of an undirected
  `nx.Graph`/`nx.MultiGraph` in both directions (a self-loop stays one row), so
  the default `direction="out"` gives NetworkX's undirected values for
  `pagerank`, `closeness`, `density`, `diameter` and the rest. Previously each
  edge was written once, which silently produced directed results. Pass
  `symmetrize=False` for the old one-row-per-edge frame. `nx.DiGraph` input is
  unchanged. On a symmetrized frame `betweenness` counts each unordered pair
  twice with the default; pass `direction="both"` to match NetworkX (#124).
- `.to_polars()` no longer appears in first-contact examples (the module and
  `ursa.datasets` docstrings, the Quickstart, `examples/quickstart.py`), which
  now print `collect()` or use `.to_arrow()`/`.to_dicts()`, so they run on a
  bare install. Polars remains an optional extra; its one example lives in the
  Output guide.
- The package summary (`pip show ursa-graph`) and the README install line now
  name the import name, `ursa`.

- Building the graph index over an unweighted `scan_edges` source no longer
  holds the scanned Arrow endpoints for the whole build. Each batch is interned
  and freed as it is decoded, inside one native call, so the 16 B/edge input
  never accumulates. On a 30M-edge Parquet file the build's peak memory fell
  from about 45 to 24 B/edge, and the footprint after the build from about 33
  to 17 B/edge, with build time unchanged (#149). Weighted scans keep the
  previous path, since their weight columns must outlive the build.
- Faster and leaner throughout; every kernel's output is unchanged unless
  noted. Timings on a 4-core machine:
  - Index build: known ids are interned in parallel, and scans read 128K-row
    batches. A 30M-edge Parquet scan and build went from ~2.9s to ~1.65s;
    with 2M string ids, from ~8.5s to ~3.1s.
  - In-memory frames (`from_arrow`, `from_polars`, `EdgeFrame(...)`, ...)
    no longer keep a concatenated copy of the `src`/`dst` columns next to the
    table; they share its chunks. On 30M int edges the build went from 2.7s
    to 1.6s (27 to 22 B/edge over the table); on 20M string edges, from 6.9s
    and 71 B/edge to 1.9s and 24 B/edge.
  - String node ids are stored once, in the id column's own buffers, instead
    of about 140 B of per-id overhead. On 20M edges and 2M ids the build peak
    fell from 36 to 27 B/edge.
  - The transpose that in-direction kernels use is built straight from the
    out-CSR, without per-row endpoint arrays, so it is no longer the peak:
    35 to 30 B/edge on a 30M-edge graph.
  - `triangle_count` uses the degree-ordered forward algorithm (6–7× faster
    on skewed graphs), and `clustering_coefficient` benefits too.
  - `label_propagation` (6×) and `louvain` (3–4×) count votes and community
    weights in dense arrays instead of hash maps. Louvain's aggregation now
    sums in a fixed order rather than a randomly seeded hash map's.
  - `pagerank` divides by out-degree once per node, not per edge (1.8×).
  - Weight expressions are compiled once and evaluated per batch, and
    columns that share an expression share one evaluation.
  - Smaller items: masks built from packed bits, a bounded CSR-build
    histogram on many-core machines, and a leaner strongly-connected-components
    kernel.
- An edge mask whose length does not match the graph's edge count is rejected
  instead of silently dropping the edges past its end.

### Security

- Bumped `rustls` (pulled in by the object-store TLS stack used for
  `s3://`/`gs://`/`az://`/`https://` scans) from 0.23.45 to 0.23.46 for
  RUSTSEC-2026-0346, -0347, -0348 and -0349.

## [0.3.0] — 2026-10-08

### Added

- `ursa.datasets`: bundled graphs that load offline from the wheel (`karate`
  with faction labels, `lesmis` weighted, `florentine`, `kite`), plus
  `facebook` (SNAP ego-Facebook), downloaded on first use and cached under
  `$URSA_DATA_HOME`. `list_datasets()` returns the registry.
- Interop constructors `from_edgelist`, `from_networkx`, `nodes_from_networkx`,
  `from_numpy` and `from_scipy_sparse`. networkx, numpy and scipy remain
  optional and are imported only when the matching constructor is called.
- `group_by(*keys).agg(...)`, with `mean`, `sum`, `min`, `max`, `count` and
  `n_unique` aggregations, optionally aliased or named through `agg(name=...)`.
- `join(other, on=, how=)`: an equi-join of two frames on shared key columns,
  `inner` or `left`. Distinct from the automatic attribute attach.
- `rename(mapping)` and `sample(n, seed=)` on the shared relational tail.
- Filter predicates now lower as a full algebra: string and numeric
  comparisons, boolean `&` / `|` / `~`, arithmetic, and column-to-column
  comparisons. Previously only a single `col <op> number` comparison executed.
- Graph operations over a filtered edge frame (subgraph views), and over a
  traversal result from `hop` or `shortest_path`.
- `dtype="f32"` on the float-valued kernels (`pagerank`, `closeness`,
  `betweenness`, `clustering_coefficient`) and on `neighbors().agg()`, which
  emits the result column as 32-bit float. The kernel still accumulates in f64
  and the emitted value is that result cast down, so it agrees within f32
  precision. The integer-valued kernels take no `dtype`. The default output is
  unchanged.
- `http(s)://` reads for a single hosted Parquet or CSV file.
- `on_null="drop"` on edge inputs (`EdgeFrame`, `from_arrow`, `from_edgelist`,
  `scan_edges`, `read_edges`), which filters rows with a null `src` or `dst`
  and reports the dropped count as a warning. The default remains `"error"`.
- Documentation site at <https://cldixon.github.io/ursa/>: a quickstart, one
  guide per task, a reference, a limits page, and a semantics reference that
  pins each kernel to the NetworkX call it is checked against. Every example
  on the site runs in the test suite.

### Changed

- A query naming several graph algorithms now shares work across its columns
  instead of recomputing per column. Two columns naming the same kernel with the
  same parameters run it once — including the same kernel at two output dtypes,
  since `dtype=` narrows on emit and so is not part of a computation's identity.
  Separately, `triangle_count` and `clustering_coefficient` in one
  `with_columns` now share the sorted-adjacency intersection pass they both rest
  on, where previously each ran its own; over a subgraph view they also share the
  masked undirected adjacency, which is rebuilt per use rather than cached. Values
  are unchanged and bit-identical either way.
- `rayon` is now an on-by-default feature of the `ursa-core` crate. With it
  disabled the crate compiles for `wasm32-unknown-unknown`, single-threaded, and
  `rand`'s default features — and so `getrandom` — are dropped, since the
  stochastic kernels use only seeded ChaCha streams. Serial and parallel outputs
  are bit-identical. This affects Rust consumers of `ursa-core` only: the Python
  wheels build with default features and are unchanged.
- `repr()` of a collected frame renders the head as a table with the shape,
  column names and dtypes, capped at 10 rows. It previously showed only a
  shape and a column list, which left results opaque in a REPL. The preview
  reads only the rows it displays, so its cost does not scale with row count.
- `to_polars()` raises a `ModuleNotFoundError` naming the `ursa-graph[polars]`
  extra when polars is absent, in place of a bare import error.
- The README documents installation, and the PyPI project metadata links the
  documentation site.
- `version`, `ModuleType` and `PackageNotFoundError` are no longer exposed in
  the `ursa` namespace. `__version__` and `__core_version__` are unchanged.

### Fixed

- `edges.filter(...).collect()` and `edges.distinct().collect()` return rows;
  both previously raised `NotImplementedError`.

## [0.2.0] — 2026-08-01

Performance improvements and syntax standardization.

## [0.1.1] — 2026-07-23

Fixed a missing Arrow dependency.

## [0.1.0] — 2026-07-21

Initial release.

[Unreleased]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.15.0...HEAD
[0.15.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.14.0...ursa-cli-v0.15.0
[0.14.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.13.0...ursa-cli-v0.14.0
[0.13.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.12.0...ursa-cli-v0.13.0
[0.12.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.11.0...ursa-cli-v0.12.0
[0.11.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.10.0...ursa-cli-v0.11.0
[0.10.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.9.0...ursa-cli-v0.10.0
[0.9.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.8.0...ursa-cli-v0.9.0
[0.8.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.7.0...ursa-cli-v0.8.0
[0.7.0]: https://github.com/cldixon/ursa/compare/ursa-cli-v0.6.0...ursa-cli-v0.7.0
[0.6.0]: https://github.com/cldixon/ursa/compare/v0.5.0...ursa-cli-v0.6.0
[0.5.0]: https://github.com/cldixon/ursa/compare/v0.4.0...v0.5.0
[0.4.1]: https://github.com/cldixon/ursa/compare/v0.4.0...99dc70f3e43dbc37b9fbd4ecd5d3a0fd18395e59
[0.4.0]: https://github.com/cldixon/ursa/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/cldixon/ursa/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/cldixon/ursa/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/cldixon/ursa/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/cldixon/ursa/releases/tag/v0.1.0
