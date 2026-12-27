---
title: Files and storage
description: Read and write Parquet, CSV and JSON files, local or in object storage, choose an output format, and keep your work in a .ursa database file.
---

Ursa reads files where they are: a file is a table. This page covers reading and writing files, files in S3, GCS and Azure, the formats `ursa` prints, and the `.ursa` database file that keeps your work between sessions.

## Read a file

Name a file in `FROM`, with its path or URL in quotes. A relative path is relative to the current directory. The format comes from the extension:

| Extension                        | Format                                    |
| -------------------------------- | ----------------------------------------- |
| `.parquet`                       | Parquet                                   |
| `.csv`                           | CSV, with a header line                   |
| `.json`, `.jsonl`, `.ndjson`     | JSON, one object per line (NDJSON)        |
| `.arrow`                         | Arrow IPC                                 |

```sql
SELECT count(*) AS ties FROM 'karate_edges.csv';
```

```text
┌───────┐
│ ties  │
│ Int64 │
├───────┤
│    78 │
└───────┘
```

CSV and JSON files may be compressed: `.csv.gz`, `.jsonl.zst`, and `.bz2` and `.xz` too. A directory or a glob (`'edges/*.parquet'`) reads every file in it, and a `year=2024/` directory becomes a `year` column. So does a list of files, or one file, whose paths have the same `key=value` directories, as in DuckDB; see [partition columns](#partition-columns). To use a file in several queries, name it as a view:

```sql
CREATE VIEW ties AS SELECT * FROM 'karate_edges.csv';
```

A view reads the file each time a query uses it, so it always sees the file's current contents.

### read_parquet, read_csv and read_json

`read_parquet`, `read_csv` and `read_json` read a file in the format they name, whatever its extension, with options, as in DuckDB. They take a path, a glob, a directory, a URL, or a list of them:

```sql
SELECT count(*) AS ties FROM read_csv('karate_edges.csv', header => true, delim => ',');
```

```text
┌───────┐
│ ties  │
│ Int64 │
├───────┤
│    78 │
└───────┘
```

| Function       | Options |
| -------------- | ------- |
| `read_parquet` | none |
| `read_csv`     | `header` (`true` or `false`), `delim` (one character), `quote` (one character, or `''` for no quoting), `types`, `columns`, `names`, `all_varchar`, `nullstr`, `skip`, `compression` |
| `read_json`    | `compression`; `format`: `'newline_delimited'` (the default) or `'array'`, for a file that holds one JSON array of objects |

`compression` is `'auto'` (from the extension, the default), `'none'`, `'gzip'`, `'bzip2'`, `'xz'` or `'zstd'`. Options are named with `=>`, or with `=` as DuckDB writes them.

`read_csv` infers each column's type from the first rows. `types` gives the types of the columns you name, and `columns` names every column with its type, in the file's order. With `columns`, a header line is skipped; for a file without one, add `header => false`. Codes with leading zeros stay as they are when read as text:

<!-- skip -->
```sql
SELECT * FROM read_csv('counties.csv', types => {'fips': 'VARCHAR'});
SELECT * FROM read_csv('edges.txt', header => false, delim => '|',
                       columns => {'src': 'BIGINT', 'dst': 'BIGINT'});
```

A header that names one column twice cannot be read as it is: name the columns with `columns`.

A file without a header gets DuckDB's names: `column0`, `column1` and so on, or `column00` to `column11` when it has twelve columns, so that the names sort in the file's order. `names` gives your own to the first columns and leaves the types inferred. `all_varchar => true` reads every column as text. `nullstr` is the text, or the list of texts, that the file writes for NULL. `skip` is the number of lines before the data, a title or a note; a header, if there is one, is the line after them. `skip` does not read compressed files yet.

<!-- skip -->
```sql
SELECT * FROM read_csv('routes.dat', header => false, names => ['airline', 'airline_id', 'src'],
                       nullstr => '\N');
SELECT * FROM read_csv('report.csv', skip => 2, nullstr => ['NA', '-']);
```

Each also takes `hive_partitioning` (`true` or `false`), described next.

### Partition columns

A dataset split into `key=value` directories, one per month say, gets a column for each key. That works for a directory or glob, and for a list of files, which is the only way to read such a dataset over HTTPS, since a web server cannot be listed:

<!-- skip -->
```sql
SELECT year, month, sum(passengers) AS passengers
FROM read_parquet([
  'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=08/data.parquet',
  'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=09/data.parquet'
])
GROUP BY ALL ORDER BY month;
```

Every file must have the same keys in the same order. The values are strings, typed as DataFusion types a directory's, so `WHERE year = 2026` and `WHERE month = '09'` both work, and a filter on the partition columns alone skips the files it rules out before reading them. A file that has a column of the same name keeps its own column, as in DuckDB. `hive_partitioning => false` turns partition columns off, for a directory too; `hive_partitioning => true` makes a list without matching `key=value` directories an error.

## Write a file with COPY

`COPY … TO` writes a query's rows to a file, in the format its extension names, and prints how many rows it wrote:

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

`STORED AS CSV` (or `PARQUET`, `JSON`, `ARROW`) names the format when the extension does not. DuckDB's option list works too: `COPY … TO 'ties.txt' (FORMAT csv, HEADER false, DELIMITER '|')`.

In a JSON file, every row has every column, with `null` for a null, as in DuckDB.

In [Ursa Shell](https://shell.ursagraph.dev) in the browser, which has no disk, `COPY … TO 'ties.parquet'` keeps the file in the session: `FROM 'ties.parquet'` reads it and `.files` lists it, until the page is closed.

:::tip[Convert large CSV files to Parquet once]
A view over a CSV or JSON file parses all of it again for every query that reads it. Parquet is much faster to read, and a query reads only the columns it needs. Convert the file once and define the view over the Parquet file:

```sql
COPY (FROM 'karate_nodes.csv') TO 'karate_nodes.parquet';
CREATE VIEW members AS SELECT * FROM 'karate_nodes.parquet';
```
:::

## Object storage

Anything that works with a local path works with an `s3://`, `gs://`, `az://` or `https://` URL:

<!-- skip -->
```sql
CREATE VIEW follows AS
  SELECT * FROM 's3://my-bucket/social/follows/*.parquet';

CREATE PROPERTY GRAPH social
  EDGE TABLES (follows SOURCE KEY (follower) DESTINATION KEY (followee));

SELECT * FROM pagerank(social) ORDER BY pagerank DESC LIMIT 10;
```

Ursa reads only the columns a query needs, and stores the graph index in the database file, so the second query does not read the edges again.

Ursa finds credentials where each cloud's own tools do, and uses the first place that has them. Nothing is stored in the database file.

**S3**, in this order:

1. `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, plus `AWS_SESSION_TOKEN` for temporary credentials.
2. An AWS profile in `~/.aws/credentials` and `~/.aws/config`: the one `AWS_PROFILE` names, or `default`. It can hold access keys, an SSO login (run `aws sso login` first), a role to assume, or a `credential_process`.
3. Web identity (`AWS_WEB_IDENTITY_TOKEN_FILE` and `AWS_ROLE_ARN`, as on EKS), container credentials (as on ECS), or the EC2 instance's role.

```bash
AWS_PROFILE=analytics ursa -c "SELECT count(*) FROM 's3://my-bucket/follows/*.parquet'"
```

The region comes from `AWS_REGION` or `AWS_DEFAULT_REGION`, or else Ursa asks S3 where the bucket is. For an S3-compatible store (MinIO, R2), set `AWS_ENDPOINT`. For a public bucket, set `AWS_SKIP_SIGNATURE=true`.

**Google Cloud Storage**: a service account key (`GOOGLE_SERVICE_ACCOUNT`, or its JSON in `GOOGLE_SERVICE_ACCOUNT_KEY`), application default credentials (`gcloud auth application-default login`), or the instance's service account.

**Azure Blob Storage**: set `AZURE_STORAGE_ACCOUNT_NAME`, then an account key (`AZURE_STORAGE_ACCOUNT_KEY`), workload identity, a service principal, a SAS token, the Azure CLI's login (`AZURE_USE_AZURE_CLI=true`), or a managed identity.

**HTTPS** URLs are read without credentials.

### The local cache

Over object storage, each round trip costs more than the work a query does on the data. So Ursa keeps what it reads from a remote file on the local disk: the file's size and ETag, and the byte ranges a query read, in 1 MiB blocks. The next query, or the next `ursa` process, reads them from disk:

| Reading 12 monthly Parquet files from `https://data.ursagraph.dev` | Before | Now, first run | Now, again |
| --- | --- | --- | --- |
| `usecases/airlines/remote.sql` (graph, PageRank, betweenness) | 16.2 s | 1.6 s | 0.25 s |

A file's size and ETag are trusted for `ursa.remote_metadata_ttl` seconds (300 by default), then asked again. Data blocks are kept under the ETag, so a file that changed is read again, never mixed with its old bytes; if it changes during a query, the query stops with an error that names it. These settings control the cache:

| Setting | Default | What it does |
| --- | --- | --- |
| `ursa.remote_cache` | `true` | `false` reads every remote file from the store, as before. |
| `ursa.remote_cache_limit` | `2GiB` | The most data the cache keeps; past it, the least recently used blocks are removed. |
| `ursa.remote_metadata_ttl` | `300` | Seconds to trust a file's size and ETag; `0` asks once per statement. |

The cache lives in `URSA_CACHE_DIR` if it is set, else in `ursa/remote` under your cache directory (`~/.cache` on Linux, `~/Library/Caches` on macOS, `%LOCALAPPDATA%` on Windows). Deleting it is always safe. Local files are never cached.

The Ursa Shell in a browser has no disk to keep a cache on, so these settings do nothing there. It keeps remote files of up to 8 MiB in memory instead, 128 MiB at most, until the page is closed, and asks for each file's size and ETag once per statement, so a file that changed is read again.

## Output formats

The shell prints tables. `--format` sets the format on the command line, and `.mode` in the shell or a script: `table` (the default), `csv`, `tsv`, `json`, `ndjson`, `markdown`, `line` and `arrow`. DuckDB's names `duckbox`, `box` and `jsonlines` work too.

```bash
ursa club.ursa --format json -c "SELECT * FROM degree(karate) ORDER BY id LIMIT 2"
```

```text
[{"id":0,"degree":16},{"id":1,"degree":8}]
```

A table shows at most 40 rows. The other formats write every row and never cut a value.

- **For a program, or an agent,** read `json` or `ndjson`. Every row object has every column, with `null` for a null; a list is a JSON array and a struct a JSON object.
- **For files and spreadsheets,** `csv` and `tsv` write as DuckDB does. `.headers off` leaves out the header row.
- **To paste into an issue or a document,** `markdown` writes a Markdown table.
- **For a wide row,** `line` writes one `column = value` line per column.
- **For another program,** `--format arrow` writes an Arrow IPC stream. It works only with `-c` or `-f`, for one query that returns rows.

A script can hold dot-commands, one a line, as at the prompt:

```text
.mode csv
SELECT count(*) AS edges FROM 'karate_edges.csv';
```

```bash
ursa -f q.sql
```

```text
edges
78
```

Errors go to stderr, and so do notices (lines starting `ursa: `), so stdout holds only results. With `--format json` or `ndjson`, an error is one line of JSON on stderr, for a program to read.

## The database file

A `.ursa` file is a database. It keeps two things between sessions: the views, external tables and graphs you define, and the graph indexes Ursa builds from them. Name the file when you start `ursa`:

```bash
ursa club.ursa                          # the shell
ursa club.ursa -c "SHOW GRAPHS"         # one command
```

The file is created if it does not exist, and its name must end in `.ursa`. Without a file, `ursa` runs in memory and keeps nothing. In an in-memory session that has not defined anything yet, `ATTACH 'club.ursa'` (or the shell's `.open`) opens one.

Next to the file, Ursa keeps a folder named after it, `club.ursa.d/`, with the stored graph indexes and the lock that keeps a second writer out. Leave it beside the file: move or copy the two together. Deleting the folder loses nothing but the indexes, which the next query builds again.

The file stores statements, not rows. Opening the database runs them again, so a view over a file always reads the file's current contents. A relative path in a view is stored relative to the database's directory, not the directory you ran `ursa` in, so the database opens the same files from anywhere. `DROP` removes an object's statement, and `CREATE OR REPLACE` replaces it. Statements that create tables with data, or change them, are refused in a database session.

### Stored graph indexes

The first query over a graph builds its index: the graph's edges, laid out for the algorithms. Ursa writes it next to the database, and later queries, in this process or another, load it instead of building it again. An index is stored under a key made from the plan that produces the edges and the identity of every file it reads (its location, size and modification time). So:

- if a source file changes, Ursa builds a new index;
- a weight is not part of the key, so trying several weightings reuses one index;
- a database moved together with its data still finds its indexes.

Edges that are not read from files, such as an in-memory table, have no stable key. Their index is built once per session and not stored.

### Read-only and sharing

One process at a time may have a database open for writing. A second one waits two seconds, then fails with an error that names the process that has it. `--readonly` opens a database without taking that lock, to query it meanwhile. It refuses any statement that defines or drops something:

```bash
ursa club.ursa --readonly -c "SELECT * FROM degree(karate) LIMIT 3"
```
