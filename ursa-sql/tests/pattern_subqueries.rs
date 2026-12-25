//! A subquery inside a `GRAPH_TABLE`'s pattern reads any table or view of the
//! session, one the statement names nowhere else too (URSA-34, item 2), and
//! finds a name as a query outside the pattern does: a `WITH` query in scope
//! comes before a table of its name.

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;
use ursa_engine::database::OpenOptions;
use ursa_sql::{execute_with_text, open_session, parse_sql_with_text_for};

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<String>> {
    let mut rows = Vec::new();
    for (statement, text) in parse_sql_with_text_for(ctx, sql)? {
        let batches = execute_with_text(ctx, statement, &text)
            .await?
            .collect()
            .await?;
        let table = pretty_format_batches(&batches)?.to_string();
        rows = table
            .lines()
            .skip(3)
            .filter(|l| !l.starts_with('+'))
            .map(|l| l.replace(' ', "").trim_matches('|').to_string())
            .collect();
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
        Ok(rows) => panic!("{sql} should fail; got {rows:?}"),
        Err(e) => ursa_engine::user_message(&e),
    }
}

const SETUP: &str = "
    CREATE VIEW person AS SELECT * FROM (VALUES (1, 'Ann'), (2, 'Bo'), (3, 'Cy'), (4, 'Di')) AS t(id, name);
    CREATE VIEW knows AS SELECT * FROM (VALUES (1, 2), (2, 3), (3, 4)) AS t(src, dst);
    CREATE VIEW params AS SELECT * FROM (VALUES (2)) AS t(who);
    CREATE PROPERTY GRAPH g VERTEX TABLES (person KEY (id)) EDGE TABLES (
      knows SOURCE KEY (src) REFERENCES person (id) DESTINATION KEY (dst) REFERENCES person (id));";

async fn session() -> SessionContext {
    let ctx = ursa_engine::new_session();
    run(&ctx, SETUP).await.unwrap();
    ctx
}

/// Every place a subquery can be, on joined edges and on searched ones.
#[tokio::test]
async fn a_table_named_only_in_the_pattern() {
    let ctx = session().await;
    let who = "(SELECT who FROM params)";
    for (pattern, want) in [
        (format!("(a WHERE a.id IN {who})-[]->(b)"), vec!["3"]),
        (format!("(a)-[]->(b) WHERE a.id = {who}"), vec!["3"]),
        (
            format!("ANY SHORTEST (a WHERE a.id IN {who})-[]->*(b)"),
            vec!["2", "3", "4"],
        ),
        (
            format!("(a WHERE a.id IN {who})-[]->{{1,2}}(b)"),
            vec!["3", "4"],
        ),
        (
            format!("ANY SHORTEST (a)<-[]-+(b WHERE b.id NOT IN {who})"),
            vec!["1", "1", "1", "3"],
        ),
        (
            "(a)-[]->(b) WHERE EXISTS (SELECT 1 FROM params p WHERE p.who = a.id)".to_string(),
            vec!["3"],
        ),
        // An alias, a join and a subquery in the subquery.
        (
            "(a WHERE a.id IN (SELECT q.id FROM person AS q JOIN params AS r ON q.id = r.who
                               WHERE q.id IN (SELECT dst FROM knows)))-[]->(b)"
                .to_string(),
            vec!["3"],
        ),
        // The graph's own tables.
        (
            "(a WHERE a.id IN (SELECT min(id) + 1 FROM g.nodes))-[]->(b)".to_string(),
            vec!["3"],
        ),
    ] {
        let sql =
            format!("SELECT id FROM GRAPH_TABLE (g MATCH {pattern} COLUMNS (b.id)) ORDER BY id");
        assert_eq!(rows(&ctx, &sql).await, want, "{pattern}");
    }
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (g MATCH (a)-[]->(b) \
             COLUMNS (b.id, (SELECT max(who) FROM params) AS who)) ORDER BY id"
        )
        .await,
        ["2|2", "3|2", "4|2"]
    );
}

/// `WITH` queries come first, in the statement and in the subquery.
#[tokio::test]
async fn names_are_found_as_outside_the_pattern() {
    let ctx = session().await;
    let reached = |with: &str, subquery: &str| {
        format!(
            "{with} SELECT id FROM GRAPH_TABLE (g MATCH ANY SHORTEST \
             (a WHERE a.id IN ({subquery}))-[]->+(b) COLUMNS (b.id)) ORDER BY id"
        )
    };
    for (with, subquery, want) in [
        ("", "SELECT who FROM params", vec!["3", "4"]),
        ("WITH params AS (SELECT 3 AS who)", "SELECT who FROM params", vec!["4"]),
        ("", "WITH params AS (SELECT 3 AS who) SELECT who FROM params", vec!["4"]),
        // One name, two meanings: the inner WITH's, and the table.
        (
            "",
            "SELECT who + 1 FROM params UNION ALL (WITH params AS (SELECT 1 AS who) SELECT who FROM params)",
            vec!["2", "3", "4", "4"],
        ),
        ("WITH other AS (SELECT * FROM params)", "SELECT who + 1 FROM other", vec!["4"]),
    ] {
        assert_eq!(rows(&ctx, &reached(with, subquery)).await, want, "{with} {subquery}");
    }
}

#[tokio::test]
async fn a_table_there_is_none_of() {
    let ctx = session().await;
    for path in ["", "ANY SHORTEST"] {
        let quantifier = if path.is_empty() { "" } else { "*" };
        let from = |table: &str| {
            format!(
                "SELECT * FROM GRAPH_TABLE (g MATCH {path} (a WHERE a.id IN (SELECT who FROM {table}))\
                 -[]->{quantifier}(b) COLUMNS (b.id))"
            )
        };
        let message = err(&ctx, &from("parms")).await;
        assert!(message.contains("parms' not found"), "{message}");
        assert!(message.contains("did you mean 'params'"), "{message}");
        let message = err(&ctx, &from("'ids.csv'")).await;
        assert!(
            message.contains("cannot open the file 'ids.csv' itself; create a view over it"),
            "{message}"
        );
    }
}

/// A view over such a match is there when its database is opened again.
#[tokio::test]
async fn a_view_over_it_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("g.ursa");
    let options = OpenOptions::default();
    let open = || open_session(&path, &options);
    let ctx = open().await.unwrap();
    run(&ctx, SETUP).await.unwrap();
    run(
        &ctx,
        "CREATE VIEW friends AS SELECT * FROM GRAPH_TABLE (g MATCH ANY SHORTEST \
         (a WHERE a.id IN (SELECT who FROM params))-[]->+(b) COLUMNS (b.id))",
    )
    .await
    .unwrap();
    drop(ctx);
    let ctx = open().await.unwrap();
    assert_eq!(
        rows(&ctx, "SELECT id FROM friends ORDER BY id").await,
        ["3", "4"]
    );
}
