---
title: "Command line"
description: "Run SQL with ursa -c, -f and stdin, in scripts and from coding agents, and open the shell in a browser tab with ursa serve."
---

`ursa` with SQL to run runs it and exits, as `duckdb -c` does. In a terminal with nothing to run it starts [the shell](/docs/cli/shell/).

## Running SQL

The shell starts only when there is no SQL to run and the input is a terminal. These run SQL and exit:

```bash
ursa club.ursa -c "SELECT * FROM degree(karate)"   # one or more statements
ursa club.ursa -f query.sql                        # a file of SQL (or --file)
echo "SHOW GRAPHS;" | ursa club.ursa               # SQL on stdin
```

`-c` and `-f` (`--file`) may be repeated; they run in the order given. If any statement fails, `ursa` prints the error, stops, and exits with status 1. A syntax error anywhere in a `-c`, a file or stdin runs none of it.

Ctrl-C (SIGINT) cancels the run: `ursa` stops the query that is running, prints `Error: interrupted` to stderr, writes nothing more to stdout, and exits with status 130. Results that finished before it stay printed. The database is left as the last finished statement left it, and another process can open it at once. In the shell, Ctrl-C cancels the running statement, prints `Interrupted` to stderr and draws the prompt again at once.

A script may hold dot-commands too, one a line, as at the prompt and as in DuckDB:

```text
.timer on
.mode csv
SELECT count(*) AS edges FROM 'karate_edges.csv';
```

```bash
ursa -f q.sql
```

```text
edges
78
Run Time (s): real 0.004 user 0.006113 sys 0.001024
```

The timer reports, as DuckDB's does, the wall-clock time (`real`) and the CPU time the process spent in its own code (`user`) and in the operating system (`sys`). Those two add up the time of every thread, so a query that runs in parallel can use more CPU time than real time.

`.read FILE` in a script runs another script. In a script, `.quit` and `.exit` end the run there, with status 0. An unknown dot-command is an error, as a failing statement is. With `--format arrow`, the output is one Arrow stream: text a dot-command prints, such as the timer's, goes to stderr instead.

Statements that return rows always print a result, with its header even when there are no rows. Statements that return no columns, which are DDL (`CREATE`, `DROP`) and `SET`, print nothing, as in DuckDB. In `ndjson`, which has no header, a result with no rows prints nothing. A statement that fails prints nothing to stdout, not even its header, so a script never reads a header with no rows for a query that failed; the error goes to stderr. (Rows are written as they arrive, so a query that fails after its first rows have been written has written them.)

Add `--readonly` to open a database without changing it. See [the database file](/docs/database/database-file/#read-only-and-sharing).

Notices, such as a slow graph index build or an index the database could not keep, go to stderr as lines starting `ursa: `, so stdout holds only results. `--quiet` (`-q`) turns them off. See [notices](/docs/database/database-file/#notices).

## Errors

An error says what went wrong and, when it is about the query, where: it shows the line and marks the part to fix, as the Rust compiler does. The place is `<command>` for `-c`, the file's name for `-f` (and for `.read` and init files), `<stdin>` for stdin and `<shell>` at the prompt, with the line and column; in a script, the line is the script's. Any hint follows the drawing, after `=`. Some common mistakes:

A misspelled function:

```sql
SELECT lenght('Ursa');
```

```text
Error: Invalid function 'lenght'.
 --> <command>:1:8
  |
1 | SELECT lenght('Ursa');
  |        ^^^^^^
  = hint: Did you mean 'length'?
```

A column the table does not have:

```sql
SELECT src, weight FROM 'karate_edges.csv';
```

```text
Error: No field named weight.
 --> <command>:1:13
  |
1 | SELECT src, weight FROM 'karate_edges.csv';
  |             ^^^^^^
  = Valid fields are "karate_edges.csv".src, "karate_edges.csv".dst.
```

A file name without quotes:

```sql
SELECT * FROM karate_edges.csv;
```

```text
Error: table 'datafusion.karate_edges.csv' not found; to read the file karate_edges.csv, quote its path: FROM 'karate_edges.csv'
 --> <command>:1:15
  |
1 | SELECT * FROM karate_edges.csv;
  |               ^^^^^^^^^^^^^^^^
```

A syntax error, on the line it is on:

```sql
SELECT src, count(*) AS n
FROM 'karate_edges.csv'
GROUP src;
```

```text
Error: syntax error: Expected: end of statement, found: GROUP
 --> <command>:3:1
  |
3 | GROUP src;
  | ^^^^^
```

A graph function's parameter, misspelled:

```sql
CREATE PROPERTY GRAPH karate
  EDGE TABLES ('karate_edges.csv' SOURCE KEY (src) DESTINATION KEY (dst));
SELECT * FROM pagerank(karate, dampnig => 0.9);
```

```text
Error: pagerank() has no parameter 'dampnig'; did you mean 'damping'? Its parameters are: damping, max_iter, tol, weight, direction, exclude, exclude_edges, partition
 --> <command>:3:32
  |
3 | SELECT * FROM pagerank(karate, dampnig => 0.9);
  |                                ^^^^^^^
```

A path variable as a column of `GRAPH_TABLE`:

```sql
FROM GRAPH_TABLE (karate
  MATCH p = (a)-[e]->(b)
  COLUMNS (p));
```

```text
Error: in GRAPH_TABLE: 'p' is a path variable, and a path cannot be a column; use path_length(p), vertices(p), edges(p) or element_id(p)
 --> <command>:3:12
  |
3 |   COLUMNS (p));
  |            ^
```

The drawing is coloured in a terminal and plain when stderr is not one, or when `NO_COLOR` is set. An error with nothing in the query to point at, such as a file that cannot be read for want of permission, is one line, as before. The exit status is 1 either way.

With `--format json` or `--format ndjson`, a script's error is one line of JSON on stderr instead, for a program to read: `message`, and `span` when the place is known, with `source`, `line` and `column` (from 1, columns in characters), `end_line` and `end_column` (just after the last character), `start` and `end` (bytes of the `-c` text or the file) and `start_utf16` and `end_utf16`:

```bash
ursa --format json -c "SELECT src, weight FROM 'karate_edges.csv'"
```

```text
{"error":{"message":"No field named weight.\nValid fields are \"karate_edges.csv\".src, \"karate_edges.csv\".dst.","span":{"column":13,"end":18,"end_column":19,"end_line":1,"end_utf16":18,"line":1,"source":"<command>","start":12,"start_utf16":12}}}
```

## For coding agents

`ursa --skill` prints a guide to writing Ursa SQL, in Markdown: an [agent skill](https://github.com/cldixon/ursa/tree/main/skills/ursa-sql) built into the binary, so it always matches the version you run. An agent can read it before writing queries, or you can save it where your agent loads skills, for example for Claude Code:

```bash
mkdir -p ~/.claude/skills/ursa-sql
ursa --skill > ~/.claude/skills/ursa-sql/SKILL.md
```

An agent should read results as `--format json` or `--format ndjson` (see [Reading results in a program](/docs/import-export/output/#reading-results-in-a-program)): a table shows at most 40 rows, while CSV and JSON write every row.

## In a browser tab: `ursa serve`

`ursa serve` runs the same shell in a browser tab on your machine, over a local WebSocket to this native engine, with the graph view beside it:

```bash
ursa serve                 # in memory, in the current directory
ursa serve data/           # relative paths in queries are data/'s
ursa serve club.ursa       # the database, as `ursa club.ursa` opens it
```

It prints a link with a one-time token and opens it in your default browser; `--no-open` only prints it. To open it, it gives the browser a page that redirects to the link, written to a temporary directory only you can read and removed when the server stops, so the token is never on a command line, where other users of the machine could see it. A browser that cannot read the temporary directory (Firefox installed as a snap, on Ubuntu, has a /tmp of its own) shows an error: open the printed link instead. It listens on `127.0.0.1` and `::1` only, on port 4280 or the next free one (`--port N`). Ctrl+C stops it.

A directory, or a database file's own directory, is where relative paths resolve, and where the server writes: `COPY … TO`, `.output` and `.once` take a relative path under it. The shell's tab keeps what `COPY … TO 'name'` writes in the session, as [Ursa Shell](https://shell.ursagraph.dev) in the browser does (`.files` lists them).

`--read-only` writes no files, for pairing with an agent: `COPY … TO`, `INSERT INTO` a table of files, `.output`, `.once`, `ATTACH` of a database that does not exist, and anything that would change the database (opened read-only) are refused. Views and tables in memory still work.

The release binaries (the installers' and GitHub's) have the page built in. A build with `cargo install ursa-cli --features serve` has not: pass `--assets DIR`, a `web/dist` built from Ursa's repository.
