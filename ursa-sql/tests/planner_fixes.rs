//! Queries DataFusion plans wrongly, which `ursa_engine`'s `planner_fixes`
//! corrects (URSA-219, URSA-214), and views over `GRAPH_TABLE` in a database
//! opened again (URSA-213). The rows expected are DuckDB's.

use std::time::Duration;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;
use ursa_engine::database::OpenOptions;

/// Run every statement in `sql`; the rows of the last one, a line each, as
/// `1 2 NULL`.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let mut batches = Vec::new();
    for (statement, text) in ursa_sql::parse_sql_with_text_for(ctx, sql).unwrap() {
        batches = ursa_sql::execute_with_text(ctx, statement, &text)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)))
            .collect()
            .await
            .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)));
    }
    let table = pretty_format_batches(&batches).unwrap().to_string();
    table
        .lines()
        .skip(3)
        .filter(|line| line.starts_with('|'))
        .map(|line| {
            let cells = line.trim_matches('|').split('|').map(str::trim);
            let cells = cells.map(|cell| if cell.is_empty() { "NULL" } else { cell });
            cells.collect::<Vec<_>>().join(" ")
        })
        .collect()
}

async fn sorted(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let mut rows = rows(ctx, sql).await;
    rows.sort();
    rows
}

// ---- Join conditions (URSA-219, A) ----------------------------------------

#[tokio::test]
async fn a_join_condition_over_three_tables_is_kept_after_a_cross_join() {
    let ctx = ursa_engine::new_session();
    let tables = "WITH d AS (SELECT 7 AS a, 8 AS b),
             s AS (SELECT * FROM (VALUES (0),(1)) t(k)),
             x AS (SELECT * FROM (VALUES (7,1)) t(g,v)),
             y AS (SELECT * FROM (VALUES (8,1),(8,9)) t(g,v))";
    for joins in [
        "d CROSS JOIN s JOIN x ON x.g = d.a JOIN y ON y.g = d.b AND y.v = x.v + s.k",
        "d CROSS JOIN s JOIN x ON x.g = d.a JOIN y ON y.g = d.b WHERE y.v = x.v + s.k",
        "d CROSS JOIN s JOIN x ON x.g = d.a \
         JOIN y ON y.g = d.b AND y.v IS NOT DISTINCT FROM x.v + s.k",
    ] {
        assert_eq!(
            rows(
                &ctx,
                &format!("{tables} SELECT s.k, x.v AS xv, y.v AS yv FROM {joins} ORDER BY 1, 2, 3")
            )
            .await,
            ["0 1 1"],
            "{joins}"
        );
    }
}

/// `=` and `IS NOT DISTINCT FROM` in one tree of joins each keep their way
/// with NULLs.
#[tokio::test]
async fn joins_that_compare_nulls_differently_are_not_mixed() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE a AS SELECT * FROM (VALUES (1),(NULL)) t(x);
         CREATE TABLE b AS SELECT * FROM (VALUES (1),(NULL)) t(y);
         CREATE TABLE c AS SELECT * FROM (VALUES (1),(NULL)) t(z);",
    )
    .await;
    for (joins, expected) in [
        (
            "a JOIN b ON a.x = b.y JOIN c ON c.z IS NOT DISTINCT FROM b.y",
            vec!["1 1 1"],
        ),
        (
            "a JOIN b ON a.x IS NOT DISTINCT FROM b.y JOIN c ON c.z = b.y",
            vec!["1 1 1"],
        ),
        (
            "a CROSS JOIN c JOIN b ON a.x IS NOT DISTINCT FROM b.y WHERE c.z = a.x",
            vec!["1 1 1"],
        ),
        (
            "a JOIN b ON a.x IS NOT DISTINCT FROM b.y JOIN c ON c.z IS NOT DISTINCT FROM b.y",
            vec!["1 1 1", "NULL NULL NULL"],
        ),
    ] {
        let sql = format!("SELECT x, y, z FROM {joins}");
        assert_eq!(sorted(&ctx, &sql).await, expected, "{joins}");
    }
}

/// The rule still does its work: a cross join the conditions can avoid is
/// not planned.
#[tokio::test]
async fn cross_joins_are_still_avoided() {
    let ctx = ursa_engine::new_session();
    let plan = rows(
        &ctx,
        "CREATE TABLE a AS SELECT * FROM (VALUES (1),(2)) t(x);
         CREATE TABLE b AS SELECT * FROM (VALUES (1),(2)) t(y);
         CREATE TABLE c AS SELECT * FROM (VALUES (1),(2)) t(z);
         EXPLAIN SELECT * FROM a, b, c WHERE (a.x = c.z AND c.z = b.y AND a.x > 0)
           OR (a.x = c.z AND c.z = b.y AND b.y > 1);",
    )
    .await
    .join("\n");
    assert!(plan.contains("Inner Join: "), "{plan}");
    assert!(!plan.contains("Cross Join"), "{plan}");
}

// ---- Functional dependencies (URSA-219, B) --------------------------------

/// `q`, grouped by `g` and `k` over a join of a relation grouped by `g`.
async fn grouped_join() -> SessionContext {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE l AS SELECT * FROM (VALUES (1),(1)) t(g);
         CREATE TABLE s AS SELECT * FROM (VALUES (0),(1),(2)) t(k);
         CREATE VIEW q AS
           WITH d AS (SELECT g, count(*) AS n FROM l GROUP BY g)
           SELECT d.g, s.k, count(*) AS c
           FROM d CROSS JOIN s JOIN l ON l.g = d.g
           GROUP BY d.g, s.k;",
    )
    .await;
    ctx
}

#[tokio::test]
async fn an_order_by_key_is_kept_after_a_grouped_join() {
    let ctx = grouped_join().await;
    assert_eq!(
        rows(
            &ctx,
            "WITH d AS (SELECT g, count(*) AS n FROM l GROUP BY g)
             SELECT d.g, s.k, count(*) AS c
             FROM d CROSS JOIN s JOIN l ON l.g = d.g
             GROUP BY d.g, s.k ORDER BY d.g, s.k DESC"
        )
        .await,
        ["1 2 2", "1 1 2", "1 0 2"]
    );
    assert_eq!(
        rows(&ctx, "SELECT * FROM q ORDER BY g, k DESC").await,
        ["1 2 2", "1 1 2", "1 0 2"]
    );
}

#[tokio::test]
async fn a_key_of_a_grouped_join_is_not_taken_for_unique() {
    let ctx = grouped_join().await;
    for (sql, expected) in [
        ("SELECT DISTINCT g FROM q", vec!["1"]),
        ("SELECT count(*) FROM (SELECT DISTINCT g FROM q)", vec!["1"]),
        // A group for each k, though k is not selected.
        ("SELECT sum(c) FROM q GROUP BY g, k", vec!["2", "2", "2"]),
        ("SELECT g, sum(c) FROM q GROUP BY g", vec!["1 6"]),
        ("SELECT count(l.g) FROM l JOIN q ON l.g = q.g", vec!["6"]),
        (
            "SELECT count(*) FROM (SELECT l.g FROM l LEFT JOIN q ON l.g = q.g)",
            vec!["6"],
        ),
    ] {
        assert_eq!(rows(&ctx, sql).await, expected, "{sql}");
    }
}

/// What a key does determine may still be selected without grouping by it.
#[tokio::test]
async fn a_column_a_group_key_determines_can_still_be_selected() {
    let ctx = grouped_join().await;
    let grouped = "(SELECT g, count(*) AS n FROM l GROUP BY g) d";
    assert_eq!(
        sorted(
            &ctx,
            &format!("SELECT d.g, d.n, s.k FROM {grouped} CROSS JOIN s GROUP BY d.g, s.k")
        )
        .await,
        ["1 2 0", "1 2 1", "1 2 2"]
    );
    // And after an unnest.
    assert_eq!(
        rows(
            &ctx,
            &format!(
                "SELECT g, n, count(*) FROM
                   (SELECT g, n, unnest([5, 6, 7]) AS u FROM {grouped}) GROUP BY g"
            )
        )
        .await,
        ["1 2 3"]
    );
}

#[tokio::test]
async fn a_key_is_not_unique_after_unnest() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE s AS SELECT * FROM (VALUES (0),(1),(2)) t(k);
         CREATE VIEW q AS SELECT g, unnest(ks) AS k
           FROM (SELECT k % 1 AS g, array_agg(k) AS ks FROM s GROUP BY k % 1);",
    )
    .await;
    for (sql, expected) in [
        (
            "SELECT * FROM q ORDER BY g, k DESC",
            vec!["0 2", "0 1", "0 0"],
        ),
        ("SELECT DISTINCT g FROM q", vec!["0"]),
        ("SELECT count(*) FROM q GROUP BY g, k", vec!["1", "1", "1"]),
        ("SELECT count(s.k) FROM s JOIN q ON s.k = q.g", vec!["3"]),
    ] {
        assert_eq!(rows(&ctx, sql).await, expected, "{sql}");
    }
}

/// NULLs are not equal to one another in a `UNIQUE` column.
#[tokio::test]
async fn a_unique_column_with_nulls_is_not_a_key() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE t (id INT UNIQUE, v INT) AS VALUES (NULL,1),(NULL,3),(NULL,2),(7,0);",
    )
    .await;
    assert_eq!(
        rows(&ctx, "SELECT * FROM t ORDER BY id, v").await,
        ["7 0", "NULL 1", "NULL 2", "NULL 3"]
    );
    assert_eq!(
        rows(&ctx, "SELECT count(*) FROM t GROUP BY id, v").await,
        ["1", "1", "1", "1"]
    );
}

// ---- GRAPH_TABLE in a UNION ALL (URSA-214) ---------------------------------

const TIES: &str = "CREATE VIEW ties AS SELECT * FROM (VALUES (1,2),(2,3)) v(src,dst);
    CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));";

#[tokio::test]
async fn graph_tables_of_different_patterns_can_be_aggregated_together() {
    let ctx = ursa_engine::new_session();
    rows(&ctx, TIES).await;
    let out = "SELECT x FROM GRAPH_TABLE (g MATCH (a)-[e]->(b) COLUMNS (element_id(a) AS x))";
    let back = "SELECT x FROM GRAPH_TABLE (g MATCH (a)<-[e]-(b) COLUMNS (element_id(a) AS x))";
    for (sql, expected) in [
        (
            format!("SELECT count(*) FROM ({out} UNION ALL {back})"),
            vec!["4"],
        ),
        (
            format!("SELECT x, count(*) FROM ({out} UNION ALL {back}) GROUP BY x"),
            vec!["1 1", "2 2", "3 1"],
        ),
        (format!("{out} UNION {back}"), vec!["1", "2", "3"]),
        // A branch that is no graph's, whose column has no role.
        (
            format!("SELECT x, count(*) FROM ({out} UNION ALL SELECT 2) GROUP BY x"),
            vec!["1 1", "2 2"],
        ),
        (
            format!("SELECT 1 WHERE 4 = (SELECT count(*) FROM ({out} UNION ALL {back}))"),
            vec!["1"],
        ),
    ] {
        assert_eq!(sorted(&ctx, &sql).await, expected, "{sql}");
    }
}

// ---- Views over GRAPH_TABLE, reopened (URSA-213) ----------------------------

#[tokio::test]
async fn a_view_over_graph_table_works_after_the_database_is_reopened() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ties.csv"), "src,dst\n1,2\n2,3\n").unwrap();
    let file = dir.path().join("t.ursa");
    let csv = dir.path().join("ties.csv");
    let options = OpenOptions::default();
    let open = || ursa_sql::open_session(&file, &options);

    let ctx = open().await.unwrap();
    rows(
        &ctx,
        &format!(
            "CREATE VIEW ties AS SELECT * FROM read_csv('{}');
             CREATE PROPERTY GRAPH g
               EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));
             CREATE VIEW friends AS SELECT * FROM GRAPH_TABLE (g MATCH (a)-[e]->(b)
               COLUMNS (element_id(a) AS x, element_id(b) AS y, 'it''s' AS quoted));
             -- With a file of its own, whose path is stored relative.
             CREATE VIEW both AS SELECT x FROM friends
               UNION ALL SELECT src FROM read_csv('{}')
               UNION ALL SELECT x FROM GRAPH TABLE (g MATCH (a) COLUMNS (element_id(a) AS x));",
            csv.display(),
            csv.display()
        ),
    )
    .await;
    // One process at a time writes to a database, so close it first.
    drop(ctx);
    // Twice: reopening does not change what is stored.
    for _ in 0..2 {
        let ctx = open().await.unwrap();
        assert_eq!(
            sorted(&ctx, "SELECT * FROM friends").await,
            ["1 2 it's", "2 3 it's"]
        );
        assert_eq!(rows(&ctx, "SELECT count(*) FROM both").await, ["7"]);
        rows(
            &ctx,
            "CREATE OR REPLACE VIEW again AS SELECT count(*) AS n FROM friends",
        )
        .await;
    }
}

// ---- Filters pushed down by name ------------------------------------------

/// The filter that a semi join makes for `a.id` is not put on another
/// table's `id`: all the rows were lost where that table was read.
#[tokio::test]
async fn a_dynamic_filter_reaches_the_column_it_is_on() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ursa_engine::new_session();
    for (name, columns, values) in [
        ("operator", "id", "('CO 1'), ('CO 2')"),
        ("aircraft", "id", "('AC 1'), ('AC 2'), ('AC 3')"),
        (
            "operated_by",
            "src, dst",
            "('AC 1','CO 1'), ('AC 2','CO 2'), ('AC 3','CO 1')",
        ),
        (
            "registered_as",
            "src, dst",
            "('AC 1','M 1'), ('AC 2','M 2'), ('AC 3','M 1')",
        ),
        // The key it is matched by is not its first column of that name.
        (
            "swapped",
            "id, aircraft",
            "('AC 3','AC 1'), ('AC 1','AC 2'), ('AC 2','AC 3')",
        ),
    ] {
        let file = dir.path().join(format!("{name}.parquet"));
        rows(
            &ctx,
            &format!(
                "COPY (SELECT * FROM (VALUES {values}) v({columns})) TO '{0}';
                 CREATE VIEW {name} AS SELECT * FROM '{0}'",
                file.display()
            ),
        )
        .await;
    }
    for partitions in [1, 4] {
        rows(
            &ctx,
            &format!("SET datafusion.execution.target_partitions = {partitions}"),
        )
        .await;
        for (sql, expected) in [
            (
                "SELECT o.id AS operator, a.id AS aircraft
                 FROM operator o
                 JOIN operated_by ob ON ob.dst = o.id
                 JOIN aircraft a ON a.id = ob.src
                 JOIN registered_as ra ON ra.src = a.id
                 WHERE a.id IN (SELECT 'AC 2')",
                "CO 2 AC 2",
            ),
            (
                "SELECT o.id AS operator, a.id AS aircraft
                 FROM operator o JOIN operated_by ob ON ob.dst = o.id
                 JOIN (SELECT id FROM aircraft WHERE id IN (SELECT aircraft FROM swapped)) a
                   ON a.id = ob.src
                 WHERE a.id IN (SELECT 'AC 2')",
                "CO 2 AC 2",
            ),
            (
                "SELECT s.n, a.id FROM aircraft a
                 JOIN (SELECT o.id AS oid, x.id, count(*) AS n FROM operator o
                       CROSS JOIN swapped x GROUP BY o.id, x.id) s ON s.id = a.id
                 WHERE a.id IN (SELECT 'AC 2') AND s.oid = 'CO 1'",
                "1 AC 2",
            ),
        ] {
            assert_eq!(rows(&ctx, sql).await, [expected], "{sql}");
        }
    }
}

// ---- Joins that wait for one another --------------------------------------

/// URSA-230: a join whose build side is empty for some partitions does not
/// read those of its probe side, and a collected join there waited for them.
#[tokio::test(flavor = "multi_thread")]
async fn a_join_does_not_wait_for_a_partition_that_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ursa_engine::new_session();
    for (name, query) in [
        ("b", "SELECT value AS k FROM range(0, 1000000)"),
        (
            "c",
            "SELECT value AS k, value % 1000 AS x FROM range(0, 1500000)",
        ),
        (
            "d",
            "SELECT value AS x, 'name' || value AS name FROM range(0, 1000)",
        ),
    ] {
        let file = dir.path().join(format!("{name}.parquet"));
        rows(
            &ctx,
            &format!(
                "COPY ({query}) TO '{0}'; CREATE VIEW {name} AS SELECT * FROM '{0}'",
                file.display()
            ),
        )
        .await;
    }
    for partitions in [2, 4, 8] {
        rows(
            &ctx,
            &format!("SET datafusion.execution.target_partitions = {partitions}"),
        )
        .await;
        let asked = "(SELECT k FROM b WHERE k % 500000 = 123)";
        let joined = "(SELECT b.k, d.name FROM b JOIN c ON b.k = c.k JOIN d ON d.x = c.x)";
        for sql in [
            format!("SELECT a.k, g.name FROM {asked} a JOIN {joined} g ON a.k = g.k ORDER BY 1"),
            format!("SELECT k, name FROM {joined} WHERE k IN {asked} ORDER BY 1"),
        ] {
            let answer = tokio::time::timeout(Duration::from_secs(60), rows(&ctx, &sql))
                .await
                .unwrap_or_else(|_| panic!("{partitions} partitions: no answer to {sql}"));
            assert_eq!(
                answer,
                ["123 name123", "500123 name123"],
                "{partitions}: {sql}"
            );
        }
    }
}

// ---- The side of a cross join held in memory (URSA-231) ---------------------

/// The cross join of `sql`'s plan and the operator that reads its left
/// input, which it holds in memory.
async fn held(ctx: &SessionContext, sql: &str) -> String {
    let plan = rows(ctx, &format!("EXPLAIN {sql}")).await.join("\n");
    let (_, below) = plan
        .split_once("CrossJoinExec")
        .unwrap_or_else(|| panic!("{plan}"));
    below.to_string()
}

#[tokio::test]
async fn a_cross_join_holds_the_input_of_fewer_rows_when_no_column_of_the_other_is_used() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "SET datafusion.explain.format = 'indent';
         CREATE TABLE big AS SELECT value AS i FROM generate_series(1, 20000);
         CREATE TABLE three AS SELECT * FROM (VALUES (1),(2),(3)) t(x);",
    )
    .await;
    // `three` is one batch, and `big` more: the first scan is what is held.
    for from in ["big CROSS JOIN three", "three CROSS JOIN big"] {
        let sql = format!("SELECT x, count(*) FROM {from} GROUP BY x ORDER BY x");
        assert_eq!(
            rows(&ctx, &sql).await,
            ["1 20000", "2 20000", "3 20000"],
            "{from}"
        );
        let held = held(&ctx, &sql).await;
        let sizes: Vec<&str> = held.split("partition_sizes=").skip(1).collect();
        assert_eq!(sizes.len(), 2, "{held}");
        assert!(sizes[0].starts_with("[1]"), "{from}: {held}");
    }
}

#[tokio::test]
async fn a_cross_join_of_unknown_size_with_one_row_holds_the_one_row() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "SET datafusion.explain.format = 'indent';
         CREATE TABLE e AS SELECT value AS a, value % 7 AS b FROM generate_series(1, 9000);
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (a) DESTINATION KEY (b));
         CREATE TABLE params AS SELECT 'g' AS name, 2 AS least;",
    )
    .await;
    // Under an aggregate, through a projection of both.
    let sql = "SELECT name, count(*), max(total) - 1 FROM (
                 SELECT name, degree + least AS total FROM degree(g) CROSS JOIN params)
               GROUP BY name";
    assert_eq!(rows(&ctx, sql).await, ["g 9001 2"]);
    let plan = held(&ctx, sql).await;
    let (one, graph) = (plan.find("DataSourceExec"), plan.find("GraphAlgorithm"));
    assert!(one.is_some() && one < graph, "{plan}");
    // Where its order shows, the function's rows stay in it.
    let sql = "SELECT id, least FROM degree(g) CROSS JOIN params";
    let plan = held(&ctx, sql).await;
    let (one, graph) = (plan.find("DataSourceExec"), plan.find("GraphAlgorithm"));
    assert!(graph.is_some() && graph < one, "{plan}");
    let alone = rows(&ctx, "SELECT id, 2 FROM degree(g)").await;
    assert_eq!(rows(&ctx, sql).await, alone);
}

#[tokio::test]
async fn a_cross_join_stays_as_written_when_join_reordering_is_off() {
    let ctx = ursa_engine::new_session();
    let sql = "SELECT x, count(*) FROM big CROSS JOIN one GROUP BY x";
    rows(
        &ctx,
        "SET datafusion.explain.format = 'indent';
         SET datafusion.optimizer.join_reordering = false;
         CREATE TABLE big AS SELECT value AS i FROM generate_series(1, 20000);
         CREATE TABLE one AS SELECT 5 AS x;",
    )
    .await;
    assert_eq!(rows(&ctx, sql).await, ["5 20000"]);
    let held = held(&ctx, sql).await;
    assert!(
        !held
            .split("partition_sizes=")
            .nth(1)
            .unwrap()
            .starts_with("[1]"),
        "{held}"
    );
}

// ---- A join that collects a build side of millions of rows (URSA-231) -------

#[tokio::test]
async fn a_join_of_a_whole_table_is_not_collected_as_if_it_were_small() {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "SET datafusion.explain.format = 'indent';
         SET datafusion.execution.target_partitions = 4;
         CREATE TABLE person AS SELECT value AS id FROM generate_series(1, 1000);
         CREATE TABLE message AS
           SELECT value AS id, value % 1000 + 1 AS creator_id FROM generate_series(1, 300000);
         CREATE TABLE likes AS
           SELECT value % 300000 + 1 AS message_id, value % 1000 + 1 AS person_id
           FROM generate_series(1, 400000);",
    )
    .await;
    // Every message has its person: the first join gives 300,000 rows, not
    // the 1,000 it is estimated at, and the join above does not build them
    // into one hash table.
    let chain = "FROM person p JOIN message m ON m.creator_id = p.id
                 JOIN likes l ON l.message_id = m.id
                 JOIN person q ON q.id = l.person_id";
    let sql = format!("SELECT count(*), sum(p.id + q.id) {chain}");
    assert_eq!(rows(&ctx, &sql).await, ["400000 400400000"]);
    let plan = rows(&ctx, &format!("EXPLAIN {sql}")).await.join("\n");
    for (at, _) in plan.match_indices("mode=CollectLeft") {
        // What a collected join builds is a table, not a join.
        let build = plan[at..].lines().nth(1).unwrap_or_default();
        assert!(build.contains("DataSourceExec"), "{plan}");
    }
    assert!(plan.contains("mode=Partitioned"), "{plan}");

    // With one person asked for, the join to the messages is small and stays
    // collected.
    let sql = format!("SELECT count(*) {chain} WHERE p.id = 7");
    assert_eq!(rows(&ctx, &sql).await, ["400"]);
    let plan = rows(&ctx, &format!("EXPLAIN {sql}")).await.join("\n");
    let small = "mode=CollectLeft, join_type=Inner, on=[(id@0, creator_id@1)]";
    assert!(plan.contains(small), "{plan}");

    // Without join reordering the plan is DataFusion's.
    rows(&ctx, "SET datafusion.optimizer.join_reordering = false").await;
    let sql = format!("SELECT count(*) {chain}");
    assert_eq!(rows(&ctx, &sql).await, ["400000"]);
}

// ---- A filter above a total (URSA-170) -------------------------------------

#[tokio::test]
async fn a_filter_on_a_constant_column_drops_the_row_of_a_total() {
    let ctx = ursa_engine::new_session();
    rows(&ctx, "CREATE TABLE v AS VALUES (1), (2)").await;
    let none: Vec<String> = Vec::new();
    for sql in [
        // The issue's two queries.
        "SELECT * FROM (SELECT false AS x, n FROM (SELECT count(*) AS n FROM v) AS c) WHERE x",
        "SELECT * FROM (SELECT 'a' AS x, n FROM (SELECT count(*) AS n FROM v) AS c) WHERE x = 'b'",
        // The constant beside the aggregate, and under two filters.
        "SELECT * FROM (SELECT false AS x, count(*) AS n FROM v) WHERE x",
        "SELECT * FROM (SELECT * FROM (SELECT false AS x, 1 AS y, count(*) AS n FROM v)
          WHERE y = 1) WHERE x",
        "SELECT count(*) AS n FROM v HAVING false",
        // As SUMMARIZE PROPERTY GRAPH met it: one arm of a UNION ALL.
        "SELECT n FROM (SELECT true AS is_vertex, count(*) AS n FROM v WHERE column1 = 1
                        UNION ALL SELECT false, count(*) FROM v) WHERE NOT is_vertex AND n = 1",
    ] {
        assert_eq!(rows(&ctx, sql).await, none, "{sql}");
    }
    // A condition that holds keeps the row, with the count of every row.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM (SELECT true AS x, count(*) AS n FROM v) WHERE x"
        )
        .await,
        ["true 2"]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT n FROM (SELECT true AS is_vertex, count(*) AS n FROM v WHERE column1 = 1
                            UNION ALL SELECT false, count(*) FROM v) WHERE NOT is_vertex"
        )
        .await,
        ["2"]
    );
}

#[tokio::test]
async fn a_filter_on_a_group_key_is_still_moved_below_the_aggregate() {
    let ctx = ursa_engine::new_session();
    rows(&ctx, "CREATE TABLE v AS VALUES (1), (2)").await;
    let plan = rows(
        &ctx,
        "EXPLAIN SELECT * FROM (SELECT column1 AS a, count(*) AS n FROM v GROUP BY column1)
         WHERE a = 1",
    )
    .await
    .join("\n");
    let logical = plan.split("physical_plan").next().unwrap();
    let filter = logical.find("column1 = Int64(1)").expect(&plan);
    let aggregate = logical.find("Aggregate:").expect(&plan);
    assert!(aggregate < filter, "{plan}");
}

/// A field of a struct read from a subquery that gives a column a new value
/// under its old name: DataFusion's `push_down_leaf_projections` read the
/// field of the table's column instead, through the projection that
/// redefines it, and refused the query (URSA-143).
#[tokio::test]
async fn a_field_of_a_column_a_subquery_redefines() {
    let ctx = ursa_engine::new_session();
    let table = "CREATE TABLE t AS SELECT * FROM (VALUES ({x: 'old'}, 'a', 1), ({x: 'older'}, 'b', 2)) v (s, id, n)";
    rows(&ctx, table).await;
    // The table's column has the field too.
    let sql = "SELECT s['x'] FROM (SELECT named_struct('x', upper(s['x'])) AS s, n FROM t) q";
    assert_eq!(sorted(&ctx, sql).await, ["OLD", "OLDER"]);
    let sql = "SELECT q.s['x'], n FROM (SELECT named_struct('x', upper(s['x'])) AS s, n FROM t) q \
               WHERE n < 2 ORDER BY n";
    assert_eq!(rows(&ctx, sql).await, ["OLD 1"]);
    let sql =
        "SELECT s['x'], n FROM (SELECT CASE WHEN n > 0 THEN named_struct('x', upper(s['x'])) \
               ELSE s END AS s, n FROM t) WHERE n < 2";
    assert_eq!(rows(&ctx, sql).await, ["OLD 1"]);
    // The column it read was no struct: "Cannot access field".
    let sql = "SELECT id['x'], n FROM (SELECT named_struct('x', id) AS id, n FROM t) WHERE n < 2";
    assert_eq!(rows(&ctx, sql).await, ["a 1"]);
    // One that keeps its columns' names for the columns themselves is as before.
    let sql = "SELECT s['x'] FROM (SELECT s, n FROM t) WHERE n > 1";
    assert_eq!(rows(&ctx, sql).await, ["older"]);
}
