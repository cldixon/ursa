//! A CTE read more than once is evaluated once (URSA-233, URSA-227) when it
//! holds a volatile function or a graph algorithm, or says `AS MATERIALIZED`.

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use datafusion::arrow::array::Int64Array;
use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::error::Result;
use datafusion::execution::runtime_env::RuntimeEnvBuilder;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use datafusion::prelude::SessionContext;
use ursa_engine::database::OpenOptions;
use ursa_engine::graph::result_cache_stats;

/// Run every statement in `sql`; the rows of the last one, a line each.
async fn try_rows(ctx: &SessionContext, sql: &str) -> Result<Vec<String>, String> {
    let run = async {
        let mut batches = Vec::new();
        for (statement, text) in ursa_sql::parse_sql_with_text_for(ctx, sql)? {
            batches = ursa_sql::execute_with_text(ctx, statement, &text)
                .await?
                .collect()
                .await?;
        }
        Ok::<_, datafusion::error::DataFusionError>(batches)
    };
    // A reader waiting for another would wait for ever.
    let batches = tokio::time::timeout(Duration::from_secs(120), run)
        .await
        .unwrap_or_else(|_| panic!("{sql}: does not end"))
        .map_err(|e| ursa_engine::user_message(&e))?;
    let table = pretty_format_batches(&batches).unwrap().to_string();
    Ok(table
        .lines()
        .skip(3)
        .filter(|line| line.starts_with('|'))
        .map(|line| {
            let cells = line.trim_matches('|').split('|').map(str::trim);
            cells.collect::<Vec<_>>().join(" ")
        })
        .collect())
}

async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    try_rows(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

async fn sorted(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let mut rows = rows(ctx, sql).await;
    rows.sort();
    rows
}

async fn explain(ctx: &SessionContext, sql: &str) -> String {
    rows(ctx, &format!("EXPLAIN {sql}")).await.join("\n")
}

fn count(text: &str, of: &str) -> usize {
    text.matches(of).count()
}

/// `tick(x)`: the next number, one for each row, whatever `x` is. How many
/// it has given is how many rows were evaluated.
#[derive(Debug)]
struct Tick {
    next: Arc<AtomicI64>,
    signature: Signature,
}

impl PartialEq for Tick {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.next, &other.next)
    }
}

impl Eq for Tick {}

impl Hash for Tick {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "tick".hash(state);
    }
}

impl ScalarUDFImpl for Tick {
    fn name(&self) -> &str {
        "tick"
    }
    fn signature(&self) -> &Signature {
        &self.signature
    }
    fn return_type(&self, _: &[DataType]) -> Result<DataType> {
        Ok(DataType::Int64)
    }
    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let rows = args.number_rows as i64;
        let from = self.next.fetch_add(rows, Ordering::SeqCst);
        Ok(ColumnarValue::Array(Arc::new(
            Int64Array::from_iter_values(from..from + rows),
        )))
    }
}

/// A session with `tick`, and its count.
fn ticking() -> (SessionContext, Arc<AtomicI64>) {
    let ctx = ursa_engine::new_session();
    let next = Arc::new(AtomicI64::new(0));
    ctx.register_udf(ScalarUDF::from(Tick {
        next: Arc::clone(&next),
        signature: Signature::any(1, Volatility::Volatile),
    }));
    (ctx, next)
}

/// A session with the graph `g`: two rings of five joined by an edge.
async fn graph_session() -> SessionContext {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE e AS
           SELECT value AS src, CASE WHEN value % 5 = 4 THEN value - 4 ELSE value + 1 END AS dst
             FROM generate_series(0, 9)
           UNION ALL SELECT 0, 5 UNION ALL SELECT 2, 0;
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst))",
    )
    .await;
    ctx
}

// ---- The wrong answers -----------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_volatile_cte_agrees_with_itself() {
    let ctx = ursa_engine::new_session();
    for sql in [
        "WITH l AS (SELECT random() AS r) SELECT a.r = b.r FROM l a, l b",
        "WITH l AS (SELECT uuid() AS r) SELECT a.r = b.r FROM l a, l b",
        "WITH l(x) AS (SELECT random()) SELECT a.x = b.x FROM l a, l b",
        "WITH l AS (SELECT random() AS r) SELECT (SELECT r FROM l) = (SELECT r FROM l)",
        "WITH l AS (SELECT value AS i, random() AS r FROM generate_series(1, 30000))
         SELECT count(*) = 30000 FROM l a JOIN l b ON a.i = b.i AND a.r = b.r",
        "WITH l AS (SELECT value AS i, random() AS r FROM generate_series(1, 30000))
         SELECT count(*) = 30000 FROM l WHERE r IN (SELECT r FROM l)",
        // Through another CTE, and through two.
        "WITH l AS (SELECT random() AS r), m AS (SELECT r + 1 AS s FROM l)
         SELECT m.s = l.r + 1 FROM l, m",
        "WITH l AS (SELECT random() AS r), m AS (SELECT r FROM l), n AS (SELECT r FROM m)
         SELECT a.r = b.r AND b.r = c.r AND c.r = d.r FROM l a, m b, n c, n d",
        // Defined inside the one that is read twice, and in a subquery.
        "WITH m AS (WITH l AS (SELECT random() AS r) SELECT a.r, b.r AS s FROM l a, l b)
         SELECT x.r = y.s AND x.s = y.r FROM m x, m y",
        "SELECT * FROM (WITH l AS (SELECT random() AS r) SELECT a.r = b.r FROM l a, l b)",
        "SELECT (WITH l AS (SELECT random() AS r) SELECT a.r = b.r FROM l a, l b)",
        // An ORDER BY the readers do not need, and a set operation.
        "WITH l AS (SELECT value, random() AS r FROM generate_series(1, 9) ORDER BY r)
         SELECT count(*) = 0 FROM (SELECT * FROM l EXCEPT SELECT * FROM l)",
        // Under WITH RECURSIVE, a CTE that is not recursive.
        "WITH RECURSIVE l(x) AS (SELECT random()) SELECT a.x = b.x FROM l a, l b",
    ] {
        assert_eq!(rows(&ctx, sql).await, ["true"], "{sql}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_cte_is_its_own_table() {
    let ctx = ursa_engine::new_session();
    for sql in [
        "WITH l AS (SELECT random() AS r), m AS (SELECT random() AS r) SELECT l.r = m.r
         FROM l, l l2, m, m m2",
        // The same name and text in two places.
        "SELECT x.r = y.r FROM (WITH l AS (SELECT random() AS r) SELECT a.r FROM l a, l b) x,
                               (WITH l AS (SELECT random() AS r) SELECT a.r FROM l a, l b) y",
    ] {
        assert_eq!(rows(&ctx, sql).await, ["false"], "{sql}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cte_runs_once_however_often_it_is_read() {
    let (ctx, ticks) = ticking();
    for (sql, expected) in [
        (
            "WITH l AS (SELECT tick(value) AS t FROM generate_series(1, 100))
          SELECT count(*) FROM l a JOIN l b USING (t) JOIN l c USING (t)",
            100,
        ),
        // Nested references used to multiply: 8 times.
        (
            "WITH a AS (SELECT tick(value) AS t FROM generate_series(1, 100)),
               b AS (SELECT x.t FROM a x JOIN a y USING (t)),
               c AS (SELECT x.t FROM b x JOIN b y USING (t))
          SELECT count(*) FROM c x JOIN c y USING (t)",
            100,
        ),
        (
            "WITH a AS (SELECT tick(value) AS t FROM generate_series(1, 100)),
               b AS NOT MATERIALIZED (SELECT x.t FROM a x JOIN a y USING (t))
          SELECT count(*) FROM b x JOIN b y USING (t)",
            100,
        ),
        // Not shared: this runs for each.
        (
            "WITH l AS NOT MATERIALIZED (SELECT tick(value) AS t FROM generate_series(1, 100))
          SELECT max(a.t + b.t) FROM l a, l b",
            200,
        ),
        // Read once: nothing to share.
        (
            "WITH l AS (SELECT tick(value) AS t FROM generate_series(1, 100)) SELECT max(t) FROM l",
            100,
        ),
    ] {
        let before = ticks.load(Ordering::SeqCst);
        rows(&ctx, sql).await;
        assert_eq!(ticks.load(Ordering::SeqCst) - before, expected, "{sql}");
    }
}

// ---- Graph functions -------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_graph_function_in_a_cte_runs_once() {
    let ctx = graph_session().await;
    rows(&ctx, "SET ursa.result_cache = false").await;
    for (call, exec) in [
        ("pagerank(g)", "GraphAlgorithmExec"),
        ("louvain(g)", "GraphAlgorithmExec"),
        ("fastrp(g, dimensions => 4)", "GraphAlgorithmExec"),
        ("degree(g, exclude => [3])", "GraphAlgorithmExec"),
        ("hop(g, seeds => [0], steps => 3)", "GraphTraversalExec"),
        (
            "random_walk(g, seeds => [0, 1], steps => 6)",
            "GraphTraversalExec",
        ),
    ] {
        let cte = format!("WITH r AS (SELECT * FROM {call})");
        let plan = explain(
            &ctx,
            &format!("{cte} SELECT * FROM r a, r b WHERE a.id < b.id"),
        )
        .await;
        assert_eq!(count(&plan, exec), 1, "{plan}");
        assert_eq!(count(&plan, "SharedCteExec: cte=r, readers=2"), 2, "{plan}");
        let differs = "SELECT count(*) FROM (SELECT * FROM r EXCEPT ALL SELECT * FROM r)";
        assert_eq!(
            rows(&ctx, &format!("{cte} {differs}")).await,
            ["0"],
            "{call}"
        );
        // The rows are those of the function.
        assert_eq!(
            sorted(
                &ctx,
                &format!("{cte} SELECT * FROM r UNION ALL SELECT * FROM r")
            )
            .await,
            sorted(
                &ctx,
                &format!("SELECT * FROM {call} UNION ALL SELECT * FROM {call}")
            )
            .await,
            "{call}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_result_cache_is_asked_once() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ursa_engine::new_session();
    let file = dir.path().join("e.parquet").display().to_string();
    rows(
        &ctx,
        &format!(
            "COPY (SELECT value AS src, (value * 7 + 1) % 50 AS dst FROM generate_series(0, 49))
               TO '{file}';
             CREATE EXTERNAL TABLE e STORED AS PARQUET LOCATION '{file}';
             CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst))"
        ),
    )
    .await;
    let asked = || {
        let stats = result_cache_stats(&ctx);
        stats.hits + stats.misses
    };
    let before = asked();
    rows(
        &ctx,
        "WITH r AS (SELECT * FROM pagerank(g)) SELECT max(a.pagerank) FROM r a JOIN r b USING (id)",
    )
    .await;
    assert_eq!(asked() - before, 1);
}

/// Rows that tie under a limit are kept by the function's own order, at any
/// partition count and batch size (URSA-108), through a shared CTE too.
#[tokio::test(flavor = "multi_thread")]
async fn ties_over_a_shared_cte_are_settled_by_the_functions_order() {
    let ctx = ursa_engine::new_session();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("e.parquet").display().to_string();
    rows(
        &ctx,
        &format!(
            "COPY (SELECT (value * 7919) % 5000 AS src, (value * 104729 + 13) % 2501 AS dst
                     FROM generate_series(0, 20000) ORDER BY value) TO '{file}';
             CREATE EXTERNAL TABLE e STORED AS PARQUET LOCATION '{file}';
             CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst))"
        ),
    )
    .await;
    for cte in [
        "SELECT * FROM degree(g)",
        "SELECT * FROM degree(g) WHERE degree > 2",
        "SELECT id, degree % 5 AS degree FROM degree(g) WHERE degree > 2",
    ] {
        for query in [
            "SELECT * FROM r ORDER BY degree LIMIT 20",
            "SELECT * FROM r WHERE degree > 2 ORDER BY degree DESC LIMIT 20",
            "SELECT id, degree % 3 AS d FROM r ORDER BY d LIMIT 10",
            "SELECT * FROM r WHERE degree > 2 LIMIT 15",
            // Through a second CTE.
            "SELECT * FROM s ORDER BY degree LIMIT 9",
        ] {
            let mut expected: Option<Vec<String>> = None;
            for how in ["NOT MATERIALIZED", "MATERIALIZED"] {
                for (partitions, batch) in [(1, 8192), (4, 8192), (4, 100), (3, 7)] {
                    let sql = format!(
                        "SET datafusion.execution.target_partitions = {partitions};
                         SET datafusion.execution.batch_size = {batch};
                         WITH r AS {how} ({cte}), s AS {how} (SELECT * FROM r WHERE id > 3)
                         SELECT 1 AS part, * FROM ({query})
                         UNION ALL SELECT 2, * FROM ({query})
                         UNION ALL (SELECT 3, max(id), count(*) FROM r)"
                    );
                    let got = sorted(&ctx, &sql).await;
                    match &expected {
                        Some(expected) => {
                            assert_eq!(&got, expected, "{how} {partitions} {batch}: {cte}; {query}")
                        }
                        None => expected = Some(got),
                    }
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_graph_function_reads_a_shared_cte() {
    let ctx = graph_session().await;
    // Its seeds, and the join around it, are one draw.
    let sql = "WITH s AS (SELECT id FROM pagerank(g) ORDER BY random() LIMIT 2)
               SELECT count(DISTINCT h.seed) FROM hop(g, seeds => (SELECT id FROM s), steps => 1) h
               JOIN s ON h.seed = s.id";
    for _ in 0..5 {
        assert_eq!(rows(&ctx, sql).await, ["2"]);
    }
    let sql = "WITH s AS (SELECT src AS id, random() AS r FROM e)
               SELECT count(*) FROM GRAPH_TABLE (g MATCH (a)-[x]->(b) COLUMNS (a.src AS a)) m";
    // A match beside a CTE it does not read is planned as ever.
    let _ = try_rows(&ctx, sql).await;
    let matched = "WITH m AS (SELECT * FROM GRAPH_TABLE (g MATCH (a)-[e]->(b)
                     COLUMNS (element_id(a) AS a, element_id(b) AS b)))";
    let plan = explain(
        &ctx,
        &format!("{matched} SELECT * FROM m x JOIN m y ON x.b = y.a"),
    )
    .await;
    assert_eq!(count(&plan, "SharedCteExec"), 0, "{plan}");
    let shared = matched.replacen("AS (", "AS MATERIALIZED (", 1);
    let query = "SELECT x.a, y.b FROM m x JOIN m y ON x.b = y.a";
    assert_eq!(
        sorted(&ctx, &format!("{matched} {query}")).await,
        sorted(&ctx, &format!("{shared} {query}")).await
    );
}

// ---- When it is shared, and how EXPLAIN says so ------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn explain_says_what_is_shared() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE t AS SELECT value AS a, value % 3 AS b FROM generate_series(1, 9)",
    )
    .await;
    let read = "SELECT * FROM l x JOIN l y ON x.a = y.a WHERE x.b = 1";
    // A plain CTE is planned in place, as if there were no other reference.
    for plain in ["AS", "AS NOT MATERIALIZED"] {
        let plan = explain(&ctx, &format!("WITH l {plain} (SELECT * FROM t) {read}")).await;
        assert_eq!(count(&plan, "Shared"), 0, "{plan}");
        assert_eq!(count(&plan, "__ursa"), 0, "{plan}");
        assert_eq!(count(&plan, "DataSourceExec"), 2, "{plan}");
    }
    let plan = explain(
        &ctx,
        &format!("WITH l AS MATERIALIZED (SELECT * FROM t) {read}"),
    )
    .await;
    assert_eq!(count(&plan, "SharedCte: l"), 2, "{plan}");
    assert_eq!(count(&plan, "SharedCteExec: cte=l, readers=2"), 2, "{plan}");
    assert_eq!(count(&plan, "drawn at another"), 1, "{plan}");
    assert_eq!(count(&plan, "DataSourceExec"), 1, "{plan}");
    assert_eq!(count(&plan, "__ursa"), 0, "{plan}");
    // One reader: the word changes nothing.
    let plan = explain(
        &ctx,
        "WITH l AS MATERIALIZED (SELECT * FROM t) SELECT * FROM l",
    )
    .await;
    assert_eq!(count(&plan, "Shared"), 0, "{plan}");
    // A reference that the optimizer drops is not a reader.
    let plan = explain(
        &ctx,
        "WITH l AS MATERIALIZED (SELECT * FROM t) SELECT * FROM l UNION ALL SELECT * FROM l WHERE false",
    )
    .await;
    assert!(plan.contains("readers=1"), "{plan}");
    let plan = rows(
        &ctx,
        &format!("EXPLAIN ANALYZE WITH l AS MATERIALIZED (SELECT * FROM t) {read}"),
    )
    .await
    .join("\n");
    assert_eq!(count(&plan, "DataSourceExec"), 1, "{plan}");
}

#[tokio::test(flavor = "multi_thread")]
async fn names_columns_and_errors_are_the_statements_own() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE t AS SELECT 1 AS x, 2 AS y; CREATE TABLE u AS SELECT 1 AS x, 3 AS z",
    )
    .await;
    for materialized in ["", "MATERIALIZED "] {
        for (cte, query, expected) in [
            ("l(a, b)", "SELECT p.a, q.b FROM l p, l q", "1 1"),
            (
                "l(b, a)",
                "SELECT p.a, q.b FROM l p, l q WHERE q.b = 1",
                "1 1",
            ),
        ] {
            let body = "SELECT t.x, u.x FROM t JOIN u USING (x)";
            let sql = format!("WITH {cte} AS {materialized}({body}) {query}");
            assert_eq!(rows(&ctx, &sql).await, [expected], "{sql}");
        }
        let sql = format!(
            "WITH l AS {materialized}(SELECT * FROM t JOIN u USING (x)) SELECT p.*, q.z FROM l p, l q"
        );
        assert_eq!(rows(&ctx, &sql).await, ["1 2 3 3"], "{sql}");
        for bad in [
            "(SELECT nosuch FROM t) SELECT * FROM l, l m",
            "(SELECT x FROM t) SELECT nosuch FROM l, l m",
            "(SELECT x FROM t) SELECT x FROM l, l m",
        ] {
            let e = try_rows(&ctx, &format!("WITH l AS {materialized}{bad}")).await;
            let e = e.unwrap_err();
            assert!(!e.contains("__ursa"), "{e}");
        }
    }
}

/// Only what the readers use, between them, is computed and kept.
#[tokio::test(flavor = "multi_thread")]
async fn columns_no_reader_uses_are_not_computed() {
    let (ctx, ticks) = ticking();
    let cte = "WITH l AS (SELECT value AS a, value * 2 AS b, value * 3 AS c, tick(value) AS t
                          FROM generate_series(1, 100))";
    let before = ticks.load(Ordering::SeqCst);
    let sql = format!("{cte} SELECT count(*), sum(x.c) FROM l x JOIN l y ON x.a = y.b");
    assert_eq!(rows(&ctx, &sql).await, ["50 7650"]);
    assert_eq!(ticks.load(Ordering::SeqCst), before);
    for (query, expected) in [
        (
            "SELECT (SELECT count(*) FROM l) AS x, (SELECT count(*) FROM l) AS y",
            "100 100",
        ),
        (
            "SELECT (SELECT count(*) FROM l WHERE b > 100), (SELECT sum(c) FROM l)",
            "50 15150",
        ),
        (
            "SELECT count(*) FROM l x WHERE EXISTS (SELECT 1 FROM l y WHERE y.b = x.a)",
            "50",
        ),
        (
            "SELECT x.a, y.c FROM l x, l y WHERE x.b = 4 AND y.a = 3 AND y.t < 100000",
            "2 9",
        ),
    ] {
        assert_eq!(
            rows(&ctx, &format!("{cte} {query}")).await,
            [expected],
            "{query}"
        );
    }
}

// ---- Readers that stop early, filter, or are not read -------------------------

#[tokio::test(flavor = "multi_thread")]
async fn what_one_reader_does_leaves_the_others_their_rows() {
    let ctx = ursa_engine::new_session();
    for partitions in [1, 4] {
        rows(
            &ctx,
            &format!("SET datafusion.execution.target_partitions = {partitions}"),
        )
        .await;
        rows(&ctx, "SET datafusion.execution.batch_size = 100").await;
        let cte = "WITH l AS (SELECT value AS i, random() AS r FROM generate_series(1, 20000))";
        for (query, expected) in [
            (
                "SELECT (SELECT count(*) FROM (SELECT * FROM l LIMIT 7)), (SELECT count(*) FROM l)",
                "7 20000",
            ),
            (
                "SELECT (SELECT count(*) FROM l), (SELECT count(*) FROM (SELECT * FROM l LIMIT 7))",
                "20000 7",
            ),
            (
                "SELECT count(*) FROM (SELECT * FROM l LIMIT 5) a JOIN (SELECT * FROM l LIMIT 5) b
              ON a.i = b.i OR a.i <> b.i",
                "25",
            ),
            (
                "SELECT count(*), min(i) FROM (SELECT * FROM l WHERE i > 19990 UNION ALL
              SELECT * FROM l WHERE i <= 5 UNION ALL SELECT * FROM l)",
                "20015 1",
            ),
            // A filter with no column in it, on one reader.
            (
                "SELECT count(*) = 20000 FROM (SELECT * FROM l WHERE random() < 0.5) a
              RIGHT JOIN l b ON a.i = b.i",
                "true",
            ),
            // An empty build side: the probe side is not read.
            (
                "SELECT count(*) FROM (SELECT * FROM l WHERE i < 0) a JOIN l b ON a.i = b.i",
                "0",
            ),
            (
                "SELECT (SELECT count(*) FROM (SELECT * FROM l WHERE r < 0) a JOIN l b USING (i)),
                     (SELECT count(*) FROM l)",
                "0 20000",
            ),
            (
                "SELECT count(*) FROM (SELECT i, row_number() OVER (ORDER BY r) AS n FROM l) a
              JOIN (SELECT i, row_number() OVER (ORDER BY r) AS n FROM l) b USING (i, n)",
                "20000",
            ),
        ] {
            let sql = format!("{cte} {query}");
            assert_eq!(rows(&ctx, &sql).await, [expected], "{partitions}: {query}");
        }
    }
}

/// Joins inside a CTE make dynamic filters when all of their partitions have
/// started; the CTE's readers may leave some unread (as in URSA-230).
#[tokio::test(flavor = "multi_thread")]
async fn joins_in_a_cte_do_not_wait_for_partitions_nobody_reads() {
    let ctx = ursa_engine::new_session();
    rows(&ctx, "SET datafusion.execution.target_partitions = 4").await;
    let dir = tempfile::tempdir().unwrap();
    for (name, rows_) in [("small", 20), ("big", 40000)] {
        let file = dir
            .path()
            .join(format!("{name}.parquet"))
            .display()
            .to_string();
        rows(
            &ctx,
            &format!(
                "COPY (SELECT value AS k, value % 10 AS v FROM generate_series(1, {rows_})) TO '{file}';
                 CREATE EXTERNAL TABLE {name} STORED AS PARQUET LOCATION '{file}'"
            ),
        )
        .await;
    }
    for threshold in [0, 1_000_000] {
        rows(
            &ctx,
            &format!(
                "SET datafusion.optimizer.hash_join_single_partition_threshold = {threshold};
                 SET datafusion.optimizer.hash_join_single_partition_threshold_rows = {threshold}"
            ),
        )
        .await;
        let cte = "WITH l AS (SELECT b.k, b.v, random() AS r FROM small s JOIN big b ON s.k = b.k)";
        for (query, expected) in [
            (
                "SELECT count(*) FROM l a JOIN l b ON a.k = b.k AND a.r = b.r",
                "20",
            ),
            (
                "SELECT count(*) FROM (SELECT * FROM l WHERE k = 3) a JOIN l b ON a.k = b.k",
                "1",
            ),
            (
                "SELECT count(*) FROM (SELECT * FROM l LIMIT 1) a, (SELECT * FROM l LIMIT 1) b",
                "1",
            ),
            (
                "SELECT count(*) FROM (SELECT * FROM l ORDER BY k LIMIT 3) a JOIN l b USING (k)",
                "3",
            ),
        ] {
            assert_eq!(
                rows(&ctx, &format!("{cte} {query}")).await,
                [expected],
                "{query}"
            );
        }
    }
}

// ---- Memory ------------------------------------------------------------------

const LARGE: &str = "WITH l AS (SELECT value AS i, random() AS r, CAST(value AS VARCHAR) AS s
                                FROM generate_series(1, 300000))";

#[tokio::test(flavor = "multi_thread")]
async fn a_cte_larger_than_memory_is_read_from_disk() {
    let ctx = ursa_engine::new_session();
    rows(&ctx, "SET datafusion.runtime.memory_limit = '3M'").await;
    // The rows of both readers, summed as they come.
    let query = "SELECT count(*), sum(i), max(length(s)), count(DISTINCT kind) FROM (
                   SELECT i, s, 1 AS kind FROM l WHERE r >= 0
                   UNION ALL SELECT i, s, 2 FROM l WHERE r >= 0)";
    let expected = ["600000 90000300000 6 2"];
    assert_eq!(rows(&ctx, &format!("{LARGE} {query}")).await, expected);
    let plan = rows(&ctx, &format!("EXPLAIN ANALYZE {LARGE} {query}"))
        .await
        .join("\n");
    let shown = plan
        .lines()
        .find(|l| l.contains("SharedCteExec") && l.contains("spill_count"));
    let shown = shown.unwrap_or_else(|| panic!("{plan}"));
    assert!(!shown.contains("spill_count=0"), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_disk_a_large_cte_is_an_error() {
    let mut runtime = RuntimeEnvBuilder::new().with_memory_limit(3 << 20, 1.0);
    runtime = runtime.with_disk_manager_builder(
        datafusion::execution::disk_manager::DiskManagerBuilder::default()
            .with_mode(datafusion::execution::disk_manager::DiskManagerMode::Disabled),
    );
    let ctx = ursa_engine::new_session();
    let state = datafusion::execution::SessionStateBuilder::new_from_existing(ctx.state())
        .with_runtime_env(Arc::new(runtime.build().unwrap()))
        .build();
    let ctx = SessionContext::new_with_state(state);
    let read = "SELECT max(i) FROM l WHERE r >= 0 AND s <> ''";
    let e = try_rows(
        &ctx,
        &format!("{LARGE} SELECT ({read}) AS x, ({read}) AS y"),
    )
    .await;
    let e = e.unwrap_err();
    // Whichever operator asks for the memory first: the CTE's buffer or one
    // of DataFusion's.
    let known = [
        "SharedCte[l]",
        "esources exhausted",
        "DiskManager is disabled",
    ];
    assert!(known.iter().any(|known| e.contains(known)), "{e}");
    // The session goes on.
    assert_eq!(rows(&ctx, "SELECT 1").await, ["1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_in_a_shared_cte_is_every_readers() {
    let ctx = ursa_engine::new_session();
    let e = try_rows(
        &ctx,
        "WITH l AS (SELECT random() AS r, 1 / (value - 5000) AS q FROM generate_series(1, 9999))
         SELECT count(*) FROM l a JOIN l b ON a.r = b.r AND a.q = b.q",
    )
    .await
    .unwrap_err();
    assert!(e.to_lowercase().contains("divide by zero"), "{e}");
}

// ---- Other statements ----------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_view_keeps_its_shared_ctes() {
    let (ctx, ticks) = ticking();
    rows(
        &ctx,
        "CREATE VIEW v AS WITH l AS (SELECT tick(1) AS t) SELECT a.t, b.t AS u FROM l a, l b;
         CREATE VIEW w AS SELECT x.t, x.u, y.t AS t2, y.u AS u2 FROM v x, v y",
    )
    .await;
    let before = ticks.load(Ordering::SeqCst);
    assert_eq!(rows(&ctx, "SELECT t = u FROM v").await, ["true"]);
    assert_eq!(ticks.load(Ordering::SeqCst) - before, 1);
    // Two references to a view are two tables, each true to itself.
    for sql in [
        "SELECT x.t = x.u, y.t = y.u, x.t = y.t FROM v x, v y",
        "SELECT t = u, t2 = u2, t = t2 FROM w",
    ] {
        assert_eq!(rows(&ctx, sql).await, ["true true false"], "{sql}");
    }
    // A CTE over the view is one.
    let sql = "WITH m AS (SELECT * FROM v) SELECT x.t = y.u FROM m x, m y";
    assert_eq!(rows(&ctx, sql).await, ["true"]);
    let text = rows(
        &ctx,
        "SELECT definition FROM information_schema.views WHERE table_name = 'v'",
    );
    let text = text.await.join(" ");
    assert!(text.contains("WITH l AS (SELECT tick(1) AS t)"), "{text}");
    assert!(!text.contains("__ursa"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_in_a_database_keeps_materialized() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ursa");
    let options = OpenOptions::default();
    let ctx = ursa_sql::open_session(&path, &options).await.unwrap();
    rows(
        &ctx,
        "CREATE VIEW v AS WITH l AS MATERIALIZED (SELECT 1 AS a) SELECT x.a, y.a AS b FROM l x, l y",
    )
    .await;
    drop(ctx);
    let ctx = ursa_sql::open_session(&path, &options).await.unwrap();
    assert_eq!(rows(&ctx, "SELECT * FROM v").await, ["1 1"]);
    let plan = explain(&ctx, "SELECT * FROM v").await;
    assert_eq!(count(&plan, "SharedCteExec"), 2, "{plan}");
}

#[tokio::test(flavor = "multi_thread")]
async fn tables_copies_inserts_and_prepared_statements() {
    let (ctx, ticks) = ticking();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("out.parquet").display().to_string();
    let query = "WITH l AS (SELECT value AS i, tick(value) AS t FROM generate_series(1, 1000))
                 SELECT a.i, a.t AS t, b.t AS u FROM l a JOIN l b USING (i)";
    for sql in [
        format!("CREATE TABLE made AS {query}; SELECT count(*), bool_and(t = u) FROM made"),
        format!(
            "INSERT INTO made {query}; SELECT count(*), bool_and(t = u) FROM made WHERE t >= 1000"
        ),
        format!("COPY ({query}) TO '{file}'; SELECT count(*), bool_and(t = u) FROM '{file}'"),
    ] {
        let before = ticks.load(Ordering::SeqCst);
        assert_eq!(rows(&ctx, &sql).await, ["1000 true"], "{sql}");
        assert_eq!(ticks.load(Ordering::SeqCst) - before, 1000, "{sql}");
    }
    // A parameter inside the CTE.
    rows(
        &ctx,
        "PREPARE p AS WITH l AS (SELECT CAST($1 AS BIGINT) AS n, random() AS r)
         SELECT a.n, a.r = b.r FROM l a, l b",
    )
    .await;
    assert_eq!(rows(&ctx, "EXECUTE p(3)").await, ["3 true"]);
    assert_eq!(rows(&ctx, "EXECUTE p(4)").await, ["4 true"]);
}

// ---- Where it is read matters ---------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn recursive_ctes_are_as_they_were() {
    let ctx = ursa_engine::new_session();
    for (sql, expected) in [
        (
            "WITH RECURSIVE n AS (SELECT 1 AS i UNION ALL SELECT i + 1 FROM n WHERE i < 100)
          SELECT count(*), sum(i) FROM n",
            "100 5050",
        ),
        (
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9)
          SELECT count(*) FROM n a, n b",
            "81",
        ),
        // One that is not recursive, read at each step: one draw.
        (
            "WITH RECURSIVE l AS (SELECT random() AS r),
               n AS (SELECT 1 AS i, r FROM l
                     UNION ALL SELECT i + 1, l.r FROM n, l WHERE i < 10)
          SELECT count(*), count(DISTINCT r) FROM n",
            "10 1",
        ),
        // One over a recursive one, read twice.
        (
            "WITH RECURSIVE n AS (SELECT 1 AS i UNION ALL SELECT i + 1 FROM n WHERE i < 50),
               l AS (SELECT i, random() AS r FROM n)
          SELECT count(*) FROM l a JOIN l b ON a.i = b.i AND a.r = b.r",
            "50",
        ),
        (
            "WITH RECURSIVE n AS (SELECT 1 AS i UNION ALL SELECT i + 1 FROM n WHERE i < 50),
               l AS MATERIALIZED (SELECT i FROM n)
          SELECT count(*) FROM l a JOIN l b ON a.i = b.i",
            "50",
        ),
    ] {
        assert_eq!(rows(&ctx, sql).await, [expected], "{sql}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lateral_call_in_a_cte_or_over_one() {
    let ctx = graph_session().await;
    for (sql, expected) in [
        // In a CTE that is read twice.
        (
            "WITH l AS (SELECT t.x, h.id, random() AS r FROM (VALUES (0), (5)) t(x),
                     LATERAL hop(g, seeds => t.x, steps => 1) h)
          SELECT count(*) = (SELECT count(*) FROM l) FROM l a JOIN l b USING (x, id, r)",
            "true",
        ),
        // Each call reads one row of a CTE read twice.
        (
            "WITH s AS (SELECT id, random() AS r FROM pagerank(g) WHERE id < 3)
          SELECT count(DISTINCT s.id) FROM s, LATERAL hop(g, seeds => s.id, steps => 1) h
          JOIN s z ON z.id = h.seed WHERE z.r = s.r",
            "3",
        ),
        // A CTE read once, by every call.
        (
            "WITH s AS (SELECT random() AS r)
          SELECT count(DISTINCT z.r) FROM (VALUES (0), (1), (2)) t(x),
            LATERAL (SELECT s.r FROM hop(g, seeds => t.x, steps => 1) h, s) z",
            "1",
        ),
        // The call itself reads the CTE.
        (
            "WITH s AS (SELECT id FROM pagerank(g) WHERE id < 3)
          SELECT count(DISTINCT h.seed) FROM s, LATERAL
            hop(g, seeds => (SELECT id FROM s z WHERE z.id = s.id), steps => 1) h",
            "3",
        ),
    ] {
        let inline = sql.replace(" AS (SELECT", " AS NOT MATERIALIZED (SELECT");
        match try_rows(&ctx, sql).await {
            Ok(rows) => assert_eq!(rows, [expected], "{sql}"),
            // What is refused is refused without the sharing too.
            Err(e) => assert_eq!(try_rows(&ctx, &inline).await, Err(e), "{sql}"),
        }
    }
}

/// A CTE that reads the row it is beside is not one table.
#[tokio::test(flavor = "multi_thread")]
async fn a_cte_over_an_outer_row_is_not_shared() {
    let ctx = ursa_engine::new_session();
    let sql = "SELECT t.x, s.y FROM (VALUES (1), (2)) t(x),
               LATERAL (WITH l AS MATERIALIZED (SELECT t.x * 10 AS y)
                        SELECT a.y FROM l a UNION ALL SELECT b.y FROM l b) s";
    let plain = sql.replace("MATERIALIZED ", "");
    assert_eq!(try_rows(&ctx, sql).await, try_rows(&ctx, &plain).await);
}
