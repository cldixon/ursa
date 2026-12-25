//! Subqueries outside a plain `WHERE` condition (URSA-179, URSA-217), which
//! `ursa_engine`'s `planner_fixes::subqueries` turns into joins. The rows
//! expected are DuckDB's.

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;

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

/// `t` has a NULL key, `u` has none, and `n` has a NULL to be looked for.
async fn tables() -> SessionContext {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE t AS SELECT * FROM (VALUES (1,'a'),(2,'b'),(3,'c'),(NULL,'d')) v(id, k);
         CREATE TABLE u AS SELECT * FROM (VALUES (1,10),(1,20),(2,30)) v(id, x);
         CREATE TABLE n AS SELECT * FROM (VALUES (1,'a'),(NULL,'b')) v(id, k)",
    )
    .await;
    ctx
}

#[tokio::test]
async fn exists_and_in_are_values() {
    let ctx = tables().await;
    for (value, expected) in [
        (
            "EXISTS (SELECT 1 FROM u WHERE u.id = t.id)",
            ["true", "true", "false", "false"],
        ),
        (
            "NOT EXISTS (SELECT 1 FROM u WHERE u.id = t.id AND u.x > 10)",
            ["false", "false", "true", "true"],
        ),
        ("EXISTS (SELECT 1 FROM u)", ["true"; 4]),
        ("EXISTS (SELECT 1 FROM u WHERE x > 99)", ["false"; 4]),
        // A group of no rows has a count.
        (
            "EXISTS (SELECT count(*) FROM u WHERE u.id = t.id)",
            ["true"; 4],
        ),
        (
            "EXISTS (SELECT count(*) FROM u WHERE u.id = t.id HAVING count(*) > 1)",
            ["true", "false", "false", "false"],
        ),
        (
            "id IN (SELECT id FROM u)",
            ["true", "true", "false", "NULL"],
        ),
        (
            "id NOT IN (SELECT id FROM u)",
            ["false", "false", "true", "NULL"],
        ),
        // A NULL in the subquery: not found is not known.
        ("id IN (SELECT id FROM n)", ["true", "NULL", "NULL", "NULL"]),
        // Of no rows, even NULL is not one.
        ("id IN (SELECT id FROM u WHERE x > 99)", ["false"; 4]),
        // Correlated, so the NULL counts for its own row only.
        (
            "id NOT IN (SELECT n.id FROM n WHERE n.k = t.k)",
            ["false", "NULL", "true", "true"],
        ),
        (
            "id IN (SELECT count(*) FROM u WHERE u.id = t.id)",
            ["false", "false", "false", "NULL"],
        ),
        (
            "CASE WHEN id IN (SELECT id FROM u) THEN 'in' ELSE 'out' END",
            ["in", "in", "out", "out"],
        ),
    ] {
        let sql = format!("SELECT {value} AS v FROM t ORDER BY k");
        assert_eq!(rows(&ctx, &sql).await, expected, "{value}");
    }
}

#[tokio::test]
async fn subqueries_in_aggregates_windows_sorts_and_joins() {
    let ctx = tables().await;
    for (sql, expected) in [
        (
            "SELECT count(*) FILTER (WHERE EXISTS (SELECT 1 FROM u WHERE u.id = t.id)),
                    count(*) FILTER (WHERE id NOT IN (SELECT id FROM u)) FROM t",
            vec!["2 1"],
        ),
        (
            "SELECT id IN (SELECT id FROM u) AS found, count(*) FROM t GROUP BY 1
             ORDER BY 1 NULLS LAST",
            vec!["false 1", "true 2", "NULL 1"],
        ),
        (
            "SELECT t.id, count(*) AS c, (SELECT count(*) FROM u WHERE u.id = t.id) AS n
             FROM t GROUP BY ALL ORDER BY 1 NULLS LAST",
            vec!["1 1 2", "2 1 1", "3 1 0", "NULL 1 0"],
        ),
        (
            "SELECT k, sum(CASE WHEN EXISTS (SELECT 1 FROM u WHERE u.id = t.id) THEN 1 ELSE 0 END)
                 OVER (ORDER BY k) AS n FROM t ORDER BY k",
            vec!["a 1", "b 2", "c 2", "d 2"],
        ),
        (
            "SELECT k FROM t ORDER BY EXISTS (SELECT 1 FROM u WHERE u.id = t.id), k DESC",
            vec!["d", "c", "b", "a"],
        ),
        // In a join's condition: of one side, and of both.
        (
            "SELECT t.id, u.x FROM t JOIN u
               ON u.id = t.id AND u.x = (SELECT max(x) FROM u u2 WHERE u2.id = t.id) ORDER BY 1",
            vec!["1 20", "2 30"],
        ),
        (
            "SELECT t.id, u.x FROM t LEFT JOIN u
               ON u.id = t.id AND EXISTS (SELECT 1 FROM n WHERE n.id = u.id) ORDER BY 1, 2",
            vec!["1 10", "1 20", "2 NULL", "3 NULL", "NULL NULL"],
        ),
        (
            "SELECT t.id, u.x FROM t JOIN u
               ON EXISTS (SELECT 1 FROM u u2 WHERE u2.id = t.id AND u2.x = u.x) ORDER BY 1, 2",
            vec!["1 10", "1 20", "2 30"],
        ),
    ] {
        assert_eq!(rows(&ctx, sql).await, expected, "{sql}");
    }
}

/// Conditions of `WHERE` that DataFusion took for false, or for true, where
/// they are NULL, and one it refused.
#[tokio::test]
async fn where_conditions_with_subqueries_keep_their_nulls() {
    let ctx = tables().await;
    for (condition, expected) in [
        ("id NOT IN (SELECT id FROM n) OR k = 'c'", vec!["c"]),
        ("NOT (id IN (SELECT id FROM n)) OR k = 'c'", vec!["c"]),
        ("(id IN (SELECT id FROM n)) IS NULL", vec!["b", "c", "d"]),
        (
            "EXISTS (SELECT count(*) FROM u WHERE u.id = t.id)",
            vec!["a", "b", "c", "d"],
        ),
        (
            "id NOT IN (SELECT n.id FROM n WHERE n.k = t.k AND n.k < 'z')",
            vec!["c", "d"],
        ),
    ] {
        let sql = format!("SELECT k FROM t WHERE {condition} ORDER BY k");
        assert_eq!(rows(&ctx, &sql).await, expected, "{condition}");
    }
}

#[tokio::test]
async fn unaliased_subqueries_are_named_by_their_text() {
    let ctx = tables().await;
    let sql = "SELECT (SELECT count(*) FROM t), (SELECT count(*) FROM u), (SELECT 1) + 1";
    assert_eq!(rows(&ctx, sql).await, ["4 3 2"]);
    let (statement, text) = ursa_sql::parse_sql_with_text_for(&ctx, sql)
        .unwrap()
        .remove(0);
    let frame = ursa_sql::execute_with_text(&ctx, statement, &text)
        .await
        .unwrap();
    assert_eq!(
        frame.schema().field_names(),
        [
            "(SELECT count(*) FROM t)",
            "(SELECT count(*) FROM u)",
            "(SELECT 1) + 1"
        ]
    );
}
