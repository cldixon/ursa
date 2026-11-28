# ursa-cli

**Graph analytics in SQL, in a single binary.** `ursa` is a SQL engine for graphs, in the spirit of DuckDB. It reads Parquet, CSV, JSON/NDJSON and Arrow files where they are, on your disk or in object storage, and runs graph algorithms and SQL/PGQ pattern matching over them in SQL. There is no server and no load step. An edge table is a graph.

Website and docs: <https://ursagraph.dev>. Try it in your browser with [Ursa Shell](https://shell.ursagraph.dev).

## Install

On Linux or macOS, the install script downloads the prebuilt binary and verifies its SHA-256 checksum:

```bash
curl -fsSL https://ursagraph.dev/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://ursagraph.dev/install.ps1 | iex
```

Or build it with Cargo:

```bash
cargo install ursa-cli
```

The binary is called `ursa`. The prebuilt binaries for Linux, macOS and Windows are also on the [releases page](https://github.com/cldixon/ursa/releases), with a SHA-256 checksum for each.

## A first query

```bash
curl -LO https://raw.githubusercontent.com/cldixon/ursa/main/python/ursa/datasets/data/karate_edges.csv
ursa club.ursa
```

```sql
CREATE VIEW ties AS SELECT * FROM 'karate_edges.csv';
CREATE PROPERTY GRAPH karate
  EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));
```

```sql
SELECT id, round(pagerank, 4) AS pagerank
FROM pagerank(karate, direction => 'both')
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

Graphs are defined with SQL/PGQ's `CREATE PROPERTY GRAPH`. Algorithms and traversals are table functions with named parameters, and `SELECT * FROM ursa_functions()` lists them all. `GRAPH_TABLE` matches patterns and paths of any length, and DuckPGQ graph definitions and queries run as written. A `.ursa` database file keeps your views, graphs and the graph indexes Ursa builds, so the next session starts where you left off.

## Scripts, programs and agents

`ursa -c "<sql>"`, `ursa -f script.sql` and SQL on stdin run and then exit. As in DuckDB, a script may use the shell's dot-commands (`.mode`, `.timer on`, `.read`). `--format json` writes results for a program to read. `ursa --skill` prints a guide to writing Ursa SQL for coding agents. `ursa --help` ends with suggestions for where to start.

## `ursa serve`

`ursa serve [club.ursa | DIR]` opens the shell in a browser tab on your machine, over a local WebSocket to the native engine, with the graph view beside it.

It prints a link with a one-time token and opens that link in your default browser; `--no-open` only prints it. To keep the token off the command line, where other users of the machine could see it, the browser opens a redirect page from a private temporary directory. Ctrl+C stops the server.

What you pass decides how the session starts:
- **A database file** opens it the way `ursa club.ursa` does, and relative paths in queries resolve against its directory.
- **A directory** becomes the session's root.
- **Neither** runs the session in memory, in the current directory.

Two options change how it runs:
- `--port N` picks the port. The default is 4280, or the next free port.
- `--read-only` writes no files, so it can be paired with an agent.

The release binaries (from the installers and from GitHub) have the page built in. `cargo install ursa-cli --features serve` builds `ursa serve` without the page; pass `--assets DIR`, a `web/dist` from Ursa's repository built with `bun run build`.

## More

The engine is built on [Apache DataFusion](https://datafusion.apache.org/). Ursa is pre-1.0, so the SQL may still change between minor versions.

- Documentation: <https://ursagraph.dev/docs/>
- Changelog: <https://github.com/cldixon/ursa/blob/main/CHANGELOG.md>
- Source: <https://github.com/cldixon/ursa>

Licensed under either of MIT or Apache-2.0, at your option.
