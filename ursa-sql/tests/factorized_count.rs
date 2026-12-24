//! Counting a `GRAPH_TABLE` match without listing it (URSA-146): a count of
//! a chain of edges is rewritten into a sum of products of per-node counts.
//! Every count here is checked against the same session without the rule:
//! chains, cycles, undirected edges, labels over several tables, conditions,
//! `GROUP BY`, no matches, parallel edges, self-loops, null and dangling
//! endpoints, and graphs with and without vertex tables.

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::execution::SessionStateBuilder;
use datafusion::prelude::SessionContext;

const RULE: &str = "ursa_factorized_count";

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<RecordBatch>> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
    }
    Ok(batches)
}

/// The rows `sql` returns, as a table, its rows sorted.
async fn ok(ctx: &SessionContext, sql: &str) -> String {
    rows(ctx, sql).await.0
}

/// The rows `sql` returns, as a table, its rows sorted, and their schema.
async fn rows(ctx: &SessionContext, sql: &str) -> (String, Option<SchemaRef>) {
    let batches = run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)));
    let schema = batches.first().map(|b| b.schema());
    let table = pretty_format_batches(&batches).unwrap().to_string();
    let mut lines: Vec<&str> = table.lines().collect();
    if lines.len() > 4 {
        let end = lines.len() - 1;
        lines[3..end].sort();
    }
    (lines.join("\n"), schema)
}

async fn explain(ctx: &SessionContext, sql: &str) -> String {
    let batches = run(ctx, &format!("EXPLAIN {sql}")).await.unwrap();
    pretty_format_batches(&batches).unwrap().to_string()
}

/// The same session without the rule.
fn without_rule(ctx: &SessionContext) -> SessionContext {
    let state = ctx.state();
    let rules = state
        .optimizers()
        .iter()
        .filter(|rule| rule.name() != RULE)
        .cloned()
        .collect();
    let state = SessionStateBuilder::new_from_existing(state)
        .with_optimizer_rules(rules)
        .build();
    SessionContext::new_with_state(state)
}

/// A multigraph on 0..30 with a hub (0), parallel edges, self-loops, an edge
/// with a null end and one to a node no vertex table has; `g` with a vertex
/// table, `ge` of the edges alone, `gl` with two edge tables under one label.
async fn session() -> SessionContext {
    let ctx = ursa_engine::new_session();
    run(
        &ctx,
        "CREATE TABLE person AS
           SELECT value AS id, value % 3 AS team FROM generate_series(0, 29);
         CREATE TABLE knows AS
           SELECT CAST(CASE WHEN value % 15 = 0 THEN 0 ELSE (value * 7) % 30 END AS BIGINT) AS src,
                  CAST((value * 13 + 5) % 30 AS BIGINT) AS dst
           FROM generate_series(0, 59)
           UNION ALL SELECT * FROM (VALUES (CAST(4 AS BIGINT), CAST(4 AS BIGINT)),
             (4, 4), (6, 7), (6, 7), (8, NULL), (9, 99)) t(src, dst);
         CREATE TABLE likes AS
           SELECT CAST((value * 11) % 30 AS BIGINT) AS src, CAST((value * 3) % 30 AS BIGINT) AS dst
           FROM generate_series(0, 79);
         CREATE PROPERTY GRAPH g
           VERTEX TABLES (person KEY (id))
           EDGE TABLES (knows SOURCE KEY (src) REFERENCES person (id)
                              DESTINATION KEY (dst) REFERENCES person (id));
         CREATE PROPERTY GRAPH ge
           EDGE TABLES (knows SOURCE KEY (src) DESTINATION KEY (dst));
         CREATE PROPERTY GRAPH gl
           VERTEX TABLES (person KEY (id))
           EDGE TABLES (knows SOURCE KEY (src) REFERENCES person (id)
                              DESTINATION KEY (dst) REFERENCES person (id) LABEL tie,
                        likes SOURCE KEY (src) REFERENCES person (id)
                              DESTINATION KEY (dst) REFERENCES person (id) LABEL tie);",
    )
    .await
    .unwrap();
    ctx
}

/// `sql` gives the same rows and schema with the rule and without, and is
/// rewritten (`rewritten`) or not.
async fn same(ctx: &SessionContext, sql: &str, rewritten: bool) -> String {
    let (with, with_schema) = rows(ctx, sql).await;
    let (without, without_schema) = rows(&without_rule(ctx), sql).await;
    assert_eq!(with, without, "{sql}");
    assert_eq!(with_schema, without_schema, "{sql}");
    let plan = explain(ctx, sql).await;
    assert_eq!(plan.contains("__ursa_fc"), rewritten, "{sql}\n{plan}");
    with
}

#[tokio::test]
async fn counts_of_matches_are_the_same_with_and_without_the_rule() {
    let ctx = session().await;
    // A triangle over one edge table is matched on the graph index (URSA-80,
    // `match_kernels.rs`), with no join to factor: here it is joined.
    run(&ctx, "SET ursa.match_kernels = false").await.unwrap();
    for graph in ["g", "ge", "gl"] {
        let label = if graph == "gl" { ":tie" } else { "" };
        for pattern in [
            "(a)-[e{l}]->(b)-[f{l}]->(c)",
            "(a)-[{l}]->(b)<-[{l}]-(c)",
            "(a)-[{l}]->(b)-[{l}]->(c)-[{l}]->(d)",
            "(a)<-[{l}]-(b)-[{l}]->(c)<-[{l}]-(d)",
            "(a)-[{l}]-(b)-[{l}]->(c)",
            "(a)-[{l}]-(b)-[{l}]-(c)",
            "(a)-[{l}]->(b)-[{l}]->(c), (a)-[{l}]->(c)",
            "(a)-[{l}]->(b)-[{l}]->(a)",
            "(a)-[{l}]->(a)",
        ] {
            let pattern = pattern.replace("{l}", label);
            let m = format!("GRAPH_TABLE ({graph} MATCH {pattern} COLUMNS (a.id AS a))");
            same(&ctx, &format!("SELECT count(*) AS n FROM {m}"), true).await;
            same(
                &ctx,
                &format!("SELECT count(*), count(1) AS m FROM {m}"),
                true,
            )
            .await;
            same(
                &ctx,
                &format!("SELECT a, count(*) AS n FROM {m} GROUP BY a"),
                true,
            )
            .await;
            // A count beside another aggregate, or of a column: left as is.
            same(&ctx, &format!("SELECT count(*), max(a) FROM {m}"), false).await;
            same(&ctx, &format!("SELECT count(DISTINCT a) FROM {m}"), false).await;
        }
    }
}

#[tokio::test]
async fn conditions_groups_and_no_matches() {
    let ctx = session().await;
    let g = "GRAPH_TABLE (g MATCH (a)-[]->(b)-[]->(c)";
    // A condition on a node, between nodes, and on a group's properties.
    same(
        &ctx,
        &format!("SELECT count(*) FROM {g} WHERE a.team = 1 COLUMNS (a.id AS a))"),
        true,
    )
    .await;
    same(
        &ctx,
        &format!("SELECT count(*) FROM {g} WHERE a.id < c.id COLUMNS (a.id AS a))"),
        // The condition is the last join's: counted as it is.
        false,
    )
    .await;
    same(
        &ctx,
        &format!("SELECT t, count(*) AS n FROM {g} COLUMNS (b.team AS t, a.id AS a)) GROUP BY t"),
        true,
    )
    .await;
    same(
        &ctx,
        &format!(
            "SELECT x, y, count(*) AS n FROM {g} COLUMNS (a.team AS x, c.team AS y)) \
             GROUP BY x, y"
        ),
        true,
    )
    .await;
    // The same column grouped twice, and a group key from the middle node.
    same(
        &ctx,
        &format!(
            "SELECT p, q, count(*) AS n FROM {g} COLUMNS (b.id AS p, b.id AS q)) GROUP BY p, q"
        ),
        true,
    )
    .await;
    // No matches: a count of 0 without GROUP BY, no rows with one.
    let none = format!("{g} WHERE a.team = 7 COLUMNS (a.id AS a))");
    let zero = same(&ctx, &format!("SELECT count(*) AS n FROM {none}"), true).await;
    assert!(zero.contains("| 0 |"), "{zero}");
    let empty = same(
        &ctx,
        &format!("SELECT a, count(*) FROM {none} GROUP BY a"),
        true,
    )
    .await;
    assert!(!empty.contains("| 0"), "{empty}");
    // From a bound node, through the index: the searches are counted as rows.
    same(
        &ctx,
        "SELECT count(*) FROM GRAPH_TABLE (g MATCH (a WHERE a.id = 0)-[]->(b)-[]->(c) \
         COLUMNS (c.id AS c))",
        true,
    )
    .await;
    // Inside a larger query.
    same(
        &ctx,
        &format!(
            "SELECT n * 2 FROM (SELECT count(*) AS n FROM {g} COLUMNS (a.id AS a))) WHERE n > 0"
        ),
        true,
    )
    .await;
}

#[tokio::test]
async fn plain_sql_joins_are_left_as_they_are() {
    let ctx = session().await;
    same(
        &ctx,
        "SELECT count(*) FROM knows k1 JOIN knows k2 ON k1.dst = k2.src",
        false,
    )
    .await;
}

#[tokio::test]
async fn a_count_of_paths_is_a_sum_of_products() {
    let ctx = session().await;
    // Two hops: Σ_b in(b) · out(b), over the edges whose ends are people.
    let by_degrees = ok(
        &ctx,
        "WITH e AS (SELECT * FROM knows WHERE src IN (SELECT id FROM person)
                                     AND dst IN (SELECT id FROM person)),
              i AS (SELECT dst AS id, count(*) AS n FROM e GROUP BY dst),
              o AS (SELECT src AS id, count(*) AS n FROM e GROUP BY src)
         SELECT sum(i.n * o.n) AS n FROM i JOIN o USING (id)",
    )
    .await;
    let matched = ok(
        &ctx,
        "SELECT count(*) AS n FROM GRAPH_TABLE (g MATCH (a)-[]->(b)-[]->(c) COLUMNS (a.id AS a))",
    )
    .await;
    let value = |t: &str| {
        t.lines()
            .nth(3)
            .unwrap()
            .trim_matches(['|', ' '])
            .to_string()
    };
    assert_eq!(value(&by_degrees), value(&matched));
}
