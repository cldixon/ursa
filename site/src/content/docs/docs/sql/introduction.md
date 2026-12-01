---
title: "Introduction"
description: "What Ursa SQL is, and how it works like DuckDB."
---

:::note[Versions]
The newest release is `ursa-cli` 0.14.0; see [Installation](/docs/installation/) to install or upgrade it. Features marked **New in 0.7** or **New in 0.8** need that version or later (`ursa --version` says which you have). The SQL surface may still change between minor versions, and the [changelog](https://github.com/cldixon/ursa/blob/main/CHANGELOG.md) records every change.
:::

Ursa SQL is a SQL engine for graph analytics, used through a command-line tool called `ursa`. It works like DuckDB. You point it at Parquet, CSV, JSON or Arrow files, on your disk or in object storage, and query them with SQL. Graph algorithms are part of that SQL. Nothing needs converting or loading first.

```sql
CREATE VIEW ties AS SELECT * FROM 'karate_edges.csv';
CREATE PROPERTY GRAPH club
  EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));

SELECT * FROM pagerank(club, direction => 'both')
ORDER BY pagerank DESC
LIMIT 3;
```

```text
┌───────┬─────────────────────┐
│  id   │      pagerank       │
│ Int64 │       Float64       │
├───────┼─────────────────────┤
│    33 │ 0.10091893648817557 │
│     0 │ 0.09699751091990577 │
│    32 │ 0.07169303486619161 │
└───────┴─────────────────────┘
```

**[Try it live](https://shell.ursagraph.dev/#run=WyJDUkVBVEUgVklFVyB0aWVzIEFTIFNFTEVDVCAqIEZST00gJ2thcmF0ZV9lZGdlcy5jc3YnOyIsIkNSRUFURSBQUk9QRVJUWSBHUkFQSCBjbHViXG4gIEVER0UgVEFCTEVTICh0aWVzIFNPVVJDRSBLRVkgKHNyYykgREVTVElOQVRJT04gS0VZIChkc3QpKTsiLCJTRUxFQ1QgKiBGUk9NIHBhZ2VyYW5rKGNsdWIsIGRpcmVjdGlvbiA9PiAnYm90aCcpXG5PUkRFUiBCWSBwYWdlcmFuayBERVNDXG5MSU1JVCAzOyJd)** in [Ursa Shell](https://shell.ursagraph.dev), which runs the same engine in your browser: the link shows the three statements and runs them when you answer `y`. Or take the [tour](https://shell.ursagraph.dev/?dataset=tour), five steps on the karate club from PageRank to a drawing of the graph. To install `ursa`, see [Installation](/docs/installation/).

## What it is

- **Files are tables.** `SELECT * FROM 'edges.parquet'` reads the file: Parquet, CSV, JSON/NDJSON (`.json`, `.jsonl`, `.ndjson`) and Arrow. Globs, directories and compressed CSV and JSON work too. So do `s3://`, `gs://`, `az://` and `https://` URLs, and DuckDB's `read_parquet`, `read_csv` and `read_json`.
- **A graph is an edge table.** `CREATE PROPERTY GRAPH`, from the SQL standard (SQL/PGQ), names the edge table and its two endpoint columns. A node table with attributes is optional.
- **Algorithms are table functions.** `pagerank(club)` returns one row per node. Join it to anything on `id`. Parameters are named: `damping => 0.9`.
- **A database file keeps your work.** `ursa club.ursa` keeps your views, graphs and the graph indexes Ursa builds, so the next query does not rebuild them.

The engine is built on [Apache DataFusion](https://datafusion.apache.org/), so the rest of SQL works as DataFusion runs it: joins, aggregates, window functions, `COPY … TO`.

## The Python library

Ursa began as a Python library, [`ursa-graph`](https://pypi.org/project/ursa-graph/) on PyPI, with a Polars-shaped DataFrame API over the same Rust core. It is on hold: Ursa is developed as a SQL engine now, and the library may not be maintained. Its algorithms are the same kernels and give the same values. See [its README](https://github.com/cldixon/ursa/tree/main/python).

## Where to go next

- [Quickstart](/docs/quickstart/): define a graph and run algorithms on it.
- [The database file](/docs/database/database-file/): what a `.ursa` file keeps, and how stored indexes work.
- [The shell](/docs/cli/shell/): dot-commands, init files and history.
- [Statements](/docs/sql/statements/): reading and writing files, `CREATE PROPERTY GRAPH`, `SHOW GRAPHS`, `DESCRIBE GRAPH`, `ATTACH` and the settings, and the pages that cover each.
- [Differences from DuckDB](/docs/duckdb/): what carries over from DuckDB, and what does not.
- [Coming from SQL/PGQ or DuckPGQ](/docs/duckpgq/): what runs unchanged, what differs, and Ursa's extensions.
- [Function reference](/docs/reference/functions/): every graph function, its parameters and its output.
- [Result metadata](/docs/reference/metadata/): how a result says what its columns are (a node, a metric, a path), for programs that read one.
- [The agent skill](https://github.com/cldixon/ursa/tree/main/skills): teach a coding agent to write Ursa SQL.
