//! A row value before `IN (subquery)` or `NOT IN (subquery)` (URSA-165), as
//! DuckDB and Postgres take it. The expected rows are DuckDB 2.0.1's on the
//! same data, NULLs included.

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::prelude::SessionContext;

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<String>> {
    let mut rows = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        rows.clear();
        let batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
        let options = FormatOptions::default().with_null("NULL");
        for batch in &batches {
            let formatters: Vec<_> = batch
                .columns()
                .iter()
                .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
                .collect();
            for row in 0..batch.num_rows() {
                let cells: Vec<_> = formatters
                    .iter()
                    .map(|f| f.value(row).to_string())
                    .collect();
                rows.push(cells.join(","));
            }
        }
    }
    Ok(rows)
}

async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)))
}

async fn err(ctx: &SessionContext, sql: &str) -> String {
    match run(ctx, sql).await {
        Ok(rows) => panic!("{sql} should fail; it gave {rows:?}"),
        Err(e) => ursa_engine::user_message(&e),
    }
}

async fn tables() -> SessionContext {
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        "CREATE TABLE l AS SELECT * FROM (VALUES (1, 2), (1, NULL), (NULL, NULL), (NULL, 6), \
           (5, 6), (3, 4), (7, 8)) t(a, b);
         CREATE TABLE r AS SELECT * FROM (VALUES (1, 2), (5, NULL), (9, 8)) t(x, y)",
    )
    .await;
    ctx
}

#[tokio::test]
async fn the_issues_repro_runs() {
    let ctx = ursa_engine::new_session();
    assert_eq!(
        rows(&ctx, "SELECT 1 WHERE (1, 2) IN (SELECT 1, 2)").await,
        ["1"]
    );
    assert!(rows(&ctx, "SELECT 1 WHERE (1, 2) NOT IN (SELECT 1, 2)")
        .await
        .is_empty());
}

#[tokio::test]
async fn in_and_not_in_give_duckdbs_rows_with_nulls() {
    let ctx = tables().await;
    for (sql, expected) in [
        (
            "SELECT * FROM l WHERE (a, b) IN (SELECT x, y FROM r) ORDER BY a, b",
            vec!["1,2"],
        ),
        // (1, NULL) against (1, 2), (5, 6) against (5, NULL): NULL, not true.
        (
            "SELECT * FROM l WHERE (a, b) NOT IN (SELECT x, y FROM r) ORDER BY a, b",
            vec!["3,4", "7,8"],
        ),
        (
            "SELECT * FROM l WHERE NOT ((a, b) IN (SELECT x, y FROM r)) ORDER BY a, b",
            vec!["3,4", "7,8"],
        ),
        // (9, NULL) differs from every row whose first column is not 9.
        (
            "SELECT * FROM l WHERE (a, b) NOT IN (SELECT 9, NULL) ORDER BY a, b",
            vec!["1,2", "1,NULL", "3,4", "5,6", "7,8"],
        ),
        // Nothing to be in: every row, NULLs too.
        (
            "SELECT * FROM l WHERE (a, b) NOT IN (SELECT x, y FROM r WHERE false) \
             ORDER BY a NULLS LAST, b NULLS LAST",
            vec!["1,2", "1,NULL", "3,4", "5,6", "7,8", "NULL,6", "NULL,NULL"],
        ),
        // With other conditions.
        (
            "SELECT * FROM l WHERE a > 2 AND (b, a) NOT IN (SELECT y, x FROM r WHERE x < 7) \
             ORDER BY a",
            vec!["3,4", "7,8"],
        ),
        (
            "SELECT a, count(*) FROM l GROUP BY a HAVING (a, a + 1) NOT IN (SELECT x, x + 1 FROM r) \
             ORDER BY a",
            vec!["3,1", "7,1"],
        ),
        // Three columns, and four (one subquery comparing every pair).
        (
            "SELECT * FROM (VALUES (1, 2, 3), (1, NULL, 3), (4, 5, 6)) t(a, b, c) \
             WHERE (a, b, c) NOT IN (SELECT 1, 9, 3) ORDER BY a",
            vec!["1,2,3", "4,5,6"],
        ),
        (
            "SELECT * FROM (VALUES (1, 2, 3, 4), (1, NULL, 3, 4), (4, 5, 6, 7)) t(a, b, c, d) \
             WHERE (a, b, c, d) NOT IN (SELECT 1, 9, 3, 4) ORDER BY a",
            vec!["1,2,3,4", "4,5,6,7"],
        ),
        (
            "SELECT * FROM (VALUES (1, 2, 3, 4), (1, NULL, 3, 4), (4, 5, 6, 7)) t(a, b, c, d) \
             WHERE (a, b, c, d) IN (SELECT 1, 2, 3, 4 UNION ALL SELECT 4, 5, 6, 7) ORDER BY a",
            vec!["1,2,3,4", "4,5,6,7"],
        ),
    ] {
        assert_eq!(rows(&ctx, sql).await, expected, "{sql}");
    }
}

#[tokio::test]
async fn elsewhere_it_is_refused_with_what_to_write() {
    let ctx = tables().await;
    for sql in [
        "SELECT (a, b) IN (SELECT x, y FROM r) FROM l",
        "SELECT * FROM l WHERE a = 3 OR (a, b) IN (SELECT x, y FROM r)",
    ] {
        let message = err(&ctx, sql).await;
        assert!(
            message.starts_with("a row value IN (subquery)") && message.contains("EXISTS"),
            "{sql}: {message}"
        );
    }
    // A subquery that refers to the outer query: not in DuckDB 2.0.1 either.
    let message = err(
        &ctx,
        "SELECT * FROM l WHERE (b, a) NOT IN (SELECT y, x FROM r WHERE x < l.a)",
    )
    .await;
    assert!(
        message.contains("If the subquery of a row value IN refers to the outer query"),
        "{message}"
    );
    let message = err(&ctx, "SELECT 1 WHERE (1, 2) IN (SELECT 1, 2, 3)").await;
    assert_eq!(
        message,
        "the subquery of IN returns 3 columns, and the row value before it has 2"
    );
}
