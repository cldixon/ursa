---
name: ursa-sql
description: Write and run SQL for Ursa, a SQL engine for graph analytics over Parquet, CSV, JSON/NDJSON and Arrow files (the `ursa` command-line tool, crate ursa-cli). Use when a task needs graph algorithms (PageRank, degree, components, triangles, Louvain communities, centrality, shortest paths, k-hop neighbourhoods, random walks) over edge lists in files, when the user mentions Ursa SQL, `ursa`, `.ursa` database files or `CREATE PROPERTY GRAPH`, or when writing SQL that calls Ursa's graph table functions.
---

# Writing Ursa SQL

Ursa is a SQL engine for graphs, built on DataFusion. Files are tables, a graph is an edge table, and algorithms are table functions. You run it with the `ursa` binary.

## Start by looking

Never guess function names, parameters or defaults. Ask the engine:

```sql
SELECT name, family, summary FROM ursa_functions() ORDER BY family, name;
```

`ursa_functions()` has one row per graph function: `name`, `family` (`algorithm`, `statistic`, `traversal`, `combinator`, `generator`), `summary`, `networkx` (the NetworkX call it matches), `parameters` (a list of `{name, type, default, choices, range, doc}`; `range` is the numbers a numeric parameter accepts, such as `between 0 and 1`, and a value outside it is an error), `directions`, `outputs` (a list of `{name, type, nullable, condition}`; `condition` is NULL for a column every call has, else what the call must be given to have it, such as `with per_seed => true`), `same_as` (for DuckPGQ's name of a function, the Ursa function it runs) and `duckpgq` (true when DuckPGQ has the function by that name). Read it as JSON to see the parameters:

```bash
ursa --format json -c "SELECT * FROM ursa_functions() WHERE name = 'pagerank'"
```

In a database that already has graphs, list them with `SHOW GRAPHS;` and inspect each with `DESCRIBE GRAPH name;` before writing queries. Never redefine a graph that exists.

## Running ursa

```bash
ursa -c "SELECT * FROM 'edges.csv' LIMIT 3"            # in memory
ursa club.ursa --format json -c "SELECT * FROM degree(g)"  # a database file, JSON out
ursa club.ursa -f query.sql                             # SQL from a file (--file)
ursa --skill                                            # this guide, for the version installed
```

- Read results yourself as `--format json` (an array of objects) or `--format ndjson` (one object a line). Every row has every column, in order, with `null` for a null (in a JSON file `COPY` writes, too, from 0.17), and a list (`vertices(p)`, `array_agg`) is a JSON array. Use `--format csv` for files: a list, struct or map is quoted text (`"[1, 2]"`, with a string inside in single quotes where it needs them, `"['a, b', c]"`), a null is an empty field and `''` is `""`. JSON is the lossless format for nested results: read lists, structs and maps as JSON, not CSV. The default `table` is for people: it shows at most 40 rows (the first and last 20, then a footer such as `1,234 rows (40 shown)`); `--max-rows 0` shows every row. CSV, TSV, JSON and NDJSON write every row. Piped output is never cut to a width.
- Separate statements in one `-c` with `;`. They run in order.
- A `-f` file or stdin may hold the shell's dot-commands, one a line, as in DuckDB: `.mode json`, `.timer on`, `.read other.sql`, `.functions pagerank` (one function's parameters, one a line), `.schema` (the statements that define the database's views and graphs), `.once FILE` (the next result to a file). `.mode markdown` writes a Markdown table, for a person to read or paste; `.mode line` one `column = value` a line. A syntax error anywhere in a file runs none of it; otherwise the first error stops the run.
- A statement that returns rows prints a header even with no rows. DDL (`CREATE`, `DROP`) and `SET` print nothing. `COPY … TO` prints one row, `count`, the number of rows it wrote. A statement that fails prints nothing to stdout, not even a header.
- SIGINT (Ctrl-C) cancels a run: `ursa` prints `Error: interrupted` to stderr, writes nothing more to stdout, and exits with status 130.
- On error, `ursa` prints `Error: <message>` to stderr and exits with status 1. The message usually names the fix. DuckDB-only syntax (`SUMMARIZE`, `USING SAMPLE`, `PIVOT`, `PRAGMA`, apart from DuckPGQ's `show_property_graphs` and `create_vertex_table`) is refused with what to write instead. Common DuckDB habits work: `COPY ... TO 'f' (FORMAT parquet, HEADER, DELIMITER '|')`, `SET threads = 4`, `ORDER BY ALL`, `(a, b) NOT IN (SELECT x, y …)` in `WHERE`, `DROP GRAPH g`, and the functions `list_value`, `strftime`, `epoch_ms`, `arg_max` and `arg_min`, `//` (integer division), and one date part as `year(t)`, `month(t)`, `day(t)`, `hour(t)`, `week(t)`, `dayofweek(t)`, `epoch(t)`, `monthname(t)` and the like (from 0.17). Graph functions are table functions: `SELECT * FROM pagerank(g)`, never `SELECT pagerank(g)`.
- With no `-c`, `--file` or stdin, `ursa` starts an interactive shell and waits for input. Don't start it from an agent.

## Define a graph from files

Name each file as a view, then define the graph over the views:

```sql
CREATE VIEW members AS SELECT * FROM 'karate_nodes.csv';
CREATE VIEW ties AS SELECT * FROM 'karate_edges.csv';

CREATE PROPERTY GRAPH karate
  VERTEX TABLES (members KEY (id))
  EDGE TABLES (
    ties SOURCE KEY (src) REFERENCES members (id)
         DESTINATION KEY (dst) REFERENCES members (id)
  );
```

- `VERTEX TABLES` is optional. Without it, the nodes are the edges' endpoints: `CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));`
- Paths: `.parquet`, `.csv`, `.json`/`.jsonl`/`.ndjson` (newline-delimited JSON), `.arrow`, compressed CSV or JSON (`.csv.gz`, `.jsonl.zst`), a directory, or a glob (`'edges/*.parquet'`). `read_parquet(path)`, `read_csv(path, header => false, delim => '|')` and `read_json(path, format => 'array')` read a file whatever its extension; the first argument may be a list of paths. `read_csv` also takes `quote => ''` (no quoting), `types => {'fips': 'VARCHAR'}` for some columns and `columns => {'src': 'BIGINT', 'dst': 'BIGINT'}` to name and type them all (from 0.17). From 0.19: `names => ['src', 'dst']`, `all_varchar => true`, `nullstr => 'NA'` (or a list) and `skip => 2` (lines before the data); a file without a header has DuckDB's names, `column0`, `column1`, … (`column_1` before 0.19). Unaliased expressions get DataFusion's names (`SELECT 42` is `Int64(42)`), so alias them with `AS`. URLs work: `s3://`, `gs://`, `az://`, `https://`. Credentials come from the environment (`AWS_*`, `GOOGLE_*`, `AZURE_*`), AWS profiles (`AWS_PROFILE`, `~/.aws/`), gcloud's application default credentials, or the machine's role. There is no SQL statement for credentials. For a public S3 bucket, set `AWS_SKIP_SIGNATURE=true`.
- The source and destination columns must both be integers (of any width) or both strings. Cast in the view if they aren't.
- A graph is a schema: `karate.edges` and `karate.nodes` are tables.
- With `VERTEX TABLES`, the vertex table's keys are the nodes: a node on no edge is still a node (degree 0, a row in every algorithm's result). An edge whose source or destination is not a key is dropped, as in DuckPGQ; `describe(g)` counts them in `n_dropped_edges`. An edge with a NULL source or destination is dropped and counted the same way, with or without a vertex table, by every algorithm, traversal and `GRAPH_TABLE` alike; without a vertex table its other end is a node only if another edge has it. `g.nodes` lists exactly the nodes the algorithms see; `g.edges` is every row of the edge table. A vertex table's key must be unique and not NULL: one with a duplicate or NULL key is refused by the algorithms, `g.nodes` and `GRAPH_TABLE` alike (from 0.12), so deduplicate it in a view first (`SELECT DISTINCT ON (id) * FROM t WHERE id IS NOT NULL ORDER BY id`). (From `ursa` 0.7; in 0.6.0 the algorithms see only the edges' endpoints.) Keys with no edges cost the algorithms next to nothing (from 0.8), but they count: PageRank's scores sum to 1 over every key, so more keys means lower scores, and each is a community of its own, so count communities as `SELECT count(*) FROM (SELECT louvain FROM louvain(g) GROUP BY louvain HAVING count(*) > 1)`, not `count(DISTINCT louvain)`.
- A subgraph is a graph over a view that filters the edges. With the parent's `VERTEX TABLES`, it keeps every node; without, its nodes are only the endpoints of the kept edges. `describe(g, nodes => 'touched')` counts only the nodes on a kept edge.
- The syntax is SQL/PGQ's, so DuckPGQ graph definitions run as written (from `ursa` 0.7; 0.6.0 takes one vertex table with a `KEY` and one edge table). A graph can have several vertex and edge tables, `AS` names, `LABEL` and `PROPERTIES`. A vertex `KEY` can be left out: it is then the table's primary key, or the column the edges `REFERENCES`. A key can have several columns (from 0.19): `account KEY (bank, number)`, with `SOURCE KEY (from_bank, from_number) REFERENCES account (bank, number)`. A node's id is then a struct, `{bank: north, number: 1}`, in every function's result, `g.nodes`, `element_id(a)` and `vertices(p)`; read a part as `id['bank']`, and give a node as `source => {bank: 'north', number: 1}`. Each key column is an integer or a string. `bipartite_projection`, `bipartite_sets` and `max_matching` over two vertex tables do not take such keys yet. (Before 0.19 keys are one column.)
- An algorithm runs on one vertex table and one edge table. With one edge table the pair is implied (`pagerank(karate)`); otherwise name it after the graph, as DuckPGQ does: `pagerank(social, person, knows)`. The edges must run within the one vertex table, except for `bipartite_projection`, `bipartite_sets` and `max_matching` (from 0.18): they take an edge table between two vertex tables, which are then the two sides, and the vertex table named is the side to project onto (`bipartite_projection(shop, product, bought)`; customer 7 and product 7 stay two nodes). A graph of several tables has no `nodes`/`edges` tables; query its tables by their own names.

`DESCRIBE GRAPH` shows the two tables, their columns and where each comes from:

```sql
DESCRIBE GRAPH karate;
```

```text
┌────────────┬─────────────┬───────────┬─────────────┬──────────────┐
│ table_name │ column_name │ data_type │    role     │    origin    │
│    Utf8    │    Utf8     │   Utf8    │    Utf8     │     Utf8     │
├────────────┼─────────────┼───────────┼─────────────┼──────────────┤
│ nodes      │ id          │ Int64     │ node id     │ members.id   │
│ nodes      │ club        │ Utf8      │ NULL        │ members.club │
│ edges      │ src         │ Int64     │ source      │ ties.src     │
│ edges      │ dst         │ Int64     │ destination │ ties.dst     │
└────────────┴─────────────┴───────────┴─────────────┴──────────────┘
```

## Calling a graph function

A graph function goes in `FROM`. The first argument is the graph's bare name. Every other argument is named, with `=>` (a generator takes no graph, only named arguments):

```sql
SELECT id, pagerank
FROM pagerank(karate, damping => 0.9, direction => 'both')
ORDER BY pagerank DESC
LIMIT 3;
```

```text
┌───────┬─────────────────────┐
│  id   │      pagerank       │
│ Int64 │       Float64       │
├───────┼─────────────────────┤
│    33 │ 0.10346302655532816 │
│     0 │ 0.09922606398153283 │
│    32 │ 0.07331263552568053 │
└───────┴─────────────────────┘
```

- An algorithm returns one row per node: `id` plus a column named after the function (`pagerank`, `degree`, `louvain`, ...; `fastrp`'s is `embedding`). Rows have no order: always `ORDER BY`.
- A statistic (`density`, `diameter`, `avg_path_length`, `efficiency`, `describe`) returns one row.
- An answer that is not final by default comes with a notice on stderr (from 0.16): `pagerank` (defaults `max_iter => 100`, `tol => 1e-6`, NetworkX's values, with the field's usual stop: total (L1) change of the scores under `tol`, not NetworkX's looser node count × `tol`) and `label_propagation` (`max_iter => 100` sweeps) say when they stop at `max_iter` before converging; raise `max_iter`. `diameter` is exact by default up to 2^30 node and edge visits (any graph of 4,096 nodes and 258,000 edges), and above that a lower bound from 128 sources, with a notice; `approximate => false` is always exact, `approximate => true` always the bound.
- Community options (from 0.17): `label_propagation(g, labels => (SELECT id, label FROM ...), fixed => true, weight =>)` is semi-supervised: known nodes keep their label (`fixed => false`: can be outvoted), the rest take the labels that reach them, and the column holds your labels in their own type, NULL where none reaches. Without `labels` its column is a UInt32 naming a node. `louvain(g, level => 0)` is the first, finest level (NULL, the default, the last; past the last gives the last with a notice saying how many levels there are). `louvain(g, initial => (SELECT id, louvain FROM ...))` starts from a partition (integers from 0) and keeps its numbers, for communities stable between snapshots. `labels` and `initial` take a query, at most one row per node, and do not go inside `algorithms()`.
- Weak points: `articulation_points(g)` returns per node `articulation_point` (removing it splits its component), `pieces` (how many parts the component falls into without it) and `stranded` (nodes outside the largest part); with node weights, `values => (SELECT id, value FROM ...)` or `attribute => <expr over the node table>`, also `stranded_weight` (the stranded nodes' total weight, e.g. passengers; no value weighs 0); `core_number(g)` the node's k-core number, each neighbour counted once. `bridges(g)` returns one row per edge whose removal splits a component, not per node: `src`, `dst` and `edge` (the edge table's row, from 0), ordered by `edge`. Two rows the same way between two nodes are two edges, so neither is a bridge; a row each way is one edge. All three read edges as undirected and take no direction.
- Dense groups (from 0.17), all undirected, each pair of nodes one edge, self-loops ignored: `edge_support(g)` returns per edge `support`, the triangles it is in (its ends' common neighbours); `truss_number(g)` per edge the largest k whose k-truss holds it (2: in no triangle), so `WHERE truss_number >= k` is the k-truss as `core_number >= k` is the k-core. Both give `src`, `dst`, `edge` as `bridges` does, one row per pair of nodes, named by its first row. `maximal_cliques(g, min_size => 3, max_cliques => 1000000)` returns one `(clique, size, id)` row per member of each clique; more than `max_cliques` is an error, not a cut list: raise `min_size` or `max_cliques`.
- Connectivity beyond single points (from 0.17), undirected: `biconnected_components(g)` returns one `(src, dst, edge, component)` row per edge, `component` the block it is in, numbered from 0 by the blocks' first rows (a bridge is a block of its own; a self-loop is NULL). Nodes can be in several blocks; get them with `SELECT component, src AS id FROM biconnected_components(g) UNION SELECT component, dst FROM biconnected_components(g)`. `global_min_cut(g, weight =>)` returns the lightest set of edges that splits the whole graph in two (`nx.stoer_wagner`), as one `(id, side, cut_weight)` row per node: `side` 0 or 1, `cut_weight` the same in every row (unweighted: the edge connectivity). Every row is an edge, so rows between the same two nodes add up; a disconnected graph has `cut_weight` 0. The cut edges are those whose ends have different sides.
- Spectral (from 0.17), undirected, rows between two nodes add up, `weight =>` a strength: `algebraic_connectivity(g, weight =>, max_iter => 1000, tol => 1e-6, seed =>)` is one row, the Laplacian's second-smallest eigenvalue (`nx.algebraic_connectivity`): 0 when the graph is not connected, higher when it is harder to cut; it depends on size, so compare one graph with itself (`exclude =>`, `partition =>`). `fiedler(g, ...)` per node is its eigenvector (`nx.fiedler_vector`, sign fixed): `fiedler > 0` splits the graph in two parts with few edges between (on a large social network often a tiny fringe group against the rest: drop low `core_number` nodes with `exclude =>` first, or use `louvain`), `ORDER BY fiedler` lays the nodes in a line. In several components each has its own vector (with a notice; a node alone has NULL), so run it on one: `exclude => (SELECT id FROM connected_components(g) WHERE connected_components <> ...)`.
- Structural holes (from 0.17), directions ignored, self-loops left out: `constraint(g, weight =>)` is Burt's constraint per node (low: a broker between groups; `nx.constraint`), `effective_size(g, weight =>)` per node `effective_size` (neighbours less their redundancy) and `efficiency` (that over the number of neighbours); NULL for a node with no tie. A tie is the total weight of the rows between two nodes; without a weight, 1 for a pair joined one way and 2 both ways, so do not mix one-row and two-row undirected edges. Compare with `nx.effective_size(G, nodes=G)`: without `nodes`, NetworkX 3.7 with a recent SciPy is wrong. `local_efficiency(g)` per node is how well its neighbours reach each other without it (0 under two neighbours; `avg` is `nx.local_efficiency(U)`). `local_bridges(g)`: one `(src, dst, edge, span)` row per edge whose ends share no neighbour, `span` the distance between them without it, NULL when there is no other path.
- Scheduling on a conflict graph (from 0.17), directions, parallel rows and self-loops ignored: `coloring(g, strategy => 'largest_first' | 'smallest_last' | 'dsatur')` returns `(id, color)`, colours from 0 with no edge between two nodes of one colour (`nx.greedy_color`); `max(color) + 1` is the number used, greedy, so not proven the fewest: `'dsatur'` usually needs the fewest, and the largest clique is a lower bound. `independent_set(g, seed =>)` returns `(id, independent_set)`, true for a maximal set of nodes no two of which are joined; `WHERE NOT independent_set` is a vertex cover. A `seed` gives a random set, usually a little smaller.
- Robustness (from 0.16): `robustness(g, order => 'degree' | 'adaptive' | 'random', seed =>)` removes nodes one at a time and returns per node `removed` (its place in the order, from 1) and `largest_component` (the largest weak component left once it and every node before it are gone); `values => (SELECT id, score FROM ...)` or `attribute =>` removes by score instead, highest first (no score goes last). `avg(largest_component) / count(*)` is the robustness index R. Reads edges as undirected.
- More centralities (from 0.16): `strength(g, weight =>, direction =>)` is the weighted degree (`G.degree(weight=)`; unweighted, `degree` as a float). `eigenvector(g, weight =>, direction =>, max_iter => 1000, tol => 1e-6)` and `katz(g, alpha => 0.1, ...)` follow NetworkX (sum over in-edges, scaled to unit length; use `direction => 'both'` for undirected), stop as `pagerank` does, and give a notice when not converged (`katz` diverges when alpha >= 1 / largest eigenvalue).
- Whole-graph structure (from 0.16): `transitivity(g)` returns one row, `transitivity` (`nx.transitivity`) and `triangles` (an integer, each triangle once: use it rather than `sum(triangle_count) / 3`); `assortativity(g, direction => 'out' | 'both')` the degree assortativity (NULL when undefined).
- Homophily, "do nodes link to nodes like themselves" (from 0.17): `assortativity(g, attribute => club)` or `values => (SELECT id, value FROM ...)` compares that value instead of the degree: a column of numbers by correlation (`nx.numeric_assortativity_coefficient`), any other type by category (Newman's, `nx.attribute_assortativity_coefficient`); integer codes of a category need `kind => 'categorical'`. `mixing_matrix(g, attribute => ... | values => ..., direction => 'out' | 'both')`: one `(source_value, target_value, edges, share)` row per pair of values an edge joins; with `'both'` an edge inside one value counts twice in `edges`, as in NetworkX. Both leave out edges with an end that has no value and say how many in a notice. `rich_club(g)`: one `(degree, nodes, edges, rich_club)` row per degree, over the nodes with more neighbours than that; undirected, not normalized.
- Directed patterns (from 0.17), all over the simple directed graph (parallel rows one edge, self-loops none): `reciprocity(g)` is one row, the share of edges whose reverse exists (`nx.overall_reciprocity`; NULL with no edge); `node_reciprocity(g)` that share per node (`nx.reciprocity(G, nodes)`; NULL with no edge); `directed_triangles(g)` per node `cycles` (3-cycles) and `feed_forward` (transitive triangles), a triangle being three edges, so a pair linked both ways makes two of each it closes; `sum / 3` is the graph's total. `dyad_census(g)`: rows `(dyad, pairs)` for `'mutual'`, `'asymmetric'`, `'null'`. `triad_census(g)`: 16 rows `(triad, triads)` by MAN name (`'003'` ... `'300'`, `nx.triadic_census`); `'003'` is NULL past an Int64 (about 3.8M nodes). `triangle_count` and `transitivity` ignore direction.
- Hierarchy (from 0.17), for directed graphs with cycles or without: `trophic_level(g, weight =>, max_iter => 1000, tol => 1e-12)` is per node 1 with no incoming edge, else 1 + the weighted mean level of the nodes pointing at it (`nx.trophic_levels`), so edges must run from the base up. It is NULL, with a notice, on a cycle nothing enters and on every node after one, where NetworkX raises: `exclude =>` that cycle. `reaching_centrality(g, direction => 'out' | 'in', sample =>)` is per node the share of the other nodes it reaches at any distance (`nx.local_reaching_centrality`, unweighted). One row each: `flow_hierarchy(g, weight =>)`, the share of the edges on no cycle (1: a DAG; `nx.flow_hierarchy`), `trophic_incoherence(g, weight =>)`, the spread of levels an edge climbs (0: clean layers; NULL if a node has no level; `nx.trophic_incoherence_parameter`), and `global_reaching_centrality(g)` (1: a star pointing out). The reaching ones are exact unless the graph is huge with few cycles, then an estimate with a notice; `sample => 1.0` is always exact.
- Hubs, neighbours and efficiency (from 0.16): `hits(g, weight =>, max_iter => 100, tol => 1e-8)` returns per node `hub` and `authority` (`nx.hits`; edges read as stored, each column sums to 1, a notice when not converged). `avg_neighbor_degree(g, weight =>, direction =>)` is the mean degree of a node's neighbours (`nx.average_neighbor_degree`, source and target both `direction`; weighted, Barrat's). `clustering_coefficient(g, weight =>)` is the weighted (Onnela, `nx.clustering(U, weight=)`) form. `efficiency(g, direction =>, sample =>)` is one row, global efficiency (`nx.global_efficiency`): defined on a graph in pieces, so compare it with and without `exclude =>`.
- Eccentricity and personalized PageRank (from 0.17): `eccentricity(g, direction =>)` is per node the most edges on a shortest path to any node it reaches (UInt32; `nx.eccentricity` on a connected graph, igraph's elsewhere: a node that reaches nothing has 0); `max` is the diameter, `min` the radius. `personalized_pagerank(g, seeds =>, damping => 0.85, max_iter => 100, tol => 1e-6, weight =>, direction =>, per_seed => false)` is a traversal: `seeds` takes an id, a list or a query (of two columns, `(SELECT id, weight FROM ...)`, to weigh the seeds: a repeated seed's weights add up), and it returns one `(id, personalized_pagerank)` row per node, summing to 1, the random jumps landing only on the seeds (`nx.pagerank(G, personalization={s: 1 for s in seeds})`). Use it for "which nodes are nearest these ones", counting every route. For a ranking from each seed on its own (from 0.18), `per_seed => true` gives `(seed, id, personalized_pagerank)` rows, one per seed and node (seeds times nodes: keep the seeds few), instead of a call per seed. A fixed number of rounds is `max_iter => 10, tol => 0` (from 0.18 without a notice), here and in `pagerank`, `hits`, `eigenvector` and `katz`.
- Node similarity and link prediction (from 0.17): `node_similarity(g, metric => 'jaccard', top_k =>, min_similarity =>, seeds =>, degree_cutoff =>, weight =>, direction =>)` is a traversal: per node, the others it shares neighbours with, one `(id, other, similarity, shared)` row per pair, most similar first. `metric` is `'jaccard'`, `'overlap'`, `'cosine'` (these three take `weight`), `'common_neighbors'`, `'adamic_adar'`, `'resource_allocation'` or `'preferential_attachment'`. It needs `top_k`, a `min_similarity` above 0, `seeds` or `pairs`, or it is an error. `pairs => (SELECT a, b FROM ...)` scores given pairs instead, one row each, zeros included (`nx.jaccard_coefficient(U, pairs)` and the like). The default `direction => 'out'` compares what nodes point to (packages with the same dependencies); NetworkX's undirected scores are `direction => 'both'`. Each pair is a row from both ends: `WHERE id < other` for once. `degree_cutoff => 1000` skips pairs that share only neighbours more than 1000 nodes have, for speed on hubs.
- Node embeddings (from 0.17): `fastrp(g, dimensions => 128, iteration_weights => [0.0, 1.0, 1.0], normalization_strength => 0.0, weight =>, direction => 'both', seed =>)` returns `(id, embedding)`, a fixed-length list of floats per node (FastRP, `gds.fastRP`; one iteration per weight). Compare with `1 - cosine_distance(a.embedding, b.embedding)`, only within one call. Run it once into a file (`COPY (SELECT * FROM fastrp(g, seed => 1)) TO 'e.parquet'`; without a `.ursa` file, `CREATE TABLE e AS SELECT ...` works too), then join `'e.parquet'` to itself with one side filtered to a node; all pairs is quadratic. A node with no neighbour gets zeros, whose cosine is not a number: filter it out.
- One run per value of an edge column (from 0.16): every algorithm, statistic and `algorithms()` takes `partition => <expr over the edge table>`, e.g. `SELECT ym, id, pagerank FROM pagerank(routes, weight => passengers, partition => ym)`. The call runs once per distinct non-NULL value, over that value's edges and the nodes at their ends only, and the value is the first column (named after the column, or `partition` for an expression), in value order. Use it instead of a view and a graph per month. Not for traversals or inside LATERAL yet.
- `edge_betweenness(g, sample =>, sample_size =>, weight =>, seed =>, direction =>)` (from 0.16): Brandes betweenness per edge, unnormalized, one `(src, dst, edge, edge_betweenness)` row per edge ordered by `edge`, not per node. Every row is its own edge, so parallel rows share a pair; a self-loop scores 0. With `direction => 'both'`, one row per pair of nodes joined either way, named by its first row (as `bridges`). It does not go inside `algorithms()`.
- Centrality options (from 0.17): `normalized => true` on `degree` (degree centrality, a DOUBLE), `betweenness` and `edge_betweenness` divides as NetworkX does, for comparing graphs; `betweenness(g, endpoints => true)` counts a path's ends. `betweenness_subset(g, source => <ids>, target => <ids>, weight =>, direction =>)` counts only shortest paths from one set to the other (one search per source; `nx.betweenness_centrality_subset`; with `'both'` a pair counts one half), one `(id, betweenness_subset)` row per node: use it for "what lies between these and those". `edge_betweenness_subset(...)` is the same per edge, `(src, dst, edge, edge_betweenness_subset)`. `group_betweenness(g, nodes => <ids>, weight =>, direction =>, normalized =>)` is one row, the pairs whose shortest paths run through any node of the set. The three are traversals, not for `algorithms()`.
- Closeness on a large graph (from 0.17): exact `closeness` searches from every node, hours on millions. `closeness(g, sample => 0.001, seed => 1)` estimates every score from that fraction of the nodes (above 0, at most 1), and `sample_size => 1000` (from 0.18) from that many nodes; give one or the other. Both are also on `betweenness`, `edge_betweenness` and (from 0.18) `harmonic`, whose estimate is right on average for every node. `closeness` takes them with `weight`, `direction` and `wf_improved` as usual. A notice states the error at 95% confidence; it depends on how many nodes are sampled, not on the fraction. A node that reaches none of them scores 0. Close scores can swap places.
- Only the most central nodes (from 0.18): `closeness_top_k(g, k => 10, weight =>, direction =>, wf_improved =>)` returns `(rank, id, closeness)` and `harmonic_top_k(g, k => 10, weight =>, direction =>)` `(rank, id, harmonic)`: exactly the rows of `closeness(g, ...) ORDER BY closeness DESC LIMIT k` (same scores, ties by node order), without scoring every node. Use them in place of that query on a large graph. They are slow only where most nodes score about the same (a grid, a road network).
- LDBC Graphalytics' definitions (from 0.18): `label_propagation(g, synchronous => true, max_iter => 10)` is its CDLP: every round all nodes take the label most neighbours held the round before, the smallest of several tied, a neighbour joined both ways voting twice. The column then holds node ids, in their type, not a UInt32. Pass the benchmark's `max_iter`: labels can swap for ever (a notice says when they were still changing). No `labels` with it; `seed` changes nothing. `clustering_coefficient(g, mode => 'graphalytics')` is its LCC on a directed graph, and `mode => 'fagiolo'` is `nx.clustering` of a `DiGraph`; the default, `'undirected'`, drops directions. The two directed modes take no `weight`, and give half on an undirected graph stored once per edge: use the default there.
- Brokerage roles (from 0.18): `brokerage_roles(g, groups => (SELECT id, team FROM ...))` counts per node `b` the chains `a -> b -> c` with no edge `a -> c`, by the groups of the three (Gould and Fernandez): `(id, coordinator, itinerant, gatekeeper, representative, liaison, total)`. Coordinator: all one group; itinerant: `a` and `c` share one, not `b`'s; gatekeeper: `b` with `c`; representative: `b` with `a`; liaison: three groups. Directed, unweighted, parallel rows one edge, self-loops ignored. A node with no group has NULL counts and is in no chain (with a notice). A traversal, not for `algorithms()`. `expected => true` adds ten Float64 columns after `total`: `<role>_expected`, the mean count if the other nodes' groups were shuffled (graph, group sizes and the node's own group fixed), and `<role>_z`, the standard deviations above it (NULL where the count cannot vary); the ratio is `gatekeeper / gatekeeper_expected`. Not the same numbers as R's `sna::brokerage`, which compares with a random graph of the same density.
- `spanning_tree(g, weight =>, objective => 'min' | 'max')` (from 0.17): the minimum (or maximum) spanning tree, one `(src, dst, edge, weight)` row per edge chosen, ordered by `edge` (named as `bridges` names it). Reads edges as undirected; a tree per component, so nodes less components rows. Ties go to the first row in the edge table; without a weight every edge weighs 1. Use `'min'` for the cheapest links that keep everything connected (the weight a cost), `'max'` for a dense network's backbone (the weight a strength). `nx.minimum_spanning_edges` / `nx.maximum_spanning_edges`. It does not go inside `algorithms()`.
- What-if, without a second graph (from 0.16): every algorithm, statistic and `algorithms()` takes `exclude => <node ids>` (a query of one column, a list or one id, as `seeds`) and `exclude_edges => (SELECT src, dst FROM ...)` (each edge's source and destination ids). An excluded node leaves the graph with its edges, as NetworkX's `remove_nodes_from`: no row for it, and it counts toward nothing (PageRank, closeness, statistics count only the nodes left). An excluded edge is a stored row `src -> dst`, as `remove_edges_from`; give both directions to close a route stored both ways. Every other node stays. `connected_components(flights, exclude => (SELECT id FROM airports WHERE code = 'DEN'))`. Component labels match the run without the exclusion. Traversals take both too (no step onto an excluded node; an excluded seed, source or target gives no rows). To sweep, closing each node of a list in turn, use a `LATERAL` join: `SELECT h.code, count(DISTINCT c.connected_components) FROM hubs h, LATERAL connected_components(flights, exclude => h.id) c GROUP BY h.code` runs one call per row (also `LEFT JOIN LATERAL ... ON TRUE`, and a LATERAL subquery around a call). `LATERAL GRAPH_TABLE` is still refused.
- `direction` is `'out'` (the default), `'in'` or `'both'`, in any case. For an undirected edge list stored once per edge, use `'both'` (`'undirected'` is refused). The default is `'out'` for every function that takes a direction but `fastrp`, the statistics included: on karate, `diameter`, `avg_path_length` and `density` without a direction give 3, 1.27 and 0.0695, and with `'both'` 5, 2.41 and 0.139. A call that leaves its direction out, on a graph with no edge stored both ways, prints a notice on stderr (`ursa: diameter() followed out-edges, the default direction, ...`): when you see it and the edges are undirected, rerun with `direction => 'both'`. Pass `'out'` to keep the directed answer without the notice. `triangle_count`, `clustering_coefficient` (but for its `mode`), `transitivity`, `louvain`, `label_propagation`, `articulation_points`, `bridges`, `spanning_tree`, `core_number` and `robustness` take no direction: they read the graph as undirected. `connected_components` takes `mode => 'weak'` or `'strong'` instead.
- Stochastic algorithms take `seed => n` (`random_walk` takes `random_seed => n`). Set it to get the same result twice.
- Named arguments are written `name => value`; `name = value` and `name := value` work too.
- Join results to node attributes on `id`: `FROM karate.nodes JOIN degree(karate) USING (id)`.
- For a top-k with attributes, take the top k first, then join: `WITH top AS (SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 5) SELECT ... FROM top JOIN g.nodes USING (id) ORDER BY pagerank DESC`. The `ORDER BY ... LIMIT` is not moved below a join, so joining first carries every node's attributes through the sort: on a large graph, about twice the memory. This holds when the join keeps every row, as a join to the graph's node table does; a join that filters (a `WHERE` on an attribute, a `GRAPH_TABLE`) must come before the `LIMIT`.

## Several algorithms: algorithms()

To get several per-node results, use one `algorithms()` call, not a chain of joins. Each argument is a call without the graph. Name a column with `name =>`:

```sql
WITH top AS (
    SELECT * FROM algorithms(karate,
                             degree(direction => 'both'),
                             triangles => triangle_count(),
                             community => louvain(seed => 1))
    ORDER BY degree DESC
    LIMIT 3
)
SELECT id, club, degree, triangles, community
FROM top JOIN karate.nodes USING (id)
ORDER BY degree DESC;
```

```text
┌───────┬─────────┬────────┬───────────┬───────────┐
│  id   │  club   │ degree │ triangles │ community │
│ Int64 │  Utf8   │ UInt32 │  UInt64   │  UInt32   │
├───────┼─────────┼────────┼───────────┼───────────┤
│    33 │ Officer │     17 │        15 │         2 │
│     0 │ Mr. Hi  │     16 │        18 │         0 │
│    32 │ Officer │     12 │        13 │         2 │
└───────┴─────────┴────────┴───────────┴───────────┘
```

## Weights

`weight =>` takes a column of the edge table or any expression over its columns. Weights must be non-negative and not null.

```sql
CREATE VIEW lesmis_edges AS SELECT * FROM 'lesmis_edges.csv';
CREATE PROPERTY GRAPH lesmis
  EDGE TABLES (lesmis_edges SOURCE KEY (src) DESTINATION KEY (dst));

SELECT id, louvain AS community
FROM louvain(lesmis, weight => log10(1 + weight), seed => 7)
WHERE id IN ('Valjean', 'Javert', 'Cosette')
ORDER BY id;
```

```text
┌─────────┬───────────┐
│   id    │ community │
│  Utf8   │  UInt32   │
├─────────┼───────────┤
│ Cosette │         4 │
│ Javert  │         1 │
│ Valjean │         1 │
└─────────┴───────────┘
```

A weight is a strength for `pagerank`, `strength`, `eigenvector`, `katz`, `louvain`, `label_propagation`, `constraint`, `effective_size`, `algebraic_connectivity`, `fiedler`, `trophic_level` and `trophic_incoherence` (heavier is a stronger tie), and a distance for `betweenness`, `edge_betweenness` (and their `_subset` forms), `group_betweenness`, `closeness`, `harmonic` (and their `_top_k` forms), `shortest_path` and `distances` (heavier is longer). For counts such as co-appearances, pass `weight => 1.0 / weight` to the distance ones. Write `1.0 /`, not `1 /`: on an integer column, `1 / weight` is integer division and is 0 for every weight above 1.

For places, weight by distance: `haversine(lat1, lon1, lat2, lon2)` is the great-circle distance in kilometres (degrees in, latitude first; a sphere of radius 6371.0088 km; NULL in gives NULL; a latitude beyond ±90 is an error). Join the node coordinates onto the edges in a view, as in `CREATE VIEW routes AS SELECT e.*, haversine(a.lat, a.lon, b.lat, b.lon) AS km FROM edges e JOIN airports a ON a.id = e.src JOIN airports b ON b.id = e.dst`, then pass `weight => km`. DuckDB's `ST_Distance_Sphere` is the same distance in metres.

## Neighbour aggregation: neighbors_agg()

`neighbors_agg` aggregates a value of each node over its neighbours, and returns one row per node: `id` and `neighbors_agg` (a `DOUBLE`; an unsigned integer for `count` and `n_unique`; the values' own type for `min` and `max` of strings, dates and times). There are two ways to give the values:

- `values =>` takes a query of two columns, node ids then values.
- `attribute =>` takes an expression over the graph's node table.

```sql
SELECT id, round(neighbors_agg, 2) AS friends_degree
FROM neighbors_agg(karate,
                   values => (SELECT id, degree FROM degree(karate, direction => 'both')),
                   agg => 'mean', direction => 'both')
ORDER BY friends_degree DESC, id
LIMIT 3;
```

```text
┌───────┬────────────────┐
│  id   │ friends_degree │
│ Int64 │    Float64     │
├───────┼────────────────┤
│    11 │           16.0 │
│    14 │           14.5 │
│    15 │           14.5 │
└───────┴────────────────┘
```

```sql
SELECT club, count(*) AS members
FROM karate.nodes
JOIN neighbors_agg(karate, attribute => club, agg => 'n_unique', direction => 'both') USING (id)
WHERE neighbors_agg = 2
GROUP BY club
ORDER BY club;
```

```text
┌─────────┬─────────┐
│  club   │ members │
│  Utf8   │  Int64  │
├─────────┼─────────┤
│ Mr. Hi  │       6 │
│ Officer │       7 │
└─────────┴─────────┘
```

- `agg`: `'mean'` (the default), `'sum'`, `'min'`, `'max'`, `'count'` or `'n_unique'`. Strings, dates and times take `'count'`, `'n_unique'`, `'min'` and `'max'`.
- `direction`: `'out'` (the default), `'in'` or `'both'`. With `'both'`, a neighbour joined by edges both ways counts twice.
- What is skipped: a NULL value, a row whose id is not in the graph, and a node with no row.
- A node with no neighbour values gets NULL for mean, min and max, and 0 for sum, count and n_unique.
- Each node can have only one row in the values; a second row is an error.
- `neighbors_agg` can't go inside `algorithms()`. Call it on its own and join on `id`.

## Traversals

Traversals return rows of their own (nodes reached, path edges or walk steps), not one row per node of the graph. A node-id argument takes a list literal (`[0, 1]`, `['Valjean']`), one id, or a subquery of one column:

```sql
SELECT * FROM shortest_path(karate, source => 0, target => 33, direction => 'both');
```

```text
┌───────┬───────┬───────┬─────────┐
│  src  │  dst  │ step  │  cost   │
│ Int64 │ Int64 │ Int64 │ Float64 │
├───────┼───────┼───────┼─────────┤
│     0 │     8 │     0 │     1.0 │
│     8 │    33 │     1 │     2.0 │
└───────┴───────┴───────┴─────────┘
```

```sql
SELECT count(*) AS reached
FROM hop(karate,
         seeds => (SELECT id FROM karate.nodes WHERE club = 'Officer'),
         steps => 2);
```

- `hop(g, seeds =>, steps =>, direction =>, per_seed => true)`: one `(seed, id, distance)` row per seed and node reached within `steps` steps; `distance` is the fewest steps from the seed. The seed itself is not a row, and a repeated seed counts once (in `random_walk` too: `walks_per_node` sets how many walks start at each). Rows come in no particular order: add `ORDER BY` when it matters. For "what does this set reach", use `per_seed => false` (from 0.17), not a `GROUP BY id` over the per-seed rows: the seeds act as one source in one search, one row per node reached, `distance` the fewest steps from any seed and `seed` the nearest one (a tie: the first in node order). No seed is a row there, even one another seed reaches; add them at distance 0 if the question counts them.
- `shortest_path(g, source =>, target =>, weight =>, direction =>)`: one edge per row with `step` (its 0-based position) and `cost` (the cost so far). Exactly one source and one target. No path, or `source` equal to `target`, gives no rows. For the route as one row: `SELECT array_prepend(arg_min(src, step), array_agg(dst ORDER BY step)) AS stops, max(cost) AS total_cost FROM shortest_path(...)`.
- `k_shortest_paths(g, source =>, target =>, k => 3, weight =>, direction =>)` (from 0.17): the k best paths that repeat no node, one `(path, step, src, dst, cost)` row per edge, `path` the 0-based rank and the rest as `shortest_path`'s. Fewer than k when there are fewer. Equal costs: fewest edges first, then node order. Parallel rows are one step at the lighter weight. `all_shortest_paths(g, source =>, target =>, weight =>, direction =>, max_paths => 1000)`: every path tied for shortest, same rows; `count(DISTINCT path)` is how many, and at `max_paths` it stops with a notice of the total. One row per path: `SELECT path, array_prepend(arg_min(src, step), array_agg(dst ORDER BY step)) AS stops, max(cost) AS total_cost FROM k_shortest_paths(...) GROUP BY path ORDER BY path`.
- `distances(g, source =>, weight =>, direction =>, max_distance =>)`: the distance from one source to every node it reaches, one `(id, distance, hops, predecessor)` row per node, the source included at distance 0 with a NULL `predecessor`. `distance` (Float64) is the least total weight, or without `weight` the number of edges; `hops` is the edges on the path taken and `predecessor` the node before the last. `max_distance` is an inclusive cut-off (NetworkX's `cutoff`). Unreached nodes have no row, so on a disconnected graph only the source's component comes back. Rows are ordered by distance, then hops. Of several shortest paths it takes the one of fewest edges, then the predecessor first in the graph's node order. Use it, not `shortest_path`, for "how far is every node from X". `source` also takes several nodes (a list or a query, from 0.17), read as one source: each is a row at distance 0, and every other node is measured from the nearest (`nx.multi_source_dijkstra`).
- Paths in time (from 0.17), for edges with a date, timestamp, time of day or number: `temporal_reach(g, seeds =>, time => <edge column>, start =>, end =>, direction =>)` returns the nodes reached by paths whose times never decrease (equal times can follow each other), one `(id, arrival, hops, predecessor)` row per node: `arrival` the earliest, of the column's type; a seed is a row at `start` or NULL. Use it, not `distances` or `hop`, for "where could this money, message or infection have got to". `earliest_arrival(g, source =>, target =>, time => <col>` or `departs => <col>, arrives => <col>, min_transfer => INTERVAL '10 minutes', start =>, end =>, direction =>)` returns that path to one node, one `(src, dst, edge, step, departure, arrival)` row per edge. `start` and `end` are inclusive: a constant (`DATE '...'`, `TIMESTAMP '...'`, a number) or, from 0.18, a query of one value, `start => (SELECT median(t) FROM edges)` (`median` takes numbers only; for dates `(SELECT t FROM edges ORDER BY t LIMIT 1 OFFSET 500)`), or in a `LATERAL` join a column of the row, `start => s.t`; so is `min_transfer`. `now()` is refused. NULL and text times are errors: filter or `CAST` in the graph's view. No limit on waiting.
- `random_walk(g, seeds =>, steps =>, walks_per_node =>, random_seed =>)`: one `(walk_id, step, id, start)` row per step, step 0 the seed and `start` (from 0.18) the seed the walk began at; a walk ends early at a node with no edge to follow. From 0.17 also `weight =>` (steps in proportion to it), `direction =>`, `restart =>` (probability in [0, 1) that a step jumps back to the seed; such a step is a row whose `id` is the seed), and `return_factor =>` / `in_out_factor =>`, node2vec's p and q (GDS's `returnFactor`, `inOutFactor`). For embeddings: `COPY (SELECT walk_id, array_agg(id ORDER BY step) AS walk FROM random_walk(...) GROUP BY walk_id) TO 'walks.parquet'`.
- `max_flow(g, source =>, target =>, capacity =>, direction =>)` (from 0.16): one row, `max_flow` (Float64), the most that can go from source to target with each edge carrying at most `capacity` (an expression over the edge columns; without it, 1 per edge, which counts the paths with no edge in common). Parallel rows add up; `direction => 'both'` lets an edge carry either way. `min_cut(...)`, same parameters: the edges that limit it, one `(src, dst, edge, capacity)` row per edge ordered by `edge`, capacities summing to `max_flow` (NetworkX's `minimum_cut`, the cut nearest the target). `max_flow_edges(...)`, same parameters: where the flow goes, one `(src, dst, edge, capacity, flow)` row per edge carrying flow, ordered by `edge`; `src -> dst` is the way the flow runs (as stored for 'out', reversed for 'in', the net way for 'both'), flows conserve at every node but source and target and those leaving source sum to `max_flow`; one maximum flow of many (deterministic, acyclic, no edge both ways), so compare totals, not single edges, with NetworkX's `maximum_flow`. Source equal to target is an error; an id from a query that is not a node gives no rows. `source` and `target` also take several nodes (a list or a query), as a super source and sink: `max_flow(fg, source => ['JFK', 'LGA', 'EWR'], target => ['SFO', 'OAK', 'SJC'], capacity => seats)`; none may be in both. `max_steps => 1` (direct edges only), `2` (also through one other node: nonstop plus one-stop capacity) or `3` (two-stop, from 0.17) limits the paths, on all three. `max_flow` and `max_flow_edges` take any `max_steps` (from 0.18): from 4 on the flow is the exact optimum of a linear program over the paths and can be a fraction even when every capacity is whole, and with 'both' `max_flow_edges` can list an edge twice, once each way. `min_cut` refuses 4 or more (a different, NP-hard problem) unless the limit is at least the number of nodes less 1, which is no limit.
- `node_connectivity(g, source =>, target =>, direction =>)` (from 0.17): one row, the fewest nodes besides source and target whose removal leaves no path between them (an integer; 0 if there is no path), and `min_node_cut(...)`, same parameters: those nodes, one `id` row each. `source` and `target` take one node or several, as `max_flow`'s. An edge straight from a source to a target is an error (no node is in between): leave it out with `exclude_edges`, or use `min_cut`.
- Dependency graphs (from 0.17), directed edges only: `topological_sort(g, direction =>)` returns `(id, position, layer)` per node, ordered by `position`; `layer` is 0 for a node no edge enters, else 1 + the largest among its predecessors (`nx.topological_generations`). With `'out'` (default) an edge's source comes before its destination; when `src` *depends on* `dst` (packages, crates, imports), pass `direction => 'in'` for build order. `longest_path(g, weight =>, direction =>)` is the critical path, `(src, dst, step, cost)` rows as `shortest_path`'s; `max(cost)` is its length. Both are an error on a graph with a cycle (a self-loop is one). `find_cycle(g, source =>)` returns one cycle as `(src, dst, edge, step)` rows, none if the graph is acyclic: `SELECT count(*) = 0 AS is_dag FROM find_cycle(g)`. `source` is optional and keeps to cycles that node reaches. To sort a graph that has cycles, leave out the edges inside a strong component: `exclude_edges => (SELECT e.src, e.dst FROM edges e JOIN connected_components(g, mode => 'strong') a ON a.id = e.src JOIN connected_components(g, mode => 'strong') b ON b.id = e.dst WHERE a.connected_components = b.connected_components)`.
- Spread (from 0.17), simulated, from `seeds` (an id, a list or a query); use `direction => 'both'` for undirected edges: `cascade(g, seeds =>, probability => 0.1, weight =>, direction =>, runs => 1000, seed =>)` is the independent cascade: one `(id, reached_share, mean_step)` row per node, the share of runs that reached it and when (0 and NULL if never). `weight =>` is a probability per edge in place of `probability` (outside 0 to 1 is an error). `cascade_size(...)`, same parameters: one `(mean_size, stddev_size, min_size, max_size)` row, seeds counted. `sir(g, seeds =>, beta =>, gamma =>, steps =>, direction =>, runs => 1000, seed =>)`: the mean epidemic curve, one `(step, susceptible, infected, recovered)` row per step from 0; `beta` is the chance to infect along an edge per step, `gamma` to recover per step. Whom to seed: `influence_maximization(g, k => 10, probability =>, weight =>, direction =>, runs =>, seed =>)`, one `(rank, id, marginal_gain, expected_spread)` row per node chosen (greedy, CELF), or the quick heuristic `voterank(g, k => 10, direction =>)`, `(rank, id)`, `nx.voterank` in order. One `seed` gives each edge the same draws in every call, so compare interventions (`exclude =>` the vaccinated) under one seed.
- A literal id that is not a node of the graph is an error (`hop(seeds =>): 99 is not a node of graph 'karate'`). Ids from a subquery that are not nodes are skipped, with a notice of how many. An empty answer because no node was given (`source => NULL`, an empty list, a query with no rows) comes with a notice too: `shortest_path(source =>): no source was given (its query returned no rows), so there is nothing to start from`. Read stderr before you conclude that there is no path.
- `induced_edges(g, nodes =>)`: the graph's edges whose two ends are both in `nodes` (a list or a query, as seeds), one `(src, dst, edge)` row per edge; `edge` is its row in the edge table. Read from the index: use it instead of `WHERE src IN (…) AND dst IN (…)` on the edge table.

## Random graphs and null models

From 0.17. Generators take no graph and return `(src, dst)` edges over nodes numbered from 0; every parameter is a named literal. Name the call as a view, with a seed, then define a graph (`CREATE TABLE ... AS` works too; in a database file from 0.19):

```sql
CREATE VIEW random_ties AS SELECT * FROM erdos_renyi(n => 34, m => 78, seed => 1);
CREATE PROPERTY GRAPH random_club EDGE TABLES (random_ties SOURCE KEY (src) DESTINATION KEY (dst));
```

- `erdos_renyi(n =>, p => | m =>, directed => false)`, `barabasi_albert(n =>, m =>)` (hubs), `watts_strogatz(n =>, k =>, p =>)` (small world), `stochastic_block_model(sizes => [100, 50], p_in =>, p_out =>)` (known communities; ids go block by block) are simple graphs, undirected unless `directed => true`: run algorithms with `direction => 'both'`. `rmat(scale =>, edge_factor => 16)` is Graph500's directed graph of `2^scale` nodes, with repeated edges and self-loops.
- All take `seed => n`; without it each planning of the statement draws another graph, so a view differs each time its database file is opened. A node with no edge is in no row: add `VERTEX TABLES` over `SELECT value AS id FROM range(0, n)` to keep it.
- `rewire(g, swaps => NULL, direction => 'out' | 'both', keep_reciprocal => false, shuffle_reciprocal => false, copies => NULL, seed =>)`: the edges of a random graph with exactly the degrees of `g`, simple, by double edge swaps (10 tried per edge by default). To ask whether a statistic is more than the degrees explain, take a view of `rewire(g, copies => 20, seed => 1)`, rows `(copy, src, dst)`, define a graph over it, and run the statistic with `partition => copy`. Copy i is the graph of `seed + i - 1`; without `copies` there is no `copy` column. `keep_reciprocal => true` (directed only) leaves pairs with an edge each way where they are and makes no other. `shuffle_reciprocal => true` (directed only) swaps such pairs with each other and the other edges with each other, so each node keeps its number of pairs: use it as the null model for a `triad_census` (which takes no `partition`: define one graph per copy, `WHERE copy = 1` and so on). These options are from 0.18: before, `UNION ALL` several seeds with a number each.

## Pattern matching: GRAPH_TABLE

Needs `ursa` 0.7 or later (check `ursa --version`); 0.6.0 has no `GRAPH_TABLE`.

SQL/PGQ's `GRAPH_TABLE` finds node-and-edge patterns and returns a table. Write it as you would for any SQL/PGQ engine (DuckPGQ queries run as written). Member 0's friends, by club:

```sql
SELECT b.club, count(*) AS ties
FROM GRAPH_TABLE (karate
  MATCH (a WHERE a.id = 0)-[e]-(b)
  COLUMNS (b.club AS club)
) b
GROUP BY b.club
ORDER BY b.club;
```

```text
┌─────────┬───────┐
│  club   │ ties  │
│  Utf8   │ Int64 │
├─────────┼───────┤
│ Mr. Hi  │    15 │
│ Officer │     1 │
└─────────┴───────┘
```

- Nodes are `(var:label WHERE …)`, edges `-[var:label WHERE …]->`, `<-[…]-`, or `-[…]-` (either way, as is `<-[…]->`; each mutual tie is two matches). `->`, `<-`, `-`, `<->` with no variable. No `~` edges: every edge is directed.
- `COLUMNS (…)` lists what to return. Left out, or `COLUMNS (*)`, it is every property of each named node and edge (`a.*, e.*, b.*`). Properties are the element table's columns (or its `PROPERTIES`).
- Predicates: `SAME(a, b)`, `ALL_DIFFERENT(a, b, c)`, `x IS [NOT] LABELED l`, `a IS [NOT] SOURCE OF e`, `a IS [NOT] DESTINATION OF e`. `element_id(a)` is a node's key, and `element_id(e)` an edge's row in its table, from 0 (for an edge of a plain pattern from 0.19; before, only with a path variable). `MATCHNUM()` numbers the matches from 1; it is a column of its own, as `COLUMNS (MATCHNUM() AS n, a.id)` (from 0.19).
- Several paths share variables: `MATCH (a)-[]->(b)-[]->(c), (a)-[]->(c)`.
- Labels pick the tables in a graph of several tables: `(a:person)`, `(a:person|school)` (either), `(a:%)` (any). A label may be on several tables. Without a label, a variable is any table of its kind that its edges' `REFERENCES` allow. A variable over several tables runs the pattern once per combination of tables, combined with `UNION ALL` (at most 64 combinations; label more to cut them). `a.x` is NULL in rows of tables without `x` (an error if no table has it, or if the tables' types for it clash); `a.*` is only what all its tables share. `element_id(a)` and `a IS LABELED school` work on any of them. A quantified edge over several edge tables, `-[:has_type|subclass_of]->+` or `-[e]->{1,3}` without a label, is searched over them together (from 0.19), and nodes of different vertex tables with equal keys stay apart; of its path only `path_length(p)` and the two end nodes are read so far (no `vertices(p)`, `edges(p)`, edge properties or condition in the edge).
- Quantifiers go after the edge: `-[e]->{1,3}`, `->*`, `-[e]-+`, `?`, `{2,}`. Name the path and pick paths per pair of end nodes: `MATCH p = ANY SHORTEST (a WHERE a.id = 16)-[e]-*(b)` (also `ALL SHORTEST`, `SHORTEST k`; modes `TRAIL`, `SIMPLE`, `ACYCLIC`; or after a one-path pattern, `KEEP ANY SHORTEST`). In `COLUMNS`: `path_length(p)`, `vertices(p)` (node keys), `edges(p)` (edge rows from 0), `element_id(p)`. `p` alone is not a column.
- Ties between equally short paths go to the path whose edges come first in the edge table. Without a selector, an unbounded quantifier needs `TRAIL`, `SIMPLE` or `ACYCLIC`.
- For speed on a large graph, bind a node by its key: `(a WHERE a.id = 7)`, `a.id IN (1, 2)` or `a.id IN (SELECT …)`. Its path's edges are then followed on the graph index (as `hop` does) instead of joined to the whole edge table, and a search to a bound last node (`(b WHERE b.id = 9)`) stops there, as `shortest_path` does. Read only the keys of nodes you do not need properties of; reading an edge's columns (`e.since`) makes that edge a join. `EXPLAIN` shows `PathSearchExec` for each edge followed on the index, or one `PatternExpandExec` for a whole chain of them.
- Put conditions on the first node of a quantified edge: the search starts from the nodes they keep.
- The cheapest path (from 0.20): `MATCH p = ANY CHEAPEST (a WHERE a.id = 1)-[e COST e.weight]->*(b) COLUMNS (b.id, vertices(p), path_cost(p) AS cost)` keeps one path of the least total cost per pair of end nodes. The cost is a number read of the edge, above 0; the edge repeats with `*`, `+` or up to a number of edges (`->{1,3}`, the cheapest path of at most three edges), and can be of several edge tables (`-[e:road|rail COST e.minutes]->*`). `path_cost(p)` is the total. `ANY SHORTEST` counts edges instead.
- A condition in a quantified or searched edge must hold for every edge of the path (from 0.17): `-[e WHERE e.amount > 100]->{2,6}`, `ANY SHORTEST (a)-[r WHERE r.carrier = 'UA']->+(b)`. It reads only the edge's own columns, one edge at a time: no `PREV(e)`, no node's column, no subquery (filter the edges in a view and define a graph over it), no aggregate. NULL does not hold.
- A subquery in the pattern, `a.id IN (SELECT id FROM params)`, may read any table or view of the session (from 0.17; before, only those the statement also names outside the `GRAPH_TABLE`). For a file, create a view over it first.
- A path variable also goes on several single edges, from 0.19: `MATCH p = (a)-[e]->(b)-[f]->(c) COLUMNS (vertices(p), edges(p), path_length(p))`. `edges(p)` lists each edge's row in its own table; `element_id(p)` is refused there.
- A selector or a path variable also goes on a path of several edges with quantified ones, from 0.19: `MATCH p = ANY SHORTEST (a)-[k:knows]->*(b)-[s:studies_at]->(c)` keeps one shortest whole path per `a` and `c` (not per `b`; for that write two paths, `ANY SHORTEST (a)-[k]->*(b), (b)-[s]->(c)`). `KEEP ANY SHORTEST` after several paths is the selector before each.
- `LATERAL GRAPH_TABLE (…)` may read the tables before it, in conditions and `COLUMNS` (from 0.19): `FROM params, LATERAL GRAPH_TABLE (g MATCH (a WHERE a.id = params.person)-[e]->(b) COLUMNS (b.id)) t`. The pattern is matched once per distinct row, so use it for parameters and small tables; `LEFT JOIN LATERAL GRAPH_TABLE (…) ON true` keeps rows without a match. Without `LATERAL` the outside name is refused.
- An aggregate over a path's edges (from 0.19): in `COLUMNS`, an aggregate that reads a quantified edge is over the edges of each path, `MATCH (a)-[e]->{1,3}(b) COLUMNS (b.id, sum(e.amount) AS cost, count(e.amount) AS n)`. Any aggregate function, in an expression too; it reads only that edge's properties. A path of no edges gives `count` 0 and NULL otherwise.
- One row per vertex or step of a path (from 0.19): `MATCH p = ANY SHORTEST (a)-[e]->*(b) ONE ROW PER STEP (x, s, y) COLUMNS (element_number(s) AS place, x.id, s.amount, y.id)` gives a row per edge of each path, with the vertex before and after it; `ONE ROW PER VERTEX (x)` a row per vertex. `COLUMNS` still reads the pattern's variables (`a.id`, `path_length(p)`, `MATCHNUM()`). `element_number(x)` is the place in the path (vertices 1, 3, 5; edges 2, 4). A path of no edges has one step with a NULL edge and second vertex. With several paths in the `MATCH`, name one: `IN (p)`. The path's vertices (and edges, for steps) must be rows of one table.
- A path mode goes on a path of several edges too, `p = TRAIL (a)-[e]->*(b)-[f]->(c)`, without a selector. Not yet: a mode and a selector together on a path of several edges; a selector on one beside other paths; a condition after the pattern on a node inside one (write it in the node); conditions that compare neighbouring edges of a path; aggregates over the matches in `COLUMNS` (aggregate outside the `GRAPH_TABLE`); label expressions with `&` or `!`. Cypher's `{name: 'x'}` and `*1..3` are not SQL/PGQ: write `WHERE a.name = 'x'` and `-[e]->{1,3}`.

## Coming from SQL/PGQ or DuckPGQ

Write the standard form first; Ursa's additions are extensions, and a query that uses one runs on Ursa only.

- **Standard (SQL/PGQ):** `CREATE PROPERTY GRAPH g VERTEX TABLES (person LABEL Person) EDGE TABLES (knows SOURCE KEY (src) REFERENCES person (id) DESTINATION KEY (dst) REFERENCES person (id) LABEL Knows)`, and `SELECT * FROM GRAPH_TABLE (g MATCH (a:Person)-[k:Knows]->(b) COLUMNS (a.id, b.id))`. A statement never starts with `MATCH`, and there is no `RETURN`: that is Cypher, and Ursa refuses it with the `GRAPH_TABLE` form.
- **DuckPGQ's algorithm calls (no standard covers algorithms):** a table function with the graph, a vertex table and an edge table, by position, bare or as strings as DuckPGQ's docs write them: `pagerank(pg, Student, know)` or `pagerank('pg', 'Person', 'Knows')`. DuckPGQ's names run too, with DuckPGQ's columns: `weakly_connected_component(pg, Student, know)` and `strongly_connected_component(pg, Student, know)` return `id, componentid` (they are `connected_components(mode => 'weak')` and `mode => 'strong'`), and `local_clustering_coefficient(pg, Student, know)` returns `id, local_clustering_coefficient`. DuckPGQ's setup lines, `INSTALL duckpgq`, `LOAD duckpgq` and `SET active_grammar_extensions = ['duckpgq']`, run and do nothing: SQL/PGQ is built in. Unquoted names fold to lower case, so write `componentId` without quotes. Values are NetworkX's: DuckPGQ's PageRank scores differ (they sum to 0.94 on its test graph), the order of nodes does not.
- **Ursa's extensions:** named parameters (`damping => 0.9`), the implied pair on a graph of one edge table (`pagerank(g)`), `g.nodes` and `g.edges`, `algorithms()`, `direction =>`, `hop`, `shortest_path`, `distances`, `random_walk`, `induced_edges`, `max_flow`, `max_flow_edges`, `min_cut`, `neighbors_agg`, the statistics and layouts, and graphs without vertex tables.
- **Not in Ursa:** DuckPGQ's scalar path functions (`iterativelength`, `shortestpath`, `reachability`, `cheapest_path_length`); match a path with `GRAPH_TABLE … ANY SHORTEST`, or call `shortest_path()`. DuckPGQ's `dijkstra()`; call `distances(g, source => …, weight => w)`.

## The .ursa database file

`ursa club.ursa` creates or opens a database. It keeps views, external tables and graphs, and the graph indexes Ursa builds. Rerunning a query in a new process loads the stored index instead of rebuilding it, and a changed source file is noticed and rebuilt.

- Define each view and graph once per database, not before every query. Check `SHOW GRAPHS` first; use `CREATE OR REPLACE` to redefine.
- From 0.19, `CREATE TABLE t AS SELECT ...` stores the query's rows once, as Parquet under `club.ursa.d/tables/`: use it to import a CSV a graph reads on every query. `CREATE OR REPLACE TABLE` and `DROP TABLE` replace and remove the rows. They do not change otherwise: `CREATE TABLE` without `AS`, `INSERT`, `UPDATE` and `DELETE` are refused. Before 0.19, write results with `COPY (SELECT ...) TO 'out.parquet'` and define a view over the file.
- Relative paths are stored relative to the database's directory.
- One writer at a time. Use `--readonly` to read a database another process has open. A read-only process stores no indexes, so run a big graph's first query without it.
- Stored indexes are capped by `ursa.index_storage_limit`: by default 25% of the free space on the database's disk, rounded down to a multiple of 4GiB, at least 4GiB and at most 64GiB; `SHOW ursa.index_storage_limit` says the limit in effect, and `SHOW ursa.index_storage_limit VERBOSE` says why. `SET` lasts for the session, as in DuckDB, and is never stored in the database: pass it with `-init settings.sql` (or `~/.ursarc` for the shell) in every process that should obey it. Lowering it never removes stored indexes; it only stops new ones being stored.
- Within one process, the results of recent algorithm calls are kept in memory: the same call over the same graph again (same function and arguments) is not computed again, so repeat `pagerank(g)` in a later query rather than saving it to a table. At most `ursa.result_cache_limit` (default 512MiB) for the session; `SET ursa.result_cache = false` turns it off, and `describe(g)`'s `result_cache_bytes` says what is held. Not kept: `degree`, `strength`, `density`, functions with a row per edge, `fastrp`, traversals, and calls with `exclude`, node values or labels.
- A database always opens. A view, table or graph whose definition fails when it opens (a data file moved or deleted) is unavailable: one notice says why, and using it fails with that message; everything else works. `SHOW TABLES` still lists it, and `SHOW GRAPHS` lists a graph with `status` `unavailable` and the `reason`; `ok` means usable. Repair it with `DROP VIEW v` or `CREATE OR REPLACE VIEW v AS ...`, or restore the file and open the database again; its statement stays in the catalog until then.
- Notices go to stderr, never stdout, as lines starting `ursa: `: a slow index build, an index not stored or evicted, a PageRank that did not converge, a diameter that is a lower bound. A `not stored` notice says the next process builds it again, and how to keep it. `--quiet` or `SET ursa.notices = 'off'` silences them; `'all'` reports every build and load, and where a point query (`hop`, `shortest_path`, …) spent its time.

## Common mistakes

Each of these fails with the message shown. Fix the query as the message says. An error about the query says where it is: the line and column after `-->` (`<command>` for `-c`, the file for `-f`), the line itself, and `^` under the part to fix, then any hint after `=`. With `--format json`, the error is JSON on stderr instead, with that place as `span` fields (`line`, `column`, `start`, `end`, …).

**Positional parameters.** Every argument after the graph is named:

```sql
SELECT * FROM pagerank(karate, 0.9);
```

```text
Error: pagerank() takes its parameters by name, as name => value; got 0.9. Write pagerank(<graph>, damping => 0.85, max_iter => 100, tol => 1e-6, weight => NULL, direction => 'out')
 --> <command>:1:32
  |
1 | SELECT * FROM pagerank(karate, 0.9);
  |                                ^^^
```

**A chain of `JOIN … USING (id)`.** DataFusion cannot resolve `id` after the second `USING`. Use one `algorithms()` call instead:

```sql
SELECT id, club, degree, pagerank
FROM karate.nodes
JOIN degree(karate) USING (id)
JOIN pagerank(karate) USING (id);
```

```text
Error: Ambiguous reference to unqualified field id
```

Write `JOIN algorithms(karate, degree(), pagerank()) USING (id)` instead.

**Layouts.** `layout_fa2` (ForceAtlas2, coarse to fine; `multilevel => false` for flat) and `layout_fr` return one row per node, `id`, `x` and `y`, deterministic on any thread count. In `algorithms`, name them: `pos => layout_fa2()` gives `pos_x` and `pos_y`. They take no `weight`. `layout_circle` and `layout_random` are not in SQL; the error lists what is:

```sql
SELECT * FROM layout_circle(karate);
```

```text
Error: there is no graph function 'layout_circle'. The graph functions are: degree, pagerank, connected_components, triangle_count, clustering_coefficient, betweenness, closeness, harmonic, label_propagation, louvain, leiden, articulation_points, bridges, biconnected_components, edge_betweenness, spanning_tree, core_number, edge_support, truss_number, local_bridges, strength, eigenvector, katz, fiedler, robustness, hits, avg_neighbor_degree, eccentricity, node_reciprocity, directed_triangles, trophic_level, reaching_centrality, constraint, effective_size, local_efficiency, coloring, independent_set, fastrp, layout_fa2, layout_fr, neighbors_agg, density, avg_path_length, diameter, transitivity, assortativity, algebraic_connectivity, efficiency, reciprocity, trophic_incoherence, flow_hierarchy, global_reaching_centrality, describe, hop, shortest_path, distances, random_walk, induced_edges, max_flow, max_flow_edges, min_cut, node_connectivity, min_node_cut, global_min_cut, personalized_pagerank, topological_sort, find_cycle, longest_path, node_similarity, k_shortest_paths, all_shortest_paths, bipartite_projection, bipartite_sets, max_matching, modularity, community_stats, mixing_matrix, rich_club, dyad_census, triad_census, betweenness_subset, edge_betweenness_subset, group_betweenness, maximal_cliques, rewire, temporal_reach, earliest_arrival, cascade, cascade_size, sir, influence_maximization, voterank, closeness_top_k, harmonic_top_k, brokerage_roles, algorithms
 --> <command>:1:15
  |
1 | SELECT * FROM layout_circle(karate);
  |               ^^^^^^^^^^^^^
```

**`log` is base 10.** In DataFusion, as in PostgreSQL and DuckDB, `log(x)` is the base-10 logarithm, not the natural one as in Python. Write `ln(x)` for the natural log, and `log10(x)` when you mean base 10, so the reader does not have to know:

```sql
SELECT log(100) AS log, log10(100) AS log10, ln(100) AS ln;
```

```text
┌─────────┬─────────┬───────────────────┐
│   log   │  log10  │        ln         │
│ Float64 │ Float64 │      Float64      │
├─────────┼─────────┼───────────────────┤
│     2.0 │     2.0 │ 4.605170185988092 │
└─────────┴─────────┴───────────────────┘
```

**A float, boolean or date as a node id.** `seeds`, `start`, `source` and `target` take integers or strings. On a graph with integer ids a string must be an integer (`'7'`), and nothing is rounded: `1.5`, `2.0` and `true` are refused. On a graph with string ids, an integer is taken as its string.

```sql
SELECT * FROM hop(karate, seeds => [1.5]);
```

```text
Error: hop(seeds =>) must be node ids of graph 'karate', which are integers; got 1.5
 --> <command>:1:36
  |
1 | SELECT * FROM hop(karate, seeds => [1.5]);
  |                                    ^^^^^
```

**Other mistakes:**

- A misspelled parameter or graph gets a "did you mean" suggestion. So does another system's name for a parameter: `n`, `k`, `max_hops` or `depth` points to `steps`, `start` to `seeds`, `cutoff` to `max_distance`. A wrong `direction` lists the accepted values.
- A list for `shortest_path`'s `source` or `target` is refused: it takes exactly one of each.

## Worked examples

The most central members, by betweenness:

```sql
WITH top AS (
    SELECT * FROM betweenness(karate, direction => 'both')
    ORDER BY betweenness DESC
    LIMIT 4
)
SELECT club, id, round(betweenness, 3) AS betweenness
FROM top JOIN karate.nodes USING (id)
ORDER BY betweenness DESC;
```

```text
┌─────────┬───────┬─────────────┐
│  club   │  id   │ betweenness │
│  Utf8   │ Int64 │   Float64   │
├─────────┼───────┼─────────────┤
│ Mr. Hi  │     0 │     231.071 │
│ Officer │    33 │     160.552 │
│ Officer │    32 │       76.69 │
│ Mr. Hi  │     2 │      75.851 │
└─────────┴───────┴─────────────┘
```

The characters within two steps of Valjean, over strong ties only:

```sql
CREATE VIEW strong_ties AS SELECT * FROM lesmis_edges WHERE weight >= 3;
CREATE PROPERTY GRAPH lesmis_strong
  EDGE TABLES (strong_ties SOURCE KEY (src) DESTINATION KEY (dst));

SELECT count(DISTINCT id) AS reached
FROM hop(lesmis_strong, seeds => ['Valjean'], steps => 2, direction => 'both');
```

```text
┌─────────┐
│ reached │
│  Int64  │
├─────────┤
│      39 │
└─────────┘
```

A summary of the graph, read as undirected. `n_components` counts the weak components (`full => false` skips the count and leaves it NULL; before 0.19 it was NULL unless you passed `full => true`):

```sql
SELECT * FROM describe(karate, direction => 'both');
```

```text
┌─────────┬─────────┬─────────────────────┬───────────────────┬──────────────┬─────────────────┬────────────────────┐
│ n_nodes │ n_edges │       density       │    avg_degree     │ n_components │ n_dropped_edges │ result_cache_bytes │
│  Int64  │  Int64  │       Float64       │      Float64      │    Int64     │      Int64      │       Int64        │
├─────────┼─────────┼─────────────────────┼───────────────────┼──────────────┼─────────────────┼────────────────────┤
│      34 │      78 │ 0.13903743315508021 │ 4.588235294117647 │            1 │               0 │                  0 │
└─────────┴─────────┴─────────────────────┴───────────────────┴──────────────┴─────────────────┴────────────────────┘
```
