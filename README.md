# Ursa

**Graph analytics in SQL, in a single binary.**

Ursa is a SQL engine for graphs, in the spirit of DuckDB. Point the `ursa` command-line tool at an edge list in Parquet, CSV or JSON. Name the edge list as a graph, then run PageRank, Louvain, shortest paths and SQL/PGQ pattern matching as ordinary SQL. There is no server and no load step.

[Website](https://ursagraph.dev) · [Docs](https://ursagraph.dev/docs/) · [Try it in your browser](https://shell.ursagraph.dev/?example=tour) · [Releases](https://github.com/cldixon/ursa/releases)

## Install

On Linux or macOS:

```bash
curl -fsSL https://ursagraph.dev/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://ursagraph.dev/install.ps1 | iex
```

Or build it with Cargo (`cargo install ursa-cli`), or download a binary from the [releases page](https://github.com/cldixon/ursa/releases). The installers verify each download's SHA-256 checksum. They can also pin a version (`URSA_VERSION`), choose the install directory (`URSA_INSTALL_DIR`), or install the nightly build of `main`. See [Installation](https://ursagraph.dev/docs/get-started/#install) for details.

**Using a coding agent?** Run `ursa --skill` and give your agent what it prints: a guide to writing Ursa SQL, built into the binary so it matches the version you installed. For example, `ursa --skill > ~/.claude/skills/ursa-sql/SKILL.md`.

## A first query

This example uses Zachary's karate club: 34 members and the 78 friendships between them. Download the edge list and start the shell with a database file:

```bash
curl -LO https://raw.githubusercontent.com/cldixon/ursa/main/datasets/karate_edges.csv
ursa club.ursa
```

The edge list is a plain table. Name it as a graph:

```sql
CREATE VIEW ties AS SELECT * FROM 'karate_edges.csv';
CREATE PROPERTY GRAPH club
  EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));
```

Algorithms are table functions. `algorithms` runs several of them over one graph in a single pass:

```sql
SELECT id, degree, round(pagerank, 4) AS pagerank, community
FROM algorithms(club,
  degree(direction => 'both'),
  pagerank(direction => 'both'),
  community => louvain(seed => 1))
ORDER BY pagerank DESC
LIMIT 5;
```

```text
┌───────┬────────┬──────────┬───────────┐
│  id   │ degree │ pagerank │ community │
│ Int64 │ UInt32 │ Float64  │  UInt32   │
├───────┼────────┼──────────┼───────────┤
│    33 │     17 │   0.1009 │         2 │
│     0 │     16 │    0.097 │         0 │
│    32 │     12 │   0.0717 │         2 │
│     2 │     10 │   0.0571 │         0 │
│     1 │      9 │   0.0529 │         0 │
└───────┴────────┴──────────┴───────────┘
```

Patterns use SQL/PGQ's `GRAPH_TABLE`. This query finds the shortest chain of friends from member 16 to member 33:

```sql
SELECT * FROM GRAPH_TABLE (club
  MATCH p = ANY SHORTEST (a)-[e]-{1,4}(b)
  WHERE a.id = 16 AND b.id = 33
  COLUMNS (path_length(p) AS hops, vertices(p) AS path));
```

```text
┌───────┬──────────────────────┐
│ hops  │         path         │
│ Int64 │ List(non-null Int64) │
├───────┼──────────────────────┤
│     4 │ [16, 5, 0, 8, 33]    │
└───────┴──────────────────────┘
```

`club.ursa` stores the view, the graph and the graph index Ursa built, so the next session starts where this one left off. **[Run the algorithms query in your browser](https://shell.ursagraph.dev/#run=WyJDUkVBVEUgVklFVyB0aWVzIEFTIFNFTEVDVCAqIEZST00gJ2thcmF0ZV9lZGdlcy5jc3YnOyIsIkNSRUFURSBQUk9QRVJUWSBHUkFQSCBjbHViXG4gIEVER0UgVEFCTEVTICh0aWVzIFNPVVJDRSBLRVkgKHNyYykgREVTVElOQVRJT04gS0VZIChkc3QpKTsiLCJTRUxFQ1QgaWQsIGRlZ3JlZSwgcm91bmQocGFnZXJhbmssIDQpIEFTIHBhZ2VyYW5rLCBjb21tdW5pdHlcbkZST00gYWxnb3JpdGhtcyhjbHViLFxuICBkZWdyZWUoZGlyZWN0aW9uID0-ICdib3RoJyksXG4gIHBhZ2VyYW5rKGRpcmVjdGlvbiA9PiAnYm90aCcpLFxuICBjb21tdW5pdHkgPT4gbG91dmFpbihzZWVkID0-IDEpKVxuT1JERVIgQlkgcGFnZXJhbmsgREVTQ1xuTElNSVQgNTsiXQ)** in Ursa Shell, with nothing to install. The [Quickstart](https://ursagraph.dev/docs/get-started/#a-first-query) continues from here.

## What it does

- **Files are tables.** Ursa reads Parquet, CSV, JSON/NDJSON and Arrow where they are: on disk, behind globs, or at `s3://`, `gs://`, `az://` and `https://` URLs. It also has DuckDB's `read_parquet`, `read_csv` and `read_json`. `COPY … TO` writes results back out.
- **A graph is an edge table.** SQL/PGQ's `CREATE PROPERTY GRAPH` names an edge table and its endpoints. Vertex tables, labels and several tables per graph are optional.
- **The standard algorithms.** PageRank, degree, connected components, triangles and clustering, closeness, harmonic centrality, betweenness and edge betweenness, Louvain and label propagation, articulation points, bridges and k-cores, neighbour aggregation, hops, random walks, shortest paths, maximum flow and minimum cut, and force-directed layouts. Each is a table function with named parameters that you can join to anything on `id`. `SELECT name, summary FROM ursa_functions()` lists them all.
- **Pattern matching.** `GRAPH_TABLE` matches nodes, edges and paths of any length, with `ANY SHORTEST`, `SHORTEST k` and the path modes. [DuckPGQ](https://ursagraph.dev/docs/sql/#coming-from-sqlpgq-or-duckpgq) graph definitions and queries run as written, and its `INSTALL duckpgq` and `LOAD duckpgq` lines run and do nothing.
- **Feels like DuckDB.** One binary, a shell with dot-commands, and `ursa -c` and `ursa -f` for scripts. `--format json` produces output for programs. A `.ursa` database file keeps your views, graphs and the indexes Ursa builds.
- **In a browser.** [Ursa Shell](https://shell.ursagraph.dev) runs the same engine, compiled to WebAssembly, in a web page. `ursa serve` opens the shell in a browser tab on your own machine, with the graph view beside it.
- **Results you can check.** The kernels are parallel and deterministic on any thread count. Each one is pinned to the NetworkX function it matches.
- **For coding agents.** `ursa --skill` prints a guide to writing Ursa SQL, built into the binary (see [Install](#install)).

## Documentation

- [Installation](https://ursagraph.dev/docs/get-started/#install) and the [Quickstart](https://ursagraph.dev/docs/get-started/#a-first-query)
- [Algorithms](https://ursagraph.dev/docs/algorithms/), [traversals](https://ursagraph.dev/docs/algorithms/#traversals) and [pattern matching](https://ursagraph.dev/docs/sql/#pattern-matching)
- [Differences from DuckDB](https://ursagraph.dev/docs/sql/#coming-from-duckdb), and [coming from SQL/PGQ or DuckPGQ](https://ursagraph.dev/docs/sql/#coming-from-sqlpgq-or-duckpgq)
- [The function reference](https://ursagraph.dev/docs/reference/functions/)

## Status

Ursa is pre-1.0. The newest release is `ursa-cli` 0.16.0. The SQL surface may still change between minor versions. The [changelog](CHANGELOG.md) records every change.

## How it is built

Ursa is written in Rust and built on [Apache DataFusion](https://datafusion.apache.org/) and Apache Arrow.

| Crate | Role |
|---|---|
| `ursa-cli` | The `ursa` command-line tool, its shell, and `ursa serve`. |
| `ursa-sql` | Ursa's SQL statements (`CREATE PROPERTY GRAPH`, `GRAPH_TABLE`, `ATTACH`, …) on top of DataFusion's parser. |
| `ursa-engine` | The SQL engine: a DataFusion session with graph plan nodes, the graph catalog, the index cache and the `.ursa` database file. |
| `ursa-core` | The CSR graph index and the kernels. Parallel with `rayon`; compiles for `wasm32` without it. |
| `ursa-io` | Edge columns to a graph index, the node-id rules, and the Parquet footer check. |
| `ursa-shell`, `ursa-server`, `ursa-viz` | The shell session shared by the CLI and the browser, `ursa serve`'s server, and the graph view. |
| `ursa-format` | A Labs prototype, not used by the engine yet: a range-readable graph index file and its snapshot table. The spec is [`design/graph-index-format.md`](design/graph-index-format.md). |
| `ursa-wasm`, `web/` | The engine compiled to WebAssembly, and Ursa Shell. |
| `datasets/` | The small sample graphs (karate, Les Misérables, …) the docs, tests and shell use. |

## Develop

```bash
cargo build --release -p ursa-cli        # target/release/ursa
cargo test --workspace                   # the Rust suites
cargo test -p ursa-cli --test docs       # every SQL example in the docs runs as shown
```

The website and docs are in [`site/`](site/) (Astro and Starlight; see [`site/README.md`](site/README.md)). The web shell is in [`web/`](web/), and the benchmark harness is in [`benchmarks/`](benchmarks/).

## License

MIT OR Apache-2.0.
