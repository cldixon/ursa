# Statements

Ursa runs the SQL that [DataFusion](https://datafusion.apache.org/user-guide/sql/index.html) runs: `SELECT`, joins, aggregates, window functions, `CREATE VIEW`, `CREATE EXTERNAL TABLE`, `COPY … TO`, `EXPLAIN`, `SET` and `SHOW`. This page covers what Ursa adds: reading files, and statements for graphs, databases and settings.

The examples on this page share one session. They start with two views over the karate club files:

```sql
CREATE VIEW members AS SELECT * FROM 'karate_nodes.csv';
CREATE VIEW ties    AS SELECT * FROM 'karate_edges.csv';
```

## Reading and writing files

!!! info "New in 0.7"

    `.jsonl` and `.ndjson` files, `read_parquet`, `read_csv` and `read_json`, and `SHOW TABLES` without `information_schema` are new in `ursa-cli` 0.7. 0.6.0 reads `.parquet`, `.csv`, `.json` and `.arrow` files by path.

A file is a table: name it in `FROM`, with its path or URL in quotes. A relative path is relative to the current directory. The format comes from the extension:

| Extension                        | Format                                    |
| -------------------------------- | ----------------------------------------- |
| `.parquet`                       | Parquet                                   |
| `.csv`                           | CSV, with a header line                   |
| `.json`, `.jsonl`, `.ndjson`     | JSON, one object per line (NDJSON)        |
| `.arrow`                         | Arrow IPC                                 |

CSV and JSON files may be compressed: `.csv.gz`, `.jsonl.zst`, and `.bz2` and `.xz` too. A directory or a glob (`'edges/*.parquet'`) reads every file in it with the extension of the first, and a `year=2024/` directory becomes a `year` column. `s3://`, `gs://`, `az://` and `https://` URLs work the same way.

`COPY … TO` writes a file, in the format its extension names, and prints how many rows it wrote:

```sql
COPY (SELECT * FROM ties) TO 'ties.jsonl';
```

```text
┌────────┐
│ count  │
│ UInt64 │
├────────┤
│     78 │
└────────┘
```

```sql
SELECT count(*) AS ties FROM 'ties.jsonl';
```

```text
┌───────┐
│ ties  │
│ Int64 │
├───────┤
│    78 │
└───────┘
```

`STORED AS CSV` (or `PARQUET`, `JSON`, `ARROW`) names the format when the extension does not, and `OPTIONS (...)` takes DataFusion's writer options. DuckDB's option list works too: `COPY … TO 'ties.txt' (FORMAT csv, HEADER false, DELIMITER '|')`, with `FORMAT`, `HEADER`, `DELIMITER` (or `DELIM`, `SEP`) and `COMPRESSION`; see [Differences from DuckDB](duckdb.md#what-is-different).

In the [Ursa Shell](https://ursa-shell.cl-dixon.workers.dev) in the browser, which has no disk, `COPY … TO 'ties.parquet'` keeps the file in the session: `FROM 'ties.parquet'` reads it and `.files` lists it, until the page is closed. The name has no folder, and `PARTITIONED BY` and compressed CSV or JSON are not written there.

!!! tip "Convert large CSV files to Parquet once"

    A view over a file reads the file each time a query uses it. For a CSV or JSON file, that means parsing all of it again, so a query that reads a large vertex table's attributes (a `JOIN` on its rows, `neighbors_agg`'s `attribute`, a `GRAPH_TABLE` property) pays for that every time. Parquet is much faster to read, and a query reads only the columns it needs. Convert the file once and define the view over the Parquet file:

    ```sql
    COPY (FROM 'karate_nodes.csv') TO 'karate_nodes.parquet';
    CREATE VIEW member_attributes AS SELECT * FROM 'karate_nodes.parquet';
    ```

    This works for a compressed file too: `COPY (FROM 'users.csv.gz') TO 'users.parquet'`. A graph's edges are read once, into its [stored index](database.md#stored-graph-indexes); the attributes of its vertex table are read from the file by each query that uses them.

### read_parquet, read_csv and read_json

`read_parquet`, `read_csv` and `read_json` read a file as `FROM 'path'` does, but in the format they name, whatever the extension, and with options. They take a path, a glob, a directory, a URL, or a list of them:

```sql
COPY (SELECT * FROM ties) TO 'ties.txt' STORED AS CSV OPTIONS ('format.delimiter' '|');
SELECT count(*) AS ties FROM read_csv('ties.txt', delim => '|');
COPY (SELECT * FROM ties) TO 'ties.json';
SELECT count(*) AS both_files FROM read_json(['ties.jsonl', 'ties.json']);
```

```text
┌────────┐
│ count  │
│ UInt64 │
├────────┤
│     78 │
└────────┘
┌───────┐
│ ties  │
│ Int64 │
├───────┤
│    78 │
└───────┘
┌────────┐
│ count  │
│ UInt64 │
├────────┤
│     78 │
└────────┘
┌────────────┐
│ both_files │
│   Int64    │
├────────────┤
│        156 │
└────────────┘
```

| Function       | Options                                                                                                   |
| -------------- | --------------------------------------------------------------------------------------------------------- |
| `read_parquet` | none                                                                                                      |
| `read_csv`     | `header` (`true` or `false`), `delim` (one character; `sep` and `delimiter` are other names), `quote`, `compression` |
| `read_json`    | `compression`; `format`: `'newline_delimited'` (the default) or `'array'`, for a file that holds one JSON array of objects |

`compression` is `'auto'` (from the extension, the default), `'none'`, `'gzip'`, `'bzip2'`, `'xz'` or `'zstd'`. Options are named with `=>`, or with `=` as DuckDB writes them: `read_csv('ties.txt', header = false)`. `read_csv_auto` and `read_json_auto` are other names for `read_csv` and `read_json`, and `read_ndjson` is `read_json` for one object per line. A view over a `read_*` call, in a [database](database.md), keeps its paths relative to the database file, as a view over `'path'` does.

## CREATE PROPERTY GRAPH

!!! info "New in 0.7"

    0.6.0 accepts one vertex table with a `KEY` and one edge table. Several tables, optional `KEY`, `AS` names, `LABEL` and `PROPERTIES` (DuckPGQ's syntax included) are new in `ursa-cli` 0.7.

Defines a graph over vertex tables and edge tables. The syntax is SQL/PGQ's, the property graph part of the SQL standard, so a graph definition written for another SQL/PGQ engine, such as DuckPGQ, runs here too:

```text
CREATE [OR REPLACE] PROPERTY GRAPH [IF NOT EXISTS] name
  [VERTEX TABLES ( vertex_table [, …] )]
  [EDGE TABLES ( edge_table [, …] )]

vertex_table := table [AS name] [KEY (column)] [labels]
edge_table   := table [AS name] [KEY (column)]
                SOURCE KEY (column) [REFERENCES vertex_table [(column)]]
                DESTINATION KEY (column) [REFERENCES vertex_table [(column)]]
                [labels]
labels       := DEFAULT LABEL [properties] | LABEL name [properties] [LABEL name [properties] …] | properties
              | properties LABEL name [LABEL name …]
properties   := PROPERTIES (column [AS name], …)
              | PROPERTIES [ARE] ALL COLUMNS [EXCEPT (column, …)]
              | NO PROPERTIES
```

The graph most of these pages use has one vertex table and one edge table:

```sql
CREATE PROPERTY GRAPH karate
  VERTEX TABLES (members KEY (id))
  EDGE TABLES (
    ties SOURCE KEY (src) REFERENCES members (id)
         DESTINATION KEY (dst) REFERENCES members (id)
  );
```

- **An edge table** is any table or view. Each row is an edge from its `SOURCE KEY` column to its `DESTINATION KEY` column. The two columns must both be integers or both be strings. Integers may differ in width (`INT` and `BIGINT`): node ids are `BIGINT` either way.
- **A vertex table** defines the nodes and gives them attributes, keyed by its `KEY` column. `KEY` can be left out: the key is then the table's primary key, or else the column the edge tables' `REFERENCES` name. Ursa adds one relaxation to the standard: vertex tables are optional, and without one the nodes are the endpoints of the edges.
- **The node set** (new in 0.7; in 0.6.0 the algorithms see only the edges' endpoints). With a vertex table, every key is a node, one with no edges included, and every algorithm, traversal and pattern runs on those nodes, in the table's order. An edge whose source or destination is not a key is left out, as DuckPGQ leaves it out; `describe` counts such edges in `n_dropped_edges`.
- **NULL endpoints.** An edge whose source or destination is NULL is not part of the graph, with or without a vertex table: every algorithm, traversal and pattern leaves it out, as an inner join does, and `describe` counts it in `n_dropped_edges` with the edges to no key. Without a vertex table, neither end of such an edge is a node by it: `g.nodes` lists the ends of the other edges. A NULL vertex key is another matter: it is refused (below). Earlier releases refused a NULL endpoint with an error in the algorithms, `hop` and path searches of a graph without a vertex table, while `GRAPH_TABLE` planned as joins left it out.
- **A key identifies one row** (behaviour change in 0.12). A vertex table's key must be unique and not NULL, as SQL/PGQ requires. A vertex table with a duplicate or a NULL key is refused with an error that counts the rows and names a duplicate, by whatever reads it as the graph's nodes: the algorithms and traversals, `g.nodes`, and `GRAPH_TABLE`. The table is read when a query runs, so `CREATE PROPERTY GRAPH` still accepts it. Deduplicate it in a view and define the graph over the view: `CREATE VIEW people_nodes AS SELECT DISTINCT ON (id) * FROM people WHERE id IS NOT NULL ORDER BY id`. Before 0.12 the algorithms counted a duplicated key once and skipped a NULL key, while `g.nodes` and `GRAPH_TABLE` returned every row, so they did not agree on the nodes.
- **Keys with no edges** (new in 0.8) cost the algorithms next to nothing: they run on the nodes with at least one edge and fill in each isolated node's result, which is the same every time. It is degree 0, its own component and its own community (a label of its own), 0 triangles and a clustering coefficient of 0. Its PageRank is its share of the teleport and of the dangling nodes' score, since a node with no edges is dangling too. The results are those of running on every node, bit for bit, but two of them depend on how many keys there are. PageRank's scores sum to 1 over every node, so a vertex table with more keys gives every node a lower score. And every isolated node is a community: `count(DISTINCT louvain)` counts each one, so count the communities with more than one member with `GROUP BY louvain HAVING count(*) > 1`.
- **`REFERENCES`** names a vertex table, by its `AS` name or its table name, and its key. The key's column can be left out (`REFERENCES members`) when the vertex table's key is known: its `KEY`, its primary key, or the column another `REFERENCES` names. With several vertex tables, every endpoint needs one, to say which table it refers to.
- **Labels and properties.** Each table has a label, its name unless `LABEL` gives others, and exposes its columns as properties, all of them unless a `PROPERTIES` clause says otherwise. DuckPGQ's order, `Student PROPERTIES (id, name) LABEL Person`, gives `Person` those properties.
- `NODE TABLES` and `RELATIONSHIP TABLES`, the standard's synonyms, work too.

A graph with one edge table and at most one vertex table is a schema with two tables. `karate.edges` holds the edge table's rows. `karate.nodes` holds one row per node, with the vertex table's columns:

```sql
SELECT count(*) AS edges FROM karate.edges;
```

```text
┌───────┐
│ edges │
│ Int64 │
├───────┤
│    78 │
└───────┘
```

A graph over a view that filters edges is a subgraph. With a vertex table, its nodes are the vertex table's keys, those on no kept edge included; without one, they are the endpoints of the edges it keeps:

```sql
CREATE VIEW first_ties AS SELECT * FROM ties WHERE src < 10;
CREATE PROPERTY GRAPH first EDGE TABLES (first_ties SOURCE KEY (src) DESTINATION KEY (dst));
```

**Edge order.** The order of the edges decides the graph's internal node numbering, which in turn decides community label values and the last bits of floating-point results. With a vertex table, the nodes are numbered in the vertex table's order instead, as DuckPGQ numbers them, so the same edges with and without a vertex table can differ in those label values and last bits; a vertex table that lists the nodes in the order the edges first name them gives the Python library's results exactly. A vertex table that is not read in a fixed order (a join, an aggregate) is sorted by its key. Over a file, or a view that filters or projects one, Ursa reads the edges in file order, as the Python library does. A join, an aggregate or a `UNION` gives its rows in no fixed order, so over an edge table built with one of those, Ursa sorts the edges by `(source, destination)` before building the graph. Results are then the same on every run and any thread count. The same holds for a traversal's `seeds`: from a subquery with a join or an aggregate, they are sorted by value. `EXPLAIN` shows the sort as a `SortExec` under the graph function.

`OR REPLACE` replaces a graph of the same name. `IF NOT EXISTS` does nothing if there is one. Defining a graph that exists without either is an error.

### Several tables

!!! info "New in 0.7"

    Graphs of several tables are new in `ursa-cli` 0.7.

A graph can have any number of vertex and edge tables. Here members follow each other and write posts:

```sql
CREATE VIEW posts AS SELECT * FROM (VALUES (100, 'hello'), (101, 'graphs')) t(pid, title);
CREATE VIEW wrote AS SELECT * FROM (VALUES (0, 100), (33, 101)) t(author, post);
CREATE PROPERTY GRAPH club
  VERTEX TABLES (
    members AS person LABEL person PROPERTIES (id, club),
    posts
  )
  EDGE TABLES (
    ties SOURCE KEY (src) REFERENCES person (id)
         DESTINATION KEY (dst) REFERENCES person (id) LABEL knows,
    wrote SOURCE KEY (author) REFERENCES person (id)
          DESTINATION KEY (post) REFERENCES posts (pid)
  );
```

Neither vertex table names its `KEY`: each is the column the edges reference. A graph of several tables has no `nodes` and `edges` tables; its tables are queried by their own names.

**An algorithm runs on one vertex table and one edge table**, as in DuckPGQ. With one edge table, as in `karate`, the pair is implied. Otherwise name it after the graph, by table name or label:

```sql
SELECT id, round(pagerank, 4) AS pagerank
FROM pagerank(club, person, knows, direction => 'both')
ORDER BY pagerank DESC
LIMIT 3;
```

```text
┌───────┬──────────┐
│  id   │ pagerank │
│ Int64 │ Float64  │
├───────┼──────────┤
│    33 │   0.1009 │
│     0 │    0.097 │
│    32 │   0.0717 │
└───────┴──────────┘
```

The edge table must connect one vertex table to itself: `wrote`, from members to posts, is not a graph an algorithm can run on.

Keys of more than one column, and properties that are expressions rather than columns, are not supported yet. Each is refused with a message, never read as something else:

```sql
CREATE PROPERTY GRAPH pairs
  EDGE TABLES (ties SOURCE KEY (src, dst) DESTINATION KEY (dst));
```

```text
Error: multi-column keys are not supported yet at Line: 2, Column: 36; KEY, SOURCE KEY, DESTINATION KEY and REFERENCES take one column
```

## DROP PROPERTY GRAPH

```sql
DROP PROPERTY GRAPH first;
DROP PROPERTY GRAPH IF EXISTS first;
```

Dropping a graph leaves its tables and views alone. `PROPERTY` may be left out: `DROP GRAPH first`. There is no `ALTER PROPERTY GRAPH`; to change a graph, write its whole new definition with `CREATE OR REPLACE PROPERTY GRAPH`.

## SHOW GRAPHS

Lists the graphs, one row per edge table, with its endpoint columns, the vertex table and key its endpoints refer to, and whether the graph can be used:

```sql
SHOW GRAPHS;
```

```text
┌────────┬────────────┬────────┬─────────────┬──────────────┬────────────┬────────┬────────┐
│  name  │ edge_table │ source │ destination │ vertex_table │ vertex_key │ status │ reason │
│  Utf8  │    Utf8    │  Utf8  │    Utf8     │     Utf8     │    Utf8    │  Utf8  │  Utf8  │
├────────┼────────────┼────────┼─────────────┼──────────────┼────────────┼────────┼────────┤
│ club   │ ties       │ src    │ dst         │ members      │ id         │ ok     │ NULL   │
│ club   │ wrote      │ author │ post        │ members      │ id         │ ok     │ NULL   │
│ karate │ ties       │ src    │ dst         │ members      │ id         │ ok     │ NULL   │
└────────┴────────────┴────────┴─────────────┴──────────────┴────────────┴────────┴────────┘
```

`status` is `ok` for a graph you can use. A graph of the [database](database.md) that could not be defined when the database was opened, because a file it reads was moved or deleted, is listed too, from its stored definition, with `status` `unavailable` and `reason` saying why and how to repair it: what the notice said when the database opened, and what using the graph says. A vertex key the definition leaves out is NULL for such a graph, since finding it needs the table. See [when a file is missing](database.md#when-a-file-is-missing).

## DESCRIBE GRAPH

Lists the columns of a graph's two tables, `nodes` and `edges`: each column's type, its role in the graph, and the column it comes from. For a graph of several tables, it lists each table's columns instead. `DESCRIBE PROPERTY GRAPH`, DuckPGQ's spelling, works too:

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

## ATTACH

`ATTACH 'file.ursa'` opens a database file in an in-memory session, as if `ursa file.ursa` had opened it. The shell's `.open` runs it.

<!-- skip -->
```sql
ATTACH 'club.ursa';
```

The session must not have a database already, and must not have defined anything yet. `ATTACH DATABASE 'file.ursa'` is the same. An alias (`AS other`) is parsed but not supported yet. [The database file](database.md) explains what the file keeps.

## Settings

Ursa's settings start with `ursa.`. Set one with `SET` and read it with `SHOW`:

```sql
SET ursa.index_storage_limit = '8GiB';
SHOW ursa.index_storage_limit;
```

```text
┌──────────────────────────┬───────┐
│           name           │ value │
│           Utf8           │ Utf8  │
├──────────────────────────┼───────┤
│ ursa.index_storage_limit │ 8GiB  │
└──────────────────────────┴───────┘
```

| Setting                    | Default | Meaning                                                                                                                                         |
| -------------------------- | ------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| `ursa.index_storage_limit` | `auto`  | The most space stored graph indexes may take in a database. Bytes, or a number with `KiB`, `MiB`, `GiB` or `TiB`. `auto`: 25% of the free space on the database's disk, rounded down to a multiple of 4 GiB, at least 4 GiB and at most 64 GiB. `SHOW` says the limit in effect; `SHOW … VERBOSE` says where it comes from. See [the database file](database.md#the-storage-limit). |
| `ursa.max_paths` | `10000000` | The most paths one `GRAPH_TABLE` path search holds before it stops with an error; `0` for no limit. Under `ANY SHORTEST` and `SHORTEST k` it counts the paths kept, never fewer than one (`k`) per node of the graph; otherwise every path and partial path held. A value below that floor is used as the floor, with a notice. A value that is not a whole number is refused: `ursa.max_paths must be a non-negative integer (0 for no limit); got -5`. See [pattern matching](pattern-matching.md#how-many-paths). |
| `ursa.build_read_ahead` | `auto` | The most memory an index build holds in decoded rows read ahead of the ones it is numbering, so that the partitions of its source (and of a vertex table) decode on all cores at once. Bytes, or a number with `KiB`, `MiB`, `GiB` or `TiB`. `auto`: 256 MiB per partition of the source (one per core, as a rule), at most 1 GiB and at most an eighth of the memory available; less than 1 GiB slows a build of many partitions. `0` reads the source one partition at a time, holding nothing ahead: the least memory, the slowest build. The index is the same under any value. |
| `ursa.graph_max_edges` | `5000000` | The most edges the graph view draws (`.graph` in the web shell): a result or a graph with more is refused, with a message that names this setting; `0` for no limit. The default is what a desktop browser draws; the web shell starts a session on a phone (a coarse pointer and at most 4 GB of memory) at `500000`. Past about two million edges a layout takes a minute or so, so compute it once and draw from it: `COPY (SELECT * FROM layout_fa2(g)) TO 'pos.parquet'`, then `.graph g POSITIONS (SELECT * FROM 'pos.parquet')`. |
| `ursa.index_layout` | `plain` | How a new graph index lays out its adjacency. `plain`: each neighbour a 4-byte id, the fastest to read. `compressed`: each node's neighbours sorted and stored as varint-coded gaps, about 1.6 to 1.7 bytes a neighbour on a large graph against 4 (both directions, and a stored index on disk too), for slower algorithms: most within 10% of the plain layout's time, weakly connected components about 1.5 times it. An index is cached and stored under its layout, so after a `SET` the next query builds (or loads) the index in the new layout, and the old one is still there to go back to. Results are the same in either, but for the last bits of sums in neighbour order (PageRank, betweenness) and which of several equally short paths `shortest_path` returns. See [compressed indexes](#compressed-indexes). |
| `ursa.relabel` | `true` | Internal, for diagnosis: `false` builds a new graph index with its nodes in first-seen order rather than numbered by in-degree for locality, to compare the two. Cached and stored under its own key. |

`SHOW ursa.index_storage_limit VERBOSE` adds a description; for the storage limit, it starts with where the limit comes from (`SET for this session`, or the default and the free space it is a share of). `SHOW ALL` lists every setting, DataFusion's and Ursa's. DataFusion's settings, such as `datafusion.execution.target_partitions`, work as in DataFusion. DuckDB's `SET threads = 4` sets `datafusion.execution.target_partitions`; any other name without an `ursa.` or `datafusion.` prefix is refused with a message that says so.

A setting lasts for the session, as in DuckDB and Postgres, in any database: `SET` and `RESET` write nothing to the database file. To keep a setting, put the `SET` in `~/.ursarc`, which the interactive shell runs at startup, or in a file you pass with `-init`, which scripts run too.

### Compressed indexes

`SET ursa.index_layout = 'compressed'` builds a graph's index in the compressed layout (#173): each node's neighbours are sorted, and stored as the gaps between them, each gap a varint of one byte when it is below 128, which it mostly is once the nodes are numbered by in-degree. On R-MAT graphs of 16 and 64 million edges the neighbours take 1.56 to 1.71 bytes an edge instead of 4, and an adjacency with its offsets 2.6 to 2.8 instead of 4.5, in each direction. A node's degree and its edge ids are read without decoding. Edge ids, which only a weight, a mask or an edge's row reads, follow the sorted order and are built only when a query reads them, as in the plain layout.

The price is the decoding: an algorithm reads each neighbour list a byte at a time, and the build sorts and encodes it, about 0.9 s more at 64 million edges. On R-MAT graphs of 16 and 64 million edges, PageRank, strong components, `hop`, BFS, triangles, Louvain and betweenness take between 0.85 and 1.1 times the plain layout's time, label propagation and closeness up to 1.2 times, and weakly connected components 1.5 times; see the changelog for the measurements. A path search (`GRAPH_TABLE` with a quantifier) puts each node's edges back in edge-row order as it extends a path, so it finds the same paths as on a plain index.

Every result is the plain layout's, but for two things that follow the order of a node's neighbours, which the compressed layout sorts: sums of floating-point values (PageRank, betweenness) may differ in their last bits, and among several shortest paths of one length `shortest_path` may return another.

## Graph functions

The algorithms, statistics and traversals are table functions. They go in `FROM`, take the graph as the first argument and named parameters with `=>`:

```sql
SELECT * FROM degree(karate, direction => 'both') ORDER BY degree DESC LIMIT 1;
```

```text
┌───────┬────────┐
│  id   │ degree │
│ Int64 │ UInt32 │
├───────┼────────┤
│    33 │     17 │
└───────┴────────┘
```

`SELECT * FROM ursa_functions()` lists them all, and the [function reference](reference/functions.md) describes each one.
