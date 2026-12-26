//! Algorithms round 17 in SQL: `max_steps` of 4 and more on `max_flow` and
//! `max_flow_edges` (URSA-241).
//!
//! The flow within k edges is the path linear program: maximise the flow
//! over every simple path of at most k edges from a source to a target that
//! passes through no other source or target, within each edge's capacity.
//! Expected values are literals computed offline over an enumeration of the
//! paths, by a simplex method in exact rationals (Python 3 `Fraction`s) and,
//! for karate, scipy 1.18.1's HiGHS (`linprog`); the best whole flow and the
//! least cut quoted for the small graphs are its `milp`'s.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, sql: &str) {
    ctx.sql(&format!("CREATE VIEW {graph}_rows AS {sql}"))
        .await
        .unwrap();
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(format!("{graph}_rows")), "src", "dst"),
        vertices: None,
    });
}

async fn session() -> SessionContext {
    let ctx = new_session();
    let karate = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../datasets/karate_edges.csv")
        .display()
        .to_string();
    define(&ctx, "karate", &format!("SELECT * FROM '{karate}'")).await;
    // Undirected, within 5: s-p-q-a-b-t, s-b-a-r-u-t and s-b-t, any two of
    // which share an edge.
    define(
        &ctx,
        "rail",
        "SELECT * FROM (VALUES ('s', 'p'), ('p', 'q'), ('q', 'a'), ('a', 'b'), ('b', 't'), \
         ('s', 'b'), ('a', 'r'), ('r', 'u'), ('u', 't')) AS v(src, dst)",
    )
    .await;
    // Directed, within 4, from 0 to 6: 0-3-1-6, 0-2-3-1-6, 0-3-5-1-6 and
    // 0-3-1-4-6, found by a random search and cut down to nine edges.
    define(
        &ctx,
        "oneway",
        "SELECT * FROM (VALUES (1, 6), (0, 2), (0, 3), (4, 6), (3, 1), (1, 4), (2, 3), \
         (3, 5), (5, 1)) AS v(src, dst)",
    )
    .await;
    define(
        &ctx,
        "weighted",
        "SELECT * FROM (VALUES (8, 6, 3), (5, 4, 2), (11, 11, 0), (10, 4, 1), (0, 3, 1.5), \
         (11, 6, 3), (8, 5, 0.25), (10, 11, 1.5), (2, 8, 1), (2, 3, 2), (11, 8, 0), (10, 3, 3), \
         (8, 1, 0.25), (10, 1, 3), (6, 1, 0), (7, 10, 0), (2, 10, 1.5), (8, 5, 1), (6, 5, 0), \
         (0, 11, 3), (0, 7, 3), (9, 0, 1.5), (3, 1, 0), (3, 3, 0), (5, 0, 3), (1, 4, 2), \
         (11, 9, 0), (8, 8, 2), (4, 10, 3), (5, 5, 2)) AS v(src, dst, c)",
    )
    .await;
    ctx
}

async fn table(ctx: &SessionContext, sql: &str) -> String {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    pretty_format_batches(&batches).unwrap().to_string()
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    match ctx.sql(sql).await {
        Ok(frame) => match frame.collect().await {
            Ok(_) => panic!("{sql} should have failed"),
            Err(e) => user_message(&e),
        },
        Err(e) => user_message(&e),
    }
}

/// `max_flow(<args>)`, and the same from `max_flow_edges`: what enters the
/// target less what leaves it, every row within its capacity and every other
/// node balanced.
async fn flow(ctx: &SessionContext, args: &str, ends: &str, target: &str) -> f64 {
    use datafusion::arrow::array::AsArray;
    use datafusion::arrow::datatypes::Float64Type;
    let sql = format!(
        "WITH f AS (SELECT * FROM max_flow_edges({args})), \
         net AS (SELECT v, sum(x) AS x FROM (SELECT dst AS v, flow AS x FROM f \
                 UNION ALL SELECT src, -flow FROM f) GROUP BY v) \
         SELECT (SELECT max_flow FROM max_flow({args})), \
         (SELECT coalesce(sum(x), 0.0) FROM net WHERE v IN ({target})), \
         (SELECT count(*) FROM net WHERE v NOT IN ({ends}) AND abs(x) > 1e-9) \
         + (SELECT count(*) FROM (SELECT edge FROM f GROUP BY edge \
            HAVING sum(flow) > max(capacity) + 1e-9)) + 0.0"
    );
    let batches = ctx.sql(&sql).await.unwrap().collect().await.unwrap();
    let batch = batches.iter().find(|b| b.num_rows() == 1).unwrap();
    let value = |i: usize| batch.column(i).as_primitive::<Float64Type>().value(0);
    assert!((value(0) - value(1)).abs() < 1e-9, "{args}: {}", value(1));
    assert_eq!(value(2), 0.0, "{args}: unbalanced or over capacity");
    value(0)
}

#[tokio::test]
async fn whole_capacities_and_a_flow_of_three_halves() {
    let ctx = session().await;
    // The best whole flow is 1 and the least cut 2 on both graphs.
    for (graph, source, target, direction, k) in [
        ("rail", "'s'", "'t'", "both", 5),
        ("oneway", "0", "6", "out", 4),
    ] {
        let args = |more: &str| {
            format!(
                "{graph}, source => {source}, target => {target}, direction => '{direction}', \
                 max_steps => {k}{more}"
            )
        };
        let ends = format!("{source}, {target}");
        assert_eq!(flow(&ctx, &args(""), &ends, target).await, 1.5, "{graph}");
        // No one edge breaks every path, so a cut takes two: more than the
        // flow. Without any one of them there is a whole unit at least.
        for edge in 0..9 {
            let without = format!(
                ", exclude_edges => (SELECT src, dst FROM (SELECT *, row_number() OVER () - 1 \
                 AS i FROM {graph}_rows) WHERE i = {edge})"
            );
            let left = flow(&ctx, &args(&without), &ends, target).await;
            assert!(
                (1.0..=1.5).contains(&left),
                "{graph} without {edge}: {left}"
            );
        }
    }
    // An edge that paths use both ways is two rows.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM max_flow_edges(rail, source => 's', target => 't', \
             direction => 'both', max_steps => 5)"
        )
        .await,
        "\
+-----+-----+------+----------+------+
| src | dst | edge | capacity | flow |
+-----+-----+------+----------+------+
| s   | p   | 0    | 1.0      | 0.5  |
| p   | q   | 1    | 1.0      | 0.5  |
| q   | a   | 2    | 1.0      | 0.5  |
| a   | b   | 3    | 1.0      | 0.5  |
| b   | a   | 3    | 1.0      | 0.5  |
| b   | t   | 4    | 1.0      | 1.0  |
| s   | b   | 5    | 1.0      | 1.0  |
| a   | r   | 6    | 1.0      | 0.5  |
| r   | u   | 7    | 1.0      | 0.5  |
| u   | t   | 8    | 1.0      | 0.5  |
+-----+-----+------+----------+------+"
    );
}

#[tokio::test]
async fn matches_the_path_linear_program() {
    let ctx = session().await;
    // Capacities, one or two sources and targets, each direction, k = 2 to 7
    // and any length.
    for (source, target, direction, want) in [
        ("0", "11", "out", [3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0]),
        ("0", "11", "in", [0.0; 7]),
        ("0", "11", "both", [3.0, 4.5, 5.75, 6.75, 7.0, 7.0, 7.0]),
        ("0, 1", "10, 11", "out", [5.0; 7]),
        ("0, 1", "10, 11", "in", [3.0; 7]),
        (
            "0, 1",
            "10, 11",
            "both",
            [9.5, 11.75, 12.75, 12.75, 12.75, 12.75, 12.75],
        ),
    ] {
        for (i, want) in want.iter().enumerate() {
            let k = match i {
                6 => "NULL".to_string(),
                i => (i + 2).to_string(),
            };
            let args = format!(
                "weighted, source => [{source}], target => [{target}], capacity => c, \
                 direction => '{direction}', max_steps => {k}"
            );
            let got = flow(&ctx, &args, &format!("{source}, {target}"), target).await;
            assert!((got - want).abs() < 1e-9, "{args}: {got} vs {want}");
        }
    }
    // Karate, k = 1 to 7; past every path's length, any length.
    for (source, target, want) in [
        ("0", "33", [0.0, 4.0, 6.0, 10.0, 10.0, 10.0, 10.0]),
        ("0, 1", "32, 33", [0.0, 6.0, 8.0, 10.0, 10.0, 10.0, 10.0]),
        ("16", "26", [0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0]),
    ] {
        let args = |k: &str| {
            format!(
                "karate, source => [{source}], target => [{target}], direction => 'both', \
                 max_steps => {k}"
            )
        };
        let ends = format!("{source}, {target}");
        for (i, want) in want.iter().enumerate() {
            let args = args(&(i + 1).to_string());
            assert_eq!(flow(&ctx, &args, &ends, target).await, *want, "{args}");
        }
        let any = table(
            &ctx,
            &format!("SELECT * FROM max_flow_edges({})", args("NULL")),
        )
        .await;
        for k in ["33", "4000000000"] {
            let sql = format!("SELECT * FROM max_flow_edges({})", args(k));
            assert_eq!(table(&ctx, &sql).await, any);
        }
    }
    // Without node 2.
    let args = "karate, source => 0, target => 33, direction => 'both', max_steps => 4, \
                exclude => 2";
    assert_eq!(flow(&ctx, args, "0, 33", "33").await, 5.0);
}

#[tokio::test]
async fn a_cut_within_four_steps_is_refused() {
    let ctx = session().await;
    let cut = |k: &str| {
        format!(
            "SELECT * FROM min_cut(rail, source => 's', target => 't', direction => 'both', \
             max_steps => {k})"
        )
    };
    assert_eq!(
        error(&ctx, &cut("5")).await,
        "min_cut(): a cut within max_steps => 5 is not supported: for 4 steps or more, the \
         fewest edges that break every path of that length are a different, NP-hard problem, \
         and can weigh more than the flow. max_steps => 1, 2 and 3 have a minimum cut, and so \
         has NULL (paths of any length); max_flow and max_flow_edges take any max_steps"
    );
    // Eight nodes: a path has at most seven edges.
    assert_eq!(
        table(&ctx, &cut("7")).await,
        table(&ctx, &cut("NULL")).await
    );
    // An id a query gives that is no node has no flow: no row.
    let none = "source => (SELECT 'x'), target => 't', max_steps => 5";
    for function in ["max_flow", "max_flow_edges", "min_cut"] {
        let sql = format!("SELECT count(*) AS n FROM {function}(rail, {none})");
        assert!(table(&ctx, &sql).await.contains("| 0 |"), "{function}");
    }
}
