---
title: SQL and graphs
description: Define graphs with CREATE PROPERTY GRAPH, match patterns and paths with SQL/PGQ's GRAPH_TABLE, and what carries over from DuckDB and DuckPGQ.
---

Ursa runs the SQL that [Apache DataFusion](https://datafusion.apache.org/user-guide/sql/index.html) runs: `SELECT`, joins, aggregates, window functions, `CREATE VIEW`, `COPY … TO`, `EXPLAIN`, `SET` and `SHOW`. To that it adds files as tables, and graphs: `CREATE PROPERTY GRAPH` to define one and `GRAPH_TABLE` to match patterns in it, both from SQL/PGQ, the property graph part of the SQL standard.

The examples on this page share one session. They start with two views over the karate club files (see [Get started](/docs/get-started/#a-first-query) to download them):

```sql
CREATE VIEW members AS SELECT * FROM 'karate_nodes.csv';
CREATE VIEW ties    AS SELECT * FROM 'karate_edges.csv';
```

## CREATE PROPERTY GRAPH

A graph is a name for an edge table, and optionally vertex tables. Algorithms, traversals and `GRAPH_TABLE` patterns then take the graph's name:

```sql
CREATE PROPERTY GRAPH karate
  VERTEX TABLES (members KEY (id))
  EDGE TABLES (
    ties SOURCE KEY (src) REFERENCES members (id)
         DESTINATION KEY (dst) REFERENCES members (id)
  );
```

- **An edge table** is any table or view. Each row is an edge from its `SOURCE KEY` column to its `DESTINATION KEY` column. The two columns must both be integers or both be strings, unless the edge goes between two different vertex tables (from a text ticket number to an integer flight id, say); then each matches its own vertex table's key.
- **A vertex table** defines the nodes and gives them attributes, keyed by its `KEY` column. Every key is a node, one with no edges included. An edge whose source or destination is not a key, or is NULL, is left out of the graph.
- **A key identifies one row.** A vertex table with a duplicate or NULL key is refused when a query reads it. Deduplicate it in a view first: `SELECT DISTINCT ON (id) * FROM people WHERE id IS NOT NULL ORDER BY id`.
- **The vertex table is optional.** Without one, the nodes are the endpoints of the edges: `CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst))`.
- **Labels and properties.** Each table has a label, its name unless `LABEL` gives others, and its columns are properties unless a `PROPERTIES` clause says otherwise.

A graph with one edge table and at most one vertex table is a schema with two tables. `karate.edges` holds the edges, and `karate.nodes` one row per node, with the vertex table's columns:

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

A graph over a view that filters the edges is a subgraph. With a vertex table, its nodes are still every key; without one, they are the endpoints of the edges it keeps.

`OR REPLACE` replaces a graph of the same name, and `IF NOT EXISTS` does nothing if there is one. There is no `ALTER PROPERTY GRAPH`: write the new definition with `CREATE OR REPLACE`. `DROP PROPERTY GRAPH karate` drops a graph and leaves its tables alone.

### Several tables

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

Neither vertex table names its `KEY`: each is the column the edges reference. An algorithm runs on one vertex table and one edge table, as in DuckPGQ, so name the pair after the graph: `pagerank(club, person, knows)`. Its edges must run within that vertex table. An edge table between two, such as `wrote`, is a two-mode graph, which [`bipartite_projection`, `bipartite_sets` and `max_matching`](/docs/algorithms/#bipartite_projection-bipartite_sets-and-max_matching) take: `bipartite_projection(club, person, wrote)` joins the people who wrote the same post.

### SHOW GRAPHS and DESCRIBE GRAPH

`SHOW GRAPHS` lists the graphs, one row per edge table, with its endpoint columns and whether the graph can be used. `DESCRIBE GRAPH` lists the columns of a graph's tables, with each column's role:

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

## Pattern matching

`GRAPH_TABLE` finds patterns of nodes and edges in a graph and returns them as a table. A pattern is nodes in parentheses and edges in brackets. `COLUMNS` says what each match returns:

```sql
SELECT *
FROM GRAPH_TABLE (karate
  MATCH (a)-[e]-(b)
  WHERE a.club = 'Officer' AND b.club = 'Mr. Hi'
  COLUMNS (a.id AS officer, b.id AS member)
)
ORDER BY officer, member
LIMIT 3;
```

```text
┌─────────┬────────┐
│ officer │ member │
│  Int64  │ Int64  │
├─────────┼────────┤
│       9 │      2 │
│      27 │      2 │
│      28 │      2 │
└─────────┴────────┘
```

These are friendships between the two clubs. `-[e]-` follows an edge either way; `-[e]->` follows it only as stored, from `a` to `b`. `a.club` is a property of `a`: a column of its vertex table. The result is a table like any other: filter it, join it, aggregate it.

```text
GRAPH_TABLE ( graph
  MATCH path [, path …]
  [WHERE condition]
  [COLUMNS ( expression [AS name], … ) | COLUMNS (*)] )

path := node (edge node)*
node := ( [variable] [:label | IS label] [WHERE condition] )
edge := -[ … ]->  |  <-[ … ]-  |  -[ … ]-
```

- **Variables** name what a node or edge binds to. A variable used twice is the same node: `MATCH (a)-[]->(b)-[]->(c), (a)-[]->(c)` finds triangles.
- **Labels** say which tables a variable reads: `(p:person)` or `(p IS person)`. `(p:person|school)` reads either.
- **Conditions** go inside a node or edge, `(a WHERE a.id = 0)`, or after the pattern, where they can use every variable.
- **`COLUMNS`** left out, or `COLUMNS (*)`, returns every property of each named variable. (Left out, DuckPGQ on DuckDB 2.0 returns only the nodes'.)

A `GRAPH_TABLE` joins to an algorithm like any table. The most central members tied to member 33:

```sql
SELECT id, round(pagerank, 4) AS pagerank
FROM GRAPH_TABLE (karate MATCH (a WHERE a.id = 33)-[]-(b) COLUMNS (b.id AS id))
JOIN pagerank(karate, direction => 'both') USING (id)
ORDER BY pagerank DESC
LIMIT 3;
```

```text
┌───────┬──────────┐
│  id   │ pagerank │
│ Int64 │ Float64  │
├───────┼──────────┤
│    32 │   0.0717 │
│    31 │   0.0372 │
│    23 │   0.0315 │
└───────┴──────────┘
```

### Paths of any length

A quantifier after an edge repeats it: `-[e]->{1,3}` is one to three edges, `*` any number, `+` one or more. `MATCH p = …` names the path, and `path_length(p)`, `vertices(p)` and `edges(p)` describe it. How far member 16 is from member 26, and the way:

```sql
SELECT *
FROM GRAPH_TABLE (karate
  MATCH p = ANY SHORTEST (a WHERE a.id = 16)-[e]-*(b WHERE b.id = 26)
  COLUMNS (path_length(p) AS steps, vertices(p) AS members)
);
```

```text
┌───────┬───────────────────────┐
│ steps │        members        │
│ Int64 │ List(non-null Int64)  │
├───────┼───────────────────────┤
│     5 │ [16, 5, 0, 8, 33, 26] │
└───────┴───────────────────────┘
```

A selector, after `p =`, says which paths to keep for each first and last node:

| Selector | Keeps |
|---|---|
| none, or `ALL` | every path |
| `ANY SHORTEST` | one shortest path |
| `SHORTEST k` | the `k` shortest paths |
| `ALL SHORTEST` | every path as short as the shortest |

A path mode says what a path may repeat: `WALK` (the default) anything, `TRAIL` no edge, `ACYCLIC` no node, `SIMPLE` no node except where it started. Without a selector, a path of unbounded length needs one of the last three.

A condition in the edge must hold for every edge of the path. In Les Misérables, `weight` counts how often two characters appear together. Mlle Baptistine is two ties from Marius, but her tie to Valjean has weight 3. Along ties of weight 5 or more, the way goes through the Bishop, Myriel:

```sql
CREATE VIEW scenes AS SELECT * FROM 'lesmis_edges.csv';
CREATE PROPERTY GRAPH novel
  EDGE TABLES (scenes SOURCE KEY (src) DESTINATION KEY (dst));

SELECT *
FROM GRAPH_TABLE (novel
  MATCH p = ANY SHORTEST
    (a WHERE a.id = 'Marius')-[e WHERE e.weight >= 5]-*(b WHERE b.id = 'MlleBaptistine')
  COLUMNS (vertices(p) AS characters)
);
```

```text
┌───────────────────────────────────────────┐
│                characters                 │
│            List(non-null Utf8)            │
├───────────────────────────────────────────┤
│ [Marius, Valjean, Myriel, MlleBaptistine] │
└───────────────────────────────────────────┘
```

The condition reads one edge at a time, by the edge's own columns. It cannot compare an edge with the one before it, read a node or hold a subquery.

**What is fast.** A match is fast when it starts from a few nodes named by their key, as `a.id = 16` does above, or `a.id IN (0, 33)`. From such a node, Ursa follows the graph's index outward one edge at a time instead of joining the whole edge table. A pattern with no bound node is planned as joins, except a triangle, `(a)-[]->(b)-[]->(c)-[]->(a)` with its edges either way, which Ursa finds in the index too. Counting walks, as `SELECT len, count(*) … GROUP BY len` over `-[e]->{1,3}` does, lists none of them. Either way, the rows are the same.

## Statements Ursa adds

| Statement | What it does |
| --- | --- |
| `SELECT … FROM 'file.parquet'`, `read_parquet`, `read_csv`, `read_json` | Read a file as a table ([Files and storage](/docs/files/)) |
| `COPY … TO` | Write a query's rows to a file ([Files and storage](/docs/files/#write-a-file-with-copy)) |
| `CREATE PROPERTY GRAPH`, `DROP PROPERTY GRAPH` | Define or drop a graph |
| `SHOW GRAPHS`, `DESCRIBE GRAPH` | List the graphs, or a graph's columns |
| `GRAPH_TABLE` | Match patterns of nodes and edges |
| `ATTACH 'file.ursa'` | Open a database file in an in-memory session ([the database file](/docs/files/#the-database-file)) |
| `SET`, `SHOW`, `RESET` | Change and read an `ursa.` setting, for the session |

The graph functions, such as `pagerank(karate)`, are table functions: see [Algorithms](/docs/algorithms/).

## Functions Ursa adds

`haversine(lat1, lon1, lat2, lon2)` is the great-circle distance between two points, in kilometres, a `DOUBLE`. The arguments are degrees, latitude first. The Earth is taken as a sphere of radius 6371.0088 km, the mean radius, so the answer can differ from the distance on the ellipsoid by up to about 0.5%. It is the haversine formula, and it weights the edges of a graph of places:

```sql
SELECT round(haversine(40.6413, -73.7781, 33.9416, -118.4085), 1) AS jfk_lax_km;
```

```text
┌────────────┐
│ jfk_lax_km │
│  Float64   │
├────────────┤
│     3974.3 │
└────────────┘
```

A NULL argument gives NULL. A latitude beyond ±90 is an error, since it usually means the latitude and longitude are swapped; a longitude may be any number. DuckDB's spatial extension has the same distance as `ST_Distance_Sphere(p1, p2)`, in metres: multiply by 1000.

DuckDB's functions of one part of a date or timestamp `t` work too, each giving a `BIGINT`: `year(t)`, `quarter`, `month`, `week` (or `weekofyear`), `day` (or `dayofmonth`), `dayofyear`, `dayofweek` (or `weekday`, Sunday is 0), `isodow` (Monday is 1, Sunday 7), `isoyear`, `yearweek`, `hour`, `minute`, `second`, `millisecond` and `microsecond`. `monthname(t)` and `dayname(t)` give the English name, and `epoch(t)` the seconds since 1970-01-01, a `DOUBLE`. The last two of the parts count the whole minute, as DuckDB's do: `millisecond` of `…:56.789` is 56789.

## Coming from DuckDB

Ursa's SQL works like DuckDB's in the ways you use most: you name a file in `FROM`, `read_csv` and friends take DuckDB's options, and the shell takes the same flags and dot-commands. The engine underneath is DataFusion, though, so some things differ:

- **Column names.** An expression without an alias is named the way DataFusion writes it: `SELECT 42` gives a column named `Int64(42)`. Name the columns you keep with `AS`.
- **Case.** Unquoted names are folded to lower case, as in PostgreSQL.
- **The catalog.** The default catalog and schema are `datafusion` and `public`, not `memory` and `main`.
- **Division.** `/` of two whole numbers is a whole number: `7 / 2` is 3. DuckDB's `7 // 2` gives the same, and is the clearer way to ask for it; for 3.5, write `7.0 / 2`.
- **CSV and JSON.** CSV files are read with a header line and a comma, unless `header` or `delim` says otherwise. A `.json` file is read as one object per line; for one JSON array, use `read_json(path, format => 'array')`.
- **Tables.** In a database file, `CREATE TABLE t AS SELECT …` stores the query's rows once, in the database's own directory, and `CREATE OR REPLACE TABLE` and `DROP TABLE` replace and remove them. The rows do not change after that: `CREATE TABLE` without `AS`, `INSERT`, `UPDATE` and `DELETE` are refused there. In memory, they all work.

## Coming from SQL/PGQ or DuckPGQ

Most of what you write for SQL/PGQ or DuckPGQ runs in Ursa as it is. Ursa follows three rules:

1. Where the standard says how, Ursa does it that way: `CREATE PROPERTY GRAPH` and `GRAPH_TABLE … MATCH`.
2. Where the standard says nothing, Ursa does what DuckPGQ does. No standard defines graph algorithms, so Ursa takes DuckPGQ's calls, such as `pagerank(pg, Student, know)` or, as DuckPGQ's docs write it, `pagerank('pg', 'Person', 'Knows')`, and its names, such as `weakly_connected_component` and `strongly_connected_component`. DuckPGQ's setup lines, `INSTALL duckpgq`, `LOAD duckpgq` and `SET active_grammar_extensions = ['duckpgq']`, run and do nothing, since SQL/PGQ is built in.
3. Ursa's own additions, such as named parameters (`damping => 0.9`), are extensions. The standard form works beside each one.

The main differences: Ursa's PageRank scores sum to 1, as NetworkX's do, where DuckPGQ's sum to a little less. Every Ursa edge is directed, so `~[e]~` is refused with a pointer to `-[e]-`. Keys of several columns, `ONE ROW PER STEP`, `LATERAL GRAPH_TABLE`, DuckPGQ's `dijkstra()` and `PRAGMA` (beyond `show_property_graphs` and `create_vertex_table`) are not supported yet, and each is refused with a message, never read as something else. The suite in `tests/conformance/` runs the examples of DuckPGQ's own docs as written, and lists every one that differs.
