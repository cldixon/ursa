//! `ORDER BY` on an input column that a `SELECT` alias shadows (URSA-96):
//! `SELECT round(x.v, 1) AS v FROM t x ORDER BY x.v` sorts by the input
//! column `x.v`, as SQL says, where DataFusion refused it as ambiguous.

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

/// `sql` and `expected` print the same table, of at least one row.
async fn same(ctx: &SessionContext, sql: &str, expected: &str) {
    let (got, want) = (ok(ctx, sql).await, ok(ctx, expected).await);
    assert_eq!(got, want, "{sql}");
    assert!(got.lines().count() > 4, "no rows: {sql}\n{got}");
    assert!(
        !got.contains("__ursa"),
        "a carried sort key shows: {sql}\n{got}"
    );
}

/// Rounding `v` to one place ties every row, so only a sort on the input
/// column puts them in the order 1, 3, 2.
async fn session() -> SessionContext {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        "CREATE TABLE t AS SELECT * FROM (VALUES (1, 0.14), (2, 0.11), (3, 0.13)) s(id, v);
         CREATE TABLE e AS SELECT * FROM (VALUES (0, 1), (1, 2), (2, 0), (3, 0), (4, 0)) s(src, dst);
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst));",
    )
    .await;
    ctx
}

#[tokio::test]
async fn sorts_by_the_input_column() {
    let ctx = session().await;
    same(
        &ctx,
        "SELECT id, round(x.v, 1) AS v FROM t x ORDER BY x.v DESC",
        "SELECT id, r AS v FROM (SELECT id, round(v, 1) AS r, v AS raw FROM t) ORDER BY raw DESC",
    )
    .await;
    // The table's own name as the qualifier, and ascending.
    same(
        &ctx,
        "SELECT id, round(t.v, 1) AS v FROM t ORDER BY t.v",
        "SELECT id, r AS v FROM (SELECT id, round(v, 1) AS r, v AS raw FROM t) ORDER BY raw",
    )
    .await;
    // An expression of the input column.
    same(
        &ctx,
        "SELECT id, round(x.v, 1) AS v FROM t x ORDER BY -x.v",
        "SELECT id, r AS v FROM (SELECT id, round(v, 1) AS r, v AS raw FROM t) ORDER BY raw DESC",
    )
    .await;
}

/// The case that found it: an algorithm's score, rounded under its own name,
/// sorted by the unrounded score, with a LIMIT.
#[tokio::test]
async fn an_algorithms_rounded_score() {
    let ctx = session().await;
    same(
        &ctx,
        "SELECT p.id, round(p.pagerank, 2) AS pagerank FROM pagerank(g) p \
         ORDER BY p.pagerank DESC, p.id LIMIT 3",
        "SELECT id, round(pr, 2) AS pagerank FROM (SELECT id, pagerank AS pr FROM pagerank(g)) \
         ORDER BY pr DESC, id LIMIT 3",
    )
    .await;
}

/// Positions and bare output names keep meaning the output column, beside a
/// carried key.
#[tokio::test]
async fn other_keys_keep_their_meaning() {
    let ctx = session().await;
    same(
        &ctx,
        "SELECT round(x.v, 1) AS v, id % 2 AS odd FROM t x ORDER BY odd, x.v DESC",
        "SELECT r AS v, odd FROM (SELECT round(v, 1) AS r, id % 2 AS odd, v AS raw FROM t) \
         ORDER BY odd, raw DESC",
    )
    .await;
    same(
        &ctx,
        "SELECT round(x.v, 1) AS v, id % 2 AS odd FROM t x ORDER BY 2 DESC, x.v",
        "SELECT r AS v, odd FROM (SELECT round(v, 1) AS r, id % 2 AS odd, v AS raw FROM t) \
         ORDER BY odd DESC, raw",
    )
    .await;
}

/// In a `WITH` query and in a subquery.
#[tokio::test]
async fn with_and_subqueries() {
    let ctx = session().await;
    same(
        &ctx,
        "WITH s AS (SELECT * FROM t) SELECT id, round(s.v, 1) AS v FROM s ORDER BY s.v DESC",
        "SELECT id, r AS v FROM (SELECT id, round(v, 1) AS r, v AS raw FROM t) ORDER BY raw DESC",
    )
    .await;
    same(
        &ctx,
        "SELECT id FROM (SELECT id, round(x.v, 1) AS v FROM t x ORDER BY x.v DESC LIMIT 2) ORDER BY id",
        "SELECT * FROM (VALUES (1), (3)) s(id)",
    )
    .await;
}

/// `SELECT DISTINCT` is left alone: a hidden column would change which rows
/// are distinct. Its error is DataFusion's own, with no carried key in it.
#[tokio::test]
async fn distinct_is_left_alone() {
    let ctx = session().await;
    let e = run(
        &ctx,
        "SELECT DISTINCT round(x.v, 1) AS v FROM t x ORDER BY x.v",
    )
    .await
    .unwrap_err();
    let m = ursa_engine::user_message(&e);
    assert!(!m.contains("__ursa"), "{m}");
}
