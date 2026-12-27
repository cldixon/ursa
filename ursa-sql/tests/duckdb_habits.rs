//! DuckDB and DuckPGQ habits (#417): the forms Ursa now accepts, and the
//! refusals that say what to write instead. Each input here failed before,
//! with a parser error or a message that did not name the fix.

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<String> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
    }
    Ok(pretty_format_batches(&batches).unwrap().to_string())
}

async fn ok(ctx: &SessionContext, sql: &str) -> String {
    run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)))
}

async fn err(ctx: &SessionContext, sql: &str) -> String {
    match run(ctx, sql).await {
        Ok(table) => panic!("{sql} should fail; it gave\n{table}"),
        Err(e) => ursa_engine::user_message(&e),
    }
}

/// `sql` and `expected` print the same table, of at least one row.
async fn same(ctx: &SessionContext, sql: &str, expected: &str) {
    let (got, want) = (ok(ctx, sql).await, ok(ctx, expected).await);
    assert_eq!(got, want, "{sql}");
    assert!(got.lines().count() > 4, "no rows: {sql}\n{got}");
}

fn karate() -> &'static str {
    concat!(env!("CARGO_MANIFEST_DIR"), "/../datasets/karate_edges.csv")
}

/// DuckPGQ's canonical graph (#410), and a graph of one edge table.
async fn graphs() -> SessionContext {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        &format!(
            "CREATE TABLE Student AS SELECT * FROM (VALUES (0,'Daniel'),(1,'Tavneet'),(2,'Gabor'),(3,'Peter'),(4,'David')) t(id, name);
             CREATE TABLE know AS SELECT * FROM (VALUES (0,1,10),(0,2,11),(0,3,12),(3,0,13),(1,2,14),(1,3,15),(2,3,16),(4,3,17)) t(src, dst, createDate);
             CREATE TABLE School AS SELECT * FROM (VALUES ('VU',0,0),('UVA',1,0)) t(school_name, school_id, school_kind);
             CREATE TABLE StudyAt AS SELECT * FROM (VALUES (0,0),(1,0),(2,1),(3,1),(4,1)) t(personId, schoolId);
             CREATE PROPERTY GRAPH pg
               VERTEX TABLES (Student PROPERTIES (id, name) LABEL Person, School LABEL School)
               EDGE TABLES (
                 know SOURCE KEY (src) REFERENCES Student (id) DESTINATION KEY (dst) REFERENCES Student (id)
                      PROPERTIES (createDate) LABEL Knows,
                 studyAt SOURCE KEY (personId) REFERENCES Student (id) DESTINATION KEY (schoolId) REFERENCES School (school_id));
             CREATE VIEW e AS FROM '{}';
             CREATE PROPERTY GRAPH k EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst));",
            karate()
        ),
    )
    .await;
    ctx
}

/// Part 1: a FROM-first query under DESCRIBE, EXPLAIN, CREATE VIEW and COPY.
#[tokio::test]
async fn from_first_under_describe_explain_view_and_copy() {
    let ctx = graphs().await;
    same(
        &ctx,
        "DESCRIBE FROM Student",
        "DESCRIBE SELECT * FROM Student",
    )
    .await;
    same(
        &ctx,
        &format!("DESCRIBE FROM '{}'", karate()),
        &format!("DESCRIBE '{}'", karate()),
    )
    .await;
    let explain = ok(&ctx, "EXPLAIN FROM Student").await;
    assert!(explain.contains("projection=[id, name]"), "{explain}");
    ok(&ctx, "CREATE VIEW v AS FROM Student WHERE id < 2").await;
    same(
        &ctx,
        "SELECT * FROM v",
        "SELECT * FROM Student WHERE id < 2",
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("s.csv").display().to_string();
    ok(&ctx, &format!("COPY (FROM Student) TO '{out}'")).await;
    same(
        &ctx,
        &format!("SELECT * FROM '{out}' ORDER BY id"),
        "SELECT * FROM Student ORDER BY id",
    )
    .await;
}

/// `COPY … TO 'f' (FORMAT x, HEADER, DELIMITER …, COMPRESSION …)`, and
/// `WITH (…)`, as DuckDB and PostgreSQL write it.
#[tokio::test]
async fn copy_takes_duckdbs_options() {
    let ctx = graphs().await;
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).display().to_string();

    // FORMAT names the format whatever the extension; COMPRESSION zstd gets
    // a level for Parquet.
    let p = path("out.data");
    ok(
        &ctx,
        &format!("COPY (FROM Student) TO '{p}' (FORMAT parquet, COMPRESSION zstd)"),
    )
    .await;
    same(
        &ctx,
        &format!("SELECT * FROM read_parquet('{p}') ORDER BY id"),
        "SELECT * FROM Student ORDER BY id",
    )
    .await;

    // HEADER false and DELIMITER '|'.
    let c = path("out.csv");
    ok(
        &ctx,
        &format!("COPY Student TO '{c}' (HEADER false, DELIMITER '|')"),
    )
    .await;
    let text = std::fs::read_to_string(&c).unwrap();
    assert!(text.lines().all(|l| l.contains('|')), "{text}");
    assert!(!text.contains("name"), "no header: {text}");

    // WITH (…), a bare HEADER, SEP and gzip.
    let g = path("out.csv.gz");
    ok(
        &ctx,
        &format!("COPY Student TO '{g}' WITH (FORMAT csv, HEADER, SEP ';', COMPRESSION gzip)"),
    )
    .await;
    same(
        &ctx,
        &format!("SELECT * FROM read_csv('{g}', delim = ';') ORDER BY id"),
        "SELECT * FROM Student ORDER BY id",
    )
    .await;

    // DataFusion's own form is unchanged.
    let d = path("df.parquet");
    ok(
        &ctx,
        &format!(
            "COPY Student TO '{d}' STORED AS PARQUET OPTIONS ('format.compression' 'zstd(1)')"
        ),
    )
    .await;

    // The rest are refused by name.
    let m = err(
        &ctx,
        &format!(
            "COPY Student TO '{}' (FORMAT parquet, ROW_GROUP_SIZE 1000)",
            path("x.parquet")
        ),
    )
    .await;
    assert!(
        m.starts_with(
            "the COPY option ROW_GROUP_SIZE is not supported; Ursa maps DuckDB's FORMAT, HEADER"
        ),
        "{m}"
    );
    // An option whose value is a list is refused by name too.
    let m = err(
        &ctx,
        &format!(
            "COPY Student TO '{}' (FORMAT csv, PARTITION_BY (id, name))",
            path("x")
        ),
    )
    .await;
    assert!(
        m.starts_with("the COPY option PARTITION_BY is not supported"),
        "{m}"
    );
    let m = err(
        &ctx,
        &format!("COPY Student TO '{}' (FORMAT)", path("x.parquet")),
    )
    .await;
    assert_eq!(m, "the COPY option FORMAT needs a value");
    let m = err(
        &ctx,
        &format!("COPY Student TO '{}' (HEADER maybe)", path("x.csv")),
    )
    .await;
    assert!(m.contains("HEADER is true or false"), "{m}");
    let m = err(
        &ctx,
        &format!(
            "COPY Student TO '{}' (FORMAT csv) STORED AS CSV",
            path("x.csv")
        ),
    )
    .await;
    assert!(
        m.contains("Expected: end of statement or ;, found: STORED at Line: 1"),
        "{m}"
    );
}

#[tokio::test]
async fn set_threads_and_other_duckdb_settings() {
    let ctx = ursa_engine::new_session();
    ok(&ctx, "SET threads = 3").await;
    let shown = ok(&ctx, "SHOW datafusion.execution.target_partitions").await;
    assert!(shown.contains("| 3 "), "{shown}");
    ok(&ctx, "SET threads TO 2").await;
    let shown = ok(&ctx, "SHOW datafusion.execution.target_partitions").await;
    assert!(shown.contains("| 2 "), "{shown}");

    let m = err(&ctx, "SET memory_limit = '1GB'").await;
    assert!(
        m.starts_with(
            "memory_limit is not a setting: Ursa's settings start with ursa. or datafusion., and \
             SHOW ALL lists them; DuckDB's memory_limit is datafusion.runtime.memory_limit"
        ),
        "{m}"
    );
    let m = err(&ctx, "SET enable_progress_bar = true").await;
    assert_eq!(
        m,
        "enable_progress_bar is not a setting: Ursa's settings start with ursa. or datafusion., \
         and SHOW ALL lists them"
    );
}

/// `FROM karate_edges.csv`, unquoted, is schema `karate_edges`, table `csv`.
#[tokio::test]
async fn an_unquoted_file_name_says_to_quote_it() {
    let ctx = ursa_engine::new_session();
    for (sql, path) in [
        ("FROM karate_edges.csv", "karate_edges.csv"),
        (
            "SELECT count(*) FROM data.edges.parquet",
            "data.edges.parquet",
        ),
        ("COPY karate_edges.csv TO 'x.parquet'", "karate_edges.csv"),
    ] {
        let m = err(&ctx, sql).await;
        assert!(
            m.ends_with(&format!(
                " not found; to read the file {path}, quote its path: FROM '{path}'"
            )),
            "{sql}: {m}"
        );
    }
    // A missing two-part table that is not a file name keeps DataFusion's
    // message.
    assert_eq!(
        err(&ctx, "FROM nowhere.t").await,
        "table 'datafusion.nowhere.t' not found"
    );
}

/// `SELECT pagerank(g)`, and every other graph function called as a scalar.
#[tokio::test]
async fn a_graph_function_called_as_a_scalar_is_a_table_function() {
    let ctx = graphs().await;
    assert_eq!(
        err(&ctx, "SELECT pagerank(k)").await,
        "pagerank is a table function, not a scalar one: call it in FROM, as in SELECT * FROM \
         pagerank(k)"
    );
    let mut names: Vec<String> = ursa_engine::graph::functions::names()
        .map(str::to_string)
        .collect();
    names.push("ursa_functions".into());
    for name in names {
        let m = err(&ctx, &format!("SELECT 1 AS one, {name}(k) AS x")).await;
        assert_eq!(
            m,
            format!(
                "{name} is a table function, not a scalar one: call it in FROM, as in SELECT * \
                 FROM {name}(k)"
            ),
        );
    }
    // Other unknown functions keep DataFusion's message.
    let m = err(&ctx, "SELECT nosuchfunction(1)").await;
    assert!(m.starts_with("Invalid function 'nosuchfunction'"), "{m}");
}

/// `SELECT id, pagerank FROM k.nodes` (#300).
#[tokio::test]
async fn a_graph_function_named_as_a_column_says_to_join_it() {
    let ctx = graphs().await;
    let m = err(&ctx, "SELECT id, pagerank FROM k.nodes").await;
    assert!(
        m.ends_with(
            "\npagerank is a graph function, not a column: join its rows on id, as in SELECT * \
             FROM k.nodes JOIN pagerank(k) USING (id)"
        ),
        "{m}"
    );
    // On a vertex table of a graph, the call names the pair, as DuckPGQ's
    // does (#300).
    let m = err(&ctx, "SELECT degree FROM Student").await;
    assert!(
        m.ends_with(
            "join its rows on id, as in SELECT * FROM student JOIN degree(pg, student, know) \
             USING (id)"
        ),
        "{m}"
    );
    // On any other table, the general form.
    let m = err(&ctx, "SELECT degree FROM School s").await;
    assert!(
        m.ends_with("join its rows on id, as in SELECT * FROM t JOIN degree(g) USING (id)"),
        "{m}"
    );
    // Not for other missing columns.
    let m = err(&ctx, "SELECT nosuchcolumn FROM k.nodes").await;
    assert!(!m.contains("graph function"), "{m}");
}

#[tokio::test]
async fn drop_show_summarize_and_alter_graph() {
    let ctx = graphs().await;
    same(&ctx, "SHOW PROPERTY GRAPHS", "SHOW GRAPHS").await;

    // SUMMARIZE PROPERTY GRAPH: DuckPGQ's row per vertex and edge table, as
    // a statement, a subquery or its table function.
    same(
        &ctx,
        "SUMMARIZE PROPERTY GRAPH k",
        "SELECT * FROM summarize_property_graph('k')",
    )
    .await;
    same(
        &ctx,
        "summarize graph k",
        "SELECT * FROM (SUMMARIZE PROPERTY GRAPH k)",
    )
    .await;
    same(
        &ctx,
        "SELECT table_name, is_vertex_table, edge_count FROM (SUMMARIZE PROPERTY GRAPH pg) \
         WHERE NOT is_vertex_table ORDER BY table_name",
        "SELECT * FROM (VALUES ('know', false, 8), ('studyAt', false, 5)) \
         t(table_name, is_vertex_table, edge_count)",
    )
    .await;
    assert_eq!(
        err(&ctx, "SELECT * FROM summarize_property_graph('nope')").await,
        "graph 'nope' does not exist; SHOW GRAPHS lists the graphs"
    );
    // SUMMARIZE of a table is still refused.
    let m = err(&ctx, "SUMMARIZE Student").await;
    assert!(m.starts_with("SUMMARIZE is not supported;"), "{m}");

    let m = err(&ctx, "ALTER PROPERTY GRAPH pg ADD VERTEX TABLES (x)").await;
    assert_eq!(
        m,
        "ALTER PROPERTY GRAPH is not supported; use CREATE OR REPLACE PROPERTY GRAPH with the \
         whole new definition"
    );
    assert_eq!(err(&ctx, "alter graph pg drop edge tables (know)").await, m);

    // DROP GRAPH, as SHOW GRAPHS and DESCRIBE GRAPH, leaves out PROPERTY.
    ok(&ctx, "DROP GRAPH k").await;
    ok(&ctx, "DROP GRAPH IF EXISTS k").await;
    let shown = ok(&ctx, "SHOW GRAPHS").await;
    assert!(!shown.contains("| k "), "{shown}");
    assert!(err(&ctx, "DROP GRAPH k").await.contains("k"));
}

/// `SHOW 'file'` is `DESCRIBE 'file'`, as in DuckDB.
#[tokio::test]
async fn show_a_file_describes_it() {
    let ctx = ursa_engine::new_session();
    same(
        &ctx,
        &format!("SHOW '{}'", karate()),
        &format!("DESCRIBE '{}'", karate()),
    )
    .await;
}

#[tokio::test]
async fn order_by_all() {
    let ctx = graphs().await;
    same(
        &ctx,
        "SELECT src, count(*) AS n FROM e GROUP BY ALL ORDER BY ALL DESC LIMIT 5",
        "SELECT src, count(*) AS n FROM e GROUP BY src ORDER BY 1 DESC, 2 DESC LIMIT 5",
    )
    .await;
    same(
        &ctx,
        "SELECT name, id FROM Student ORDER BY ALL",
        "SELECT name, id FROM Student ORDER BY name, id",
    )
    .await;
    // A column named `all` is still ordered by.
    same(
        &ctx,
        "SELECT x FROM (VALUES (2, 1), (1, 2)) t(x, \"all\") ORDER BY all",
        "SELECT x FROM (VALUES (2), (1)) t(x)",
    )
    .await;
    // After SELECT *, the hint.
    let m = err(&ctx, "SELECT * FROM Student ORDER BY ALL").await;
    assert!(
        m.ends_with(
            "ORDER BY ALL is supported only where the SELECT list names its columns; after \
             SELECT *, name the columns or their positions: ORDER BY 1, 2, …"
        ),
        "{m}"
    );
}

#[tokio::test]
async fn create_temp_table_and_view() {
    let ctx = ursa_engine::new_session();
    ok(&ctx, "CREATE TEMP TABLE t AS SELECT 1 AS x").await;
    ok(&ctx, "CREATE TEMPORARY VIEW v AS SELECT x + 1 AS y FROM t").await;
    same(&ctx, "SELECT * FROM v", "SELECT 2 AS y").await;
}

/// Part 4: DuckDB's names for DataFusion's functions.
#[tokio::test]
async fn duckdb_function_names() {
    let ctx = graphs().await;
    same(
        &ctx,
        "SELECT list_value(1, 2, 3) AS l",
        "SELECT make_array(1, 2, 3) AS l",
    )
    .await;
    same(
        &ctx,
        "SELECT strftime(TIMESTAMP '2024-03-05 10:11:12', '%Y-%m-%d %H') AS a, \
                strftime('%d/%m', DATE '2024-03-05') AS b",
        "SELECT '2024-03-05 10' AS a, '05/03' AS b",
    )
    .await;
    same(
        &ctx,
        "SELECT epoch_ms(1700000000000) AS t, epoch_ms(TIMESTAMP '2023-11-14 22:13:20') AS ms, \
                epoch_ms(DATE '1970-01-02') AS d",
        "SELECT arrow_cast(TIMESTAMP '2023-11-14 22:13:20', 'Timestamp(Millisecond, None)') AS t, \
                1700000000000 AS ms, 86400000 AS d",
    )
    .await;
    same(
        &ctx,
        "SELECT arg_max(name, id) AS oldest, arg_min(name, id) AS first FROM Student",
        "SELECT 'David' AS oldest, 'Daniel' AS first",
    )
    .await;
    // Grouped, filtered, and rows with a NULL skipped.
    same(
        &ctx,
        "SELECT k, arg_max(x, y) AS a, arg_min(x, y) FILTER (WHERE y > 1) AS b \
         FROM (VALUES (1, 'a', 1), (1, 'b', 3), (1, NULL, 9), (1, 'c', NULL), (2, 'd', 5)) t(k, x, y) \
         GROUP BY k ORDER BY k",
        "SELECT * FROM (VALUES (1, 'b', 'b'), (2, 'd', 'd')) t(k, a, b)",
    )
    .await;
    let m = err(&ctx, "SELECT strftime(1, '%Y')").await;
    assert!(
        m.contains("strftime takes a date or timestamp and a format string"),
        "{m}"
    );
    let m = err(&ctx, "SELECT arg_max(src, dst) OVER () FROM e").await;
    assert!(
        m.contains("arg_max(x, y) is an aggregate, not a window function"),
        "{m}"
    );
}

/// URSA-24: a table or table function that is not there, named close to one
/// that is, suggests it; a short name suggests nothing.
#[tokio::test]
async fn a_close_table_or_table_function_is_suggested() {
    let ctx = ursa_engine::new_session();
    ok(&ctx, "CREATE VIEW karate_edges AS SELECT 1 AS src").await;
    assert_eq!(
        err(&ctx, "SELECT * FROM karate_edgs").await,
        "table 'datafusion.public.karate_edgs' not found; did you mean 'karate_edges'?"
    );
    assert_eq!(
        err(&ctx, "SELECT * FROM generate_seris(1, 3)").await,
        "table function 'generate_seris' not found; did you mean 'generate_series'?"
    );
    ok(&ctx, "CREATE VIEW v AS SELECT 1 AS x").await;
    assert_eq!(
        err(&ctx, "SELECT * FROM t").await,
        "table 'datafusion.public.t' not found"
    );
}

/// URSA-24: a DuckDB function DataFusion has under another name says what to
/// write, in place of DataFusion's guess by spelling (`len` got `ln`).
#[tokio::test]
async fn a_duckdb_function_says_what_to_write() {
    let ctx = ursa_engine::new_session();
    assert_eq!(
        err(&ctx, "SELECT LEN('Ursa')").await,
        "Invalid function 'len'.\nhint: use length (cardinality for a list) instead"
    );
    assert_eq!(
        err(&ctx, "SELECT group_concat(x) FROM (VALUES ('a')) t(x)").await,
        "Invalid function 'group_concat'.\nhint: use string_agg instead"
    );
    // A misspelling still gets DataFusion's suggestion.
    let m = err(&ctx, "SELECT lenght('Ursa')").await;
    assert!(m.contains("Did you mean 'length'?"), "{m}");
}

/// URSA-216: `top`, and other words sqlparser reserves and DuckDB does not,
/// name a column without quotes, anywhere in the list.
#[tokio::test]
async fn a_column_called_top_needs_no_quotes() {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        "CREATE VIEW w AS SELECT 1 AS id, 2 AS top, 3 AS view, 4 AS sort, 5 AS cluster",
    )
    .await;
    let expected = "SELECT 1 AS id, 2 AS top, 3 AS view, 4 AS sort, 5 AS cluster";
    same(&ctx, "SELECT id, top, view, sort, cluster FROM w", expected).await;
    same(
        &ctx,
        "SELECT id, w.top, w.view, sort, cluster, FROM w",
        expected,
    )
    .await;
    let expected = "SELECT 2 AS top, 1 AS id";
    same(
        &ctx,
        "SELECT top, id FROM w WHERE top = 2 ORDER BY top",
        expected,
    )
    .await;
    same(&ctx, "SELECT DISTINCT TOP, id FROM w", expected).await;
    same(
        &ctx,
        "SELECT * FROM (SELECT top, max(id) AS id FROM w GROUP BY top)",
        expected,
    )
    .await;
}

/// URSA-216: `//` divides whole numbers as DuckDB does, truncating toward
/// zero, and is `/` for the others.
#[tokio::test]
async fn integer_division() {
    let ctx = ursa_engine::new_session();
    same(
        &ctx,
        "SELECT 7 // 2 AS a, -7 // 2 AS b, 7 // -2 AS c, -7 // -2 AS d, 7 // NULL AS e, \
                2 + 7 // 2 * 2 AS f, 7.5 // 2 AS g",
        "SELECT 3 AS a, -3 AS b, -3 AS c, 3 AS d, CAST(NULL AS BIGINT) AS e, \
                8 AS f, 3.75 AS g",
    )
    .await;
    same(
        &ctx,
        "SELECT sum(x // 10) AS s FROM (VALUES (9), (19), (-25)) t(x)",
        "SELECT -1 AS s",
    )
    .await;
    let m = err(&ctx, "SELECT 7 // 0").await;
    assert!(m.contains("Divide by zero"), "{m}");
}

/// URSA-216: DuckDB's functions of one date part. Expected values from
/// DuckDB 2.0.1.
#[tokio::test]
async fn date_part_functions() {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        "CREATE TABLE t AS SELECT TIMESTAMP '2024-12-30 13:45:56.789123' AS x, \
         DATE '2023-01-01' AS d, TIME '01:02:03.456' AS tm",
    )
    .await;
    same(
        &ctx,
        "SELECT year(x) AS a, month(x) AS b, day(x) AS c, hour(x) AS d, minute(x) AS e, \
                second(x) AS f, millisecond(x) AS g, microsecond(x) AS h, quarter(x) AS i, \
                week(x) AS j, weekofyear(x) AS k, yearweek(x) AS l, dayofweek(x) AS m, \
                weekday(x) AS n, isodow(x) AS o, dayofyear(x) AS p, isoyear(x) AS q, \
                dayofmonth(x) AS r, epoch(x) AS s, monthname(x) AS u, dayname(x) AS v FROM t",
        "SELECT 2024 AS a, 12 AS b, 30 AS c, 13 AS d, 45 AS e, 56 AS f, 56789 AS g, \
                56789123 AS h, 4 AS i, 1 AS j, 1 AS k, 202501 AS l, 1 AS m, 1 AS n, 1 AS o, \
                365 AS p, 2025 AS q, 30 AS r, 1735566356.789123 AS s, 'December' AS u, \
                'Monday' AS v",
    )
    .await;
    same(
        &ctx,
        "SELECT year(d) AS a, quarter(d) AS b, week(d) AS c, yearweek(d) AS d, dayofweek(d) AS e, \
                isodow(d) AS f, dayofyear(d) AS g, isoyear(d) AS h, hour(d) AS i, second(d) AS j, \
                epoch(d) AS k, dayname(d) AS l FROM t",
        "SELECT 2023 AS a, 1 AS b, 52 AS c, 202252 AS d, 0 AS e, 7 AS f, 1 AS g, 2022 AS h, \
                0 AS i, 0 AS j, 1672531200.0 AS k, 'Sunday' AS l",
    )
    .await;
    same(
        &ctx,
        "SELECT hour(tm) AS a, minute(tm) AS b, second(tm) AS c, millisecond(tm) AS d, \
                microsecond(tm) AS e, epoch(tm) AS f FROM t",
        "SELECT 1 AS a, 2 AS b, 3 AS c, 3456 AS d, 3456000 AS e, 3723.456 AS f",
    )
    .await;
    same(
        &ctx,
        "SELECT year(INTERVAL '14 months') AS a, month(INTERVAL '14 months') AS b, \
                day(INTERVAL '3 days') AS c, day(INTERVAL '36 hours') AS d, \
                hour(INTERVAL '90 minutes') AS e, minute(INTERVAL '90 minutes') AS f",
        "SELECT 1 AS a, 2 AS b, 3 AS c, 0 AS d, 1 AS e, 30 AS f",
    )
    .await;
    // Text is read as a timestamp, as strftime reads it; NULL gives NULL.
    same(
        &ctx,
        "SELECT month(s) AS m, count(*) AS n FROM (VALUES ('2024-05-06'), (NULL)) t(s) \
         GROUP BY month(s) ORDER BY m",
        "SELECT * FROM (VALUES (5, 1), (NULL, 1)) t(m, n)",
    )
    .await;
    // Columns of these names are still columns.
    same(
        &ctx,
        "SELECT year, month, day FROM (VALUES (1, 2, 3)) t(year, month, day)",
        "SELECT 1 AS year, 2 AS month, 3 AS day",
    )
    .await;
    let m = err(&ctx, "SELECT year(tm) FROM t").await;
    assert!(
        m.contains("year takes a date or timestamp; got Time64"),
        "{m}"
    );
    let m = err(&ctx, "SELECT day(x - x) FROM t").await;
    assert!(m.contains("epoch(b) - epoch(a)"), "{m}");
}

/// URSA-216: a JSON file `COPY` writes has every column in every row, with
/// `null` for a NULL, as DuckDB's does.
#[tokio::test]
async fn copy_to_json_keeps_the_keys_of_nulls() {
    let ctx = ursa_engine::new_session();
    let dir = tempfile::tempdir().unwrap();
    let rows = "SELECT * FROM (VALUES (1, NULL, NULL), (NULL, 'x', NULL)) t(a, b, c) \
                ORDER BY a NULLS LAST";
    for file in ["x.json", "x.jsonl", "x.ndjson"] {
        let path = dir.path().join(file);
        ok(&ctx, &format!("COPY ({rows}) TO '{}'", path.display())).await;
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"a\":1,\"b\":null,\"c\":null}\n{\"a\":null,\"b\":\"x\",\"c\":null}\n",
            "{file}"
        );
        same(
            &ctx,
            &format!("SELECT a, b, c IS NULL AS n FROM '{}'", path.display()),
            &format!("SELECT a, b, c IS NULL AS n FROM ({rows})"),
        )
        .await;
    }
    // Inside a struct, and compressed, too.
    let path = dir.path().join("s.data").display().to_string();
    ok(
        &ctx,
        &format!(
            "COPY (SELECT named_struct('p', 1, 'q', CAST(NULL AS INT)) AS s) TO '{path}' \
             (FORMAT json, COMPRESSION gzip)"
        ),
    )
    .await;
    same(
        &ctx,
        &format!("SELECT s['p'] AS p, s['q'] IS NULL AS q FROM read_json('{path}', compression => 'gzip')"),
        "SELECT 1 AS p, true AS q",
    )
    .await;
}

/// URSA-216: `read_csv` with quoting off, and with column types or names
/// given, as DuckDB takes them.
#[tokio::test]
async fn read_csv_takes_types_columns_and_no_quote() {
    let ctx = ursa_engine::new_session();
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    let q = file("q.csv", "a,B\n\"x,02\ny\",3\n");
    same(
        &ctx,
        &format!("SELECT * FROM read_csv('{q}', quote => '')"),
        "SELECT * FROM (VALUES ('\"x', 2), ('y\"', 3)) t(a, \"B\")",
    )
    .await;
    // Types by name, in any case; the text is kept as written.
    for types in [
        "types => {'B': 'VARCHAR'}",
        "dtypes = {'b': 'VARCHAR'}",
        "column_types = {b: 'TEXT'}",
    ] {
        same(
            &ctx,
            &format!("SELECT * FROM read_csv('{q}', quote = '', {types})"),
            "SELECT * FROM (VALUES ('\"x', '02'), ('y\"', '3')) t(a, \"B\")",
        )
        .await;
    }
    // Every column, over a header that repeats a name, and with no header.
    let twice = file("twice.csv", "a,b,a\n1,2,2024-05-06\n");
    let same_type = file("same_type.csv", "a,b,a\n1,2,3\n");
    for path in [&twice, &same_type] {
        let m = err(&ctx, &format!("SELECT * FROM '{path}'")).await;
        assert_eq!(
            m.matches("a header that names a column twice").count(),
            1,
            "{m}"
        );
        assert!(m.contains("columns => {"), "{m}");
    }
    let columns = "columns => {'a': 'INTEGER', 'b': 'DOUBLE', 'c': 'DATE'}";
    let expected = "SELECT CAST(1 AS INTEGER) AS a, 2.0 AS b, DATE '2024-05-06' AS c";
    same(
        &ctx,
        &format!("SELECT * FROM read_csv('{twice}', {columns})"),
        expected,
    )
    .await;
    let bare = file("bare.csv", "1,2,2024-05-06\n");
    same(
        &ctx,
        &format!("SELECT * FROM read_csv('{bare}', header => false, {columns})"),
        expected,
    )
    .await;
    // Beside partition columns.
    std::fs::create_dir(dir.path().join("k=7")).unwrap();
    let part = file("k=7/p.csv", "id\n007\n");
    for option in ["types", "columns"] {
        same(
            &ctx,
            &format!(
                "SELECT id, CAST(k AS BIGINT) AS k FROM read_csv('{part}', {option} => {{'id': 'VARCHAR'}})"
            ),
            "SELECT '007' AS id, 7 AS k",
        )
        .await;
    }

    let m = err(
        &ctx,
        &format!("SELECT * FROM read_csv('{q}', types => {{'z': 'INT'}})"),
    )
    .await;
    assert!(
        m.contains("names a column 'z' that the file does not have; its columns are a, B"),
        "{m}"
    );
    for ty in ["NUMBR", "INT) + (1", "INT[]"] {
        let m = err(
            &ctx,
            &format!("SELECT * FROM read_csv('{q}', types => {{'a': '{ty}'}})"),
        )
        .await;
        assert!(
            m.contains(&format!("cannot read column 'a' as '{ty}'")),
            "{m}"
        );
    }
    let m = err(
        &ctx,
        &format!("SELECT * FROM read_csv('{q}', columns => {{'a': 'INT', 'a': 'INT'}})"),
    )
    .await;
    assert!(m.contains("names 'a' twice"), "{m}");
}

/// Two graphs over one file whose columns are named the other way round do
/// not share an index.
#[tokio::test]
async fn graphs_over_differently_named_columns_are_apart() {
    let ctx = ursa_engine::new_session();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("e.csv");
    std::fs::write(&path, "x,y\n0,1\n0,2\n0,3\n").unwrap();
    for (graph, first, second) in [("g", "src", "dst"), ("h", "dst", "src")] {
        ok(
            &ctx,
            &format!(
                "CREATE VIEW {graph}_edges AS SELECT src, dst FROM read_csv('{}', \
                 columns => {{'{first}': 'BIGINT', '{second}': 'BIGINT'}});
                 CREATE PROPERTY GRAPH {graph} EDGE TABLES \
                 ({graph}_edges SOURCE KEY (src) DESTINATION KEY (dst));",
                path.display()
            ),
        )
        .await;
    }
    for (graph, degree) in [("g", 3), ("h", 0)] {
        same(
            &ctx,
            &format!("SELECT degree FROM degree({graph}, direction => 'out') WHERE id = 0"),
            &format!("SELECT {degree} AS degree"),
        )
        .await;
    }
}

/// URSA-35, URSA-133: `read_csv` with `names`, `nullstr` and `all_varchar`,
/// and DuckDB's names for the columns of a file without a header.
#[tokio::test]
async fn read_csv_takes_names_nullstr_and_all_varchar() {
    let ctx = ursa_engine::new_session();
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    // No header: column0, column1, …, zero-based, as DuckDB names them.
    let bare = file("bare.csv", "1,NA,007\n2,5,N/A\n");
    same(
        &ctx,
        &format!("SELECT column0, column1, column2 FROM read_csv('{bare}', header => false)"),
        "SELECT * FROM (VALUES (1, 'NA', '007'), (2, '5', 'N/A')) t(column0, column1, column2)",
    )
    .await;
    // Twelve columns: column00 to column11.
    let wide = file("wide.csv", "0,1,2,3,4,5,6,7,8,9,10,11\n");
    same(
        &ctx,
        &format!("SELECT column00, column09, column11 FROM read_csv('{wide}', header = false)"),
        "SELECT * FROM (VALUES (0, 9, 11)) t(column00, column09, column11)",
    )
    .await;
    // The old name says what the new one is.
    let message = err(
        &ctx,
        &format!("SELECT column_1 FROM read_csv('{bare}', header => false)"),
    )
    .await;
    assert!(message.contains("column0"), "{message}");

    // names: the first columns' names; the rest keep theirs. Types are
    // still inferred.
    same(
        &ctx,
        &format!(
            "SELECT src + 1 AS next, dst, column2 FROM read_csv('{bare}', header => false, \
             names => ['src', 'dst'])"
        ),
        "SELECT * FROM (VALUES (2, 'NA', '007'), (3, '5', 'N/A')) t(next, dst, column2)",
    )
    .await;
    // Over a header, which is still skipped.
    let headed = file("headed.csv", "a,b\n1,x\n");
    same(
        &ctx,
        &format!("SELECT * FROM read_csv('{headed}', names = ['id', 'label'])"),
        "SELECT * FROM (VALUES (1, 'x')) t(id, label)",
    )
    .await;

    // nullstr: one text or several; the column's type is then the numbers'.
    same(
        &ctx,
        &format!(
            "SELECT column0, column1 + 1 AS n, column2 FROM read_csv('{bare}', header => false, \
             nullstr => ['NA', 'N/A'], types => {{'column2': 'VARCHAR'}})"
        ),
        "SELECT * FROM (VALUES (1, NULL, '007'), (2, 6, NULL)) t(column0, n, column2)",
    )
    .await;
    same(
        &ctx,
        &format!(
            "SELECT column1 IS NULL AS missing FROM read_csv('{bare}', header => false, \
             nullstr = 'NA') ORDER BY 1"
        ),
        "SELECT * FROM (VALUES (false), (true)) t(missing)",
    )
    .await;
    // A text is matched whole, and as written.
    let dotted = file("dotted.csv", "v\n.\nx.\nab\n");
    same(
        &ctx,
        &format!("SELECT count(v) AS n FROM read_csv('{dotted}', nullstr => ['.', 'a|b'])"),
        "SELECT 2 AS n",
    )
    .await;

    // all_varchar: nothing is inferred, and codes keep their zeros.
    same(
        &ctx,
        &format!("SELECT * FROM read_csv('{bare}', header => false, all_varchar => true)"),
        "SELECT * FROM (VALUES ('1', 'NA', '007'), ('2', '5', 'N/A')) t(column0, column1, column2)",
    )
    .await;

    for (options, part) in [
        (
            "names => ['a', 'b', 'c', 'd']",
            "gives 4 names, and the file has 3 columns",
        ),
        ("names => ['a', 'a']", "names a column 'a' twice"),
        ("names => 'a'", "must be a list of column names"),
        ("nullstr => 1", "must be a text that stands for NULL"),
        ("all_varchar => 1", "must be true or false"),
        (
            "names => ['a'], columns => {'a': 'INT', 'b': 'INT', 'c': 'INT'}",
            "takes columns or names, not both",
        ),
    ] {
        let message = err(
            &ctx,
            &format!("SELECT * FROM read_csv('{bare}', header => false, {options})"),
        )
        .await;
        assert!(message.contains(part), "{options}: {message}");
    }
}

/// `read_csv(skip => n)`: the first lines of each file are not data (URSA-35).
#[tokio::test]
async fn read_csv_skips_the_first_lines() {
    let ctx = ursa_engine::new_session();
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    // A title and a note, then the header.
    let titled = file(
        "titled.csv",
        "Flights, 2026\r\n# a \"note\", with a quote\nsrc,dst\n1,2\n3,4\n",
    );
    same(
        &ctx,
        &format!("SELECT src, dst FROM read_csv('{titled}', skip => 2)"),
        "SELECT * FROM (VALUES (1, 2), (3, 4)) t(src, dst)",
    )
    .await;
    // No header: the lines after the skipped ones are all rows.
    same(
        &ctx,
        &format!(
            "SELECT * FROM read_csv('{titled}', skip = 3, header = false, names = ['a', 'b'])"
        ),
        "SELECT * FROM (VALUES (1, 2), (3, 4)) t(a, b)",
    )
    .await;
    // With the other options, and 0 for none.
    same(
        &ctx,
        &format!(
            "SELECT * FROM read_csv('{titled}', skip => 2, nullstr => '3', \
             types => {{'dst': 'DOUBLE'}})"
        ),
        "SELECT * FROM (VALUES (1, 2.0), (NULL, 4.0)) t(src, dst)",
    )
    .await;
    let plain = file("plain.csv", "src,dst\n1,2\n");
    same(
        &ctx,
        &format!("SELECT * FROM read_csv('{plain}', skip => 0)"),
        "SELECT * FROM (VALUES (1, 2)) t(src, dst)",
    )
    .await;
    // The same file read whole afterwards is whole.
    same(
        &ctx,
        &format!("SELECT count(*) AS n FROM read_csv('{titled}', header => false, delim => '|')"),
        "SELECT 5 AS n",
    )
    .await;
    // Each file of a glob loses its own first lines, and a large file read
    // in several ranges loses only those.
    let parts = dir.path().join("parts");
    std::fs::create_dir(&parts).unwrap();
    let mut total = 0_i64;
    for part in 0..3_i64 {
        let mut text = format!("part {part}\nid,v\n");
        for row in 0..200_000_i64 {
            text.push_str(&format!("{row},{part}\n"));
            total += row + part;
        }
        std::fs::write(parts.join(format!("p{part}.csv")), text).unwrap();
    }
    same(
        &ctx,
        &format!(
            "SELECT count(*) AS n, sum(id + v) AS total FROM read_csv('{}/p*.csv', skip => 1)",
            parts.display()
        ),
        &format!("SELECT 600000 AS n, {total} AS total"),
    )
    .await;

    let zipped = file("t.csv.gz", "");
    for (sql, part) in [
        (
            format!("SELECT * FROM read_csv('{plain}', skip => -1)"),
            "must be a number of lines",
        ),
        (
            format!("SELECT * FROM read_csv('{plain}', skip => '1')"),
            "must be a number of lines",
        ),
        (
            format!("SELECT * FROM read_csv('{plain}', skip => 9, header => false)"),
            "leaves nothing to read",
        ),
        (
            format!("SELECT * FROM read_csv('{zipped}', skip => 1)"),
            "does not read compressed files yet",
        ),
    ] {
        let message = err(&ctx, &sql).await;
        assert!(message.contains(part), "{sql}: {message}");
    }
}
