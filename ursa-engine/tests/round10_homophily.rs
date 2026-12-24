//! `assortativity` by a node attribute, `mixing_matrix` and `rich_club` in
//! SQL (URSA-190), against NetworkX.
//!
//! Expected values are literals from NetworkX 3.7 over `G = nx.DiGraph(rows)`
//! (karate) or `nx.MultiDiGraph(rows)` (trade), and `U`, the `nx.Graph` of
//! the same rows without self-loops, the rows with an end that has no value
//! left out: `nx.attribute_assortativity_coefficient`,
//! `nx.numeric_assortativity_coefficient`, `nx.attribute_mixing_matrix` and
//! `nx.rich_club_coefficient(U, normalized=False)`. python-igraph 1.0.0's
//! `assortativity_nominal` and `assortativity` agree on karate.

use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::AsArray;
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::{DataType, Float64Type};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

type Said = Arc<Mutex<Vec<String>>>;

/// - `karate`, its members (`id`, `club`, and `num`, made up) the nodes;
/// - `trade`: a parallel row (a-b), rows both ways (a-b), a self-loop (e),
///   and f, which has no country, code or size; `month` splits its rows.
async fn session() -> (SessionContext, Said) {
    let ctx = new_session();
    let said = Said::default();
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    for (view, sql) in [
        (
            "ties",
            format!("SELECT src, dst FROM '{}'", file("karate_edges.csv")),
        ),
        (
            "members",
            format!(
                "SELECT id, club, (id * 7 % 10) / 4.0 AS num FROM '{}'",
                file("karate_nodes.csv")
            ),
        ),
        (
            "shipments",
            "SELECT * FROM (VALUES ('a', 'b', 1), ('a', 'b', 1), ('b', 'a', 1), ('a', 'c', 1), \
             ('c', 'd', 1), ('d', 'e', 1), ('e', 'c', 2), ('e', 'e', 2), ('b', 'd', 2), \
             ('d', 'a', 2), ('e', 'f', 2), ('f', 'a', 2)) AS t(src, dst, month)"
                .to_string(),
        ),
        (
            "firms",
            "SELECT * FROM (VALUES ('a', 'FR', 1, 1.5), ('b', 'FR', 1, 2.0), ('c', 'DE', 2, 10.0), \
             ('d', 'DE', 2, 7.0), ('e', 'IT', 3, 0.1), ('f', NULL, NULL, NULL)) \
             AS t(id, country, code, size)"
                .to_string(),
        ),
    ] {
        ctx.sql(&format!("CREATE VIEW {view} AS {sql}"))
            .await
            .unwrap();
    }
    for (graph, edges, vertices) in [
        ("karate", "ties", "members"),
        ("trade", "shipments", "firms"),
    ] {
        let def = GraphDef {
            name: graph.into(),
            edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
            vertices: Some(VertexTable::new(TableReference::bare(vertices), "id")),
        };
        create_graph(&ctx, def, false, false).await.unwrap();
    }
    (ctx, said)
}

async fn batches(ctx: &SessionContext, sql: &str) -> Vec<RecordBatch> {
    match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)))
}

/// The rows `sql` returns: its last column as a number, the others as text.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<(String, Option<f64>)> {
    let mut out = Vec::new();
    for b in batches(ctx, sql).await {
        let (last, keys) = b.columns().split_last().unwrap();
        let last = cast(last, &DataType::Float64).unwrap();
        let options = FormatOptions::default().with_null("NULL");
        let keys: Vec<_> = keys
            .iter()
            .map(|c| ArrayFormatter::try_new(c, &options).unwrap())
            .collect();
        for (i, x) in last.as_primitive::<Float64Type>().iter().enumerate() {
            let key: Vec<String> = keys.iter().map(|k| k.value(i).to_string()).collect();
            out.push((key.join(" "), x));
        }
    }
    out
}

fn assert_rows(got: &[(String, Option<f64>)], want: &[(&str, f64)], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: {got:?}");
    for ((k, x), (key, y)) in got.iter().zip(want) {
        assert_eq!(k, key, "{what}");
        let x = x.unwrap_or_else(|| panic!("{what}: {key} is NULL"));
        assert!((x - y).abs() < 1e-9, "{what}: {key} is {x}, not {y}");
    }
}

async fn assortativity(ctx: &SessionContext, args: &str) -> Option<f64> {
    let got = rows(ctx, &format!("SELECT * FROM assortativity({args})")).await;
    assert_eq!(got.len(), 1, "{args}");
    got[0].1
}

async fn assert_assortativity(ctx: &SessionContext, args: &str, want: f64) {
    let got = assortativity(ctx, args).await;
    assert_rows(&[(String::new(), got)], &[("", want)], args);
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

/// The notices about edges said since the last call.
fn left_out(said: &Said) -> Vec<String> {
    let all = std::mem::take(&mut *said.lock().unwrap());
    all.into_iter().filter(|n| n.contains("left out")).collect()
}

#[tokio::test]
async fn attribute_assortativity_is_networkxs() {
    let (ctx, said) = session().await;
    for (args, want) in [
        // By club.
        ("karate, attribute => club", 0.7230471271788251),
        (
            "karate, attribute => club, direction => 'both'",
            0.717530864197531,
        ),
        (
            "karate, values => (SELECT id, club FROM members), direction => 'both'",
            0.717530864197531,
        ),
        // Two categories as a boolean.
        ("karate, attribute => club = 'Officer'", 0.7230471271788251),
        // By a number.
        ("karate, attribute => num", -0.12101039410194983),
        (
            "karate, attribute => num, direction => 'both'",
            -0.12134269472463641,
        ),
    ] {
        assert_assortativity(&ctx, args, want).await;
    }
    assert_eq!(left_out(&said), Vec::<String>::new());
    for (args, want) in [
        ("trade, attribute => country", 0.21875000000000003),
        (
            "trade, attribute => country, direction => 'both'",
            -0.18644067796610173,
        ),
        ("trade, attribute => size", -0.11890382921519926),
        (
            "trade, attribute => size, direction => 'both'",
            -0.4631165591493362,
        ),
        // The countries as codes: numbers, unless the call says otherwise.
        ("trade, attribute => code", 0.5817280242047822),
        (
            "trade, attribute => code, kind => 'numeric'",
            0.5817280242047822,
        ),
        (
            "trade, attribute => code, direction => 'both'",
            0.21348314606741706,
        ),
        (
            "trade, attribute => code, kind => 'categorical'",
            0.21875000000000003,
        ),
        (
            "trade, attribute => code, kind => 'categorical', direction => 'both'",
            -0.18644067796610173,
        ),
    ] {
        assert_assortativity(&ctx, args, want).await;
        let edges = match args.contains("both") {
            true => "2 of 9",
            false => "2 of 12",
        };
        assert_eq!(
            left_out(&said),
            [format!(
                "assortativity() left out {edges} edges, with an end that has no value"
            )],
            "{args}"
        );
    }
}

/// Without values it compares degrees, as before, and with NULL for them.
#[tokio::test]
async fn degree_assortativity_is_unchanged() {
    let (ctx, _) = session().await;
    for (args, want) in [
        ("karate", -0.5687686833898793),
        ("karate, direction => 'both'", -0.47561309768461413),
        (
            "karate, values => NULL, attribute => NULL",
            -0.5687686833898793,
        ),
        ("karate, kind => 'auto'", -0.5687686833898793),
    ] {
        assert_assortativity(&ctx, args, want).await;
    }
}

#[tokio::test]
async fn assortativity_is_null_when_undefined() {
    let (ctx, _) = session().await;
    for args in [
        "karate, attribute => 'one'",
        "karate, attribute => 0.1",
        "karate, attribute => 0.1, direction => 'both'",
        // No node has a value, so no edge is left.
        "karate, attribute => CAST(NULL AS DOUBLE)",
        "karate, attribute => CAST(NULL AS VARCHAR)",
        "karate, values => (SELECT id, club FROM members WHERE false)",
        // One edge left, inside one club.
        "karate, values => (SELECT id, club FROM members WHERE id IN (0, 1))",
    ] {
        assert_eq!(assortativity(&ctx, args).await, None, "{args}");
    }
}

/// `exclude` and `partition` run over the graph that is left.
#[tokio::test]
async fn assortativity_of_part_of_a_graph() {
    let (ctx, said) = session().await;
    assert_assortativity(&ctx, "trade, attribute => country, exclude => ['a']", 0.0).await;
    assert_assortativity(
        &ctx,
        "trade, attribute => size, exclude => ['a']",
        -0.09012585649384797,
    )
    .await;
    // Of e-c, e-e, b-d, d-e, c-d and e-f, the last.
    assert_eq!(
        left_out(&said),
        ["assortativity() left out 1 of 6 edges, with an end that has no value"; 2]
    );
    let monthly = rows(
        &ctx,
        "SELECT * FROM assortativity(trade, attribute => country, partition => month) \
         ORDER BY month",
    )
    .await;
    let mut each = Vec::new();
    for month in [1, 2] {
        let other = 3 - month;
        let args = format!(
            "trade, attribute => country, \
             exclude_edges => (SELECT src, dst FROM shipments WHERE month = {other})"
        );
        each.push((month.to_string(), assortativity(&ctx, &args).await));
    }
    assert_eq!(monthly, each);
    assert!(monthly.iter().all(|(_, x)| x.is_some()));
}

#[tokio::test]
async fn mixing_matrix_is_networkxs() {
    let (ctx, said) = session().await;
    let club = "SELECT source_value, target_value, edges, share FROM mixing_matrix(karate, ";
    for (args, want) in [
        (
            "attribute => club)",
            &[
                ("Mr. Hi Mr. Hi 35", 0.44871794871794873),
                ("Mr. Hi Officer 11", 0.14102564102564102),
                ("Officer Officer 32", 0.41025641025641024),
            ][..],
        ),
        // Each friendship inside a club counts from both ends.
        (
            "values => (SELECT id, club FROM members ORDER BY id DESC), direction => 'both')",
            &[
                ("Mr. Hi Mr. Hi 70", 0.44871794871794873),
                ("Mr. Hi Officer 11", 0.07051282051282051),
                ("Officer Mr. Hi 11", 0.07051282051282051),
                ("Officer Officer 64", 0.41025641025641024),
            ],
        ),
    ] {
        assert_rows(&rows(&ctx, &format!("{club}{args}")).await, want, args);
    }
    assert_eq!(left_out(&said), Vec::<String>::new());
    let out = rows(
        &ctx,
        "SELECT * FROM mixing_matrix(trade, attribute => country)",
    )
    .await;
    assert_rows(
        &out,
        &[
            ("DE DE 1", 0.1),
            ("DE FR 1", 0.1),
            ("DE IT 1", 0.1),
            ("FR DE 2", 0.2),
            ("FR FR 3", 0.3),
            ("IT DE 1", 0.1),
            ("IT IT 1", 0.1),
        ],
        "trade",
    );
    // The value columns keep the attribute's type, and its order.
    let both = "SELECT arrow_typeof(source_value), source_value, target_value, edges, share \
                FROM mixing_matrix(trade, attribute => -code, direction => 'both')";
    assert_rows(
        &rows(&ctx, both).await,
        &[
            ("Int64 -3 -2 2", 0.14285714285714285),
            ("Int64 -2 -3 2", 0.14285714285714285),
            ("Int64 -2 -2 2", 0.14285714285714285),
            ("Int64 -2 -1 3", 0.21428571428571427),
            ("Int64 -1 -2 3", 0.21428571428571427),
            ("Int64 -1 -1 2", 0.14285714285714285),
        ],
        "trade by code",
    );
    assert_eq!(
        left_out(&said),
        [
            "mixing_matrix() left out 2 of 12 edges, with an end that has no value",
            "mixing_matrix() left out 2 of 9 edges, with an end that has no value"
        ]
    );
    // Without a node: b-d, c-d, d-e, e-c and e-e, and e-f left out.
    let less = "SELECT source_value, target_value, edges FROM mixing_matrix(trade, \
                attribute => country, exclude => ['a'])";
    assert_rows(
        &rows(&ctx, less).await,
        &[
            ("DE DE", 1.0),
            ("DE IT", 1.0),
            ("FR DE", 1.0),
            ("IT DE", 1.0),
            ("IT IT", 1.0),
        ],
        "without a",
    );
    // No edge with a value at both ends: no row.
    let none = "SELECT edges FROM mixing_matrix(karate, attribute => CAST(NULL AS VARCHAR))";
    assert!(rows(&ctx, none).await.is_empty());
}

/// Degree assortativity is numeric assortativity by the degree column, and a
/// matrix's sums give Newman's coefficient.
#[tokio::test]
async fn the_functions_agree() {
    let (ctx, _) = session().await;
    assert_assortativity(
        &ctx,
        "karate, direction => 'both', \
         values => (SELECT id, degree FROM degree(karate, direction => 'both'))",
        -0.47561309768461413,
    )
    .await;
    let newman = "WITH e AS (SELECT * FROM mixing_matrix(trade, attribute => country)), \
         a AS (SELECT source_value AS v, sum(share) AS a FROM e GROUP BY 1), \
         b AS (SELECT target_value AS v, sum(share) AS b FROM e GROUP BY 1), \
         ab AS (SELECT sum(a * b) AS ab FROM a JOIN b USING (v)), \
         tr AS (SELECT sum(share) AS tr FROM e WHERE source_value = target_value) \
         SELECT 'r', (tr - ab) / (1 - ab) FROM ab, tr";
    assert_rows(&rows(&ctx, newman).await, &[("r", 0.21875)], "newman");
}

#[tokio::test]
async fn rich_club_is_networkxs() {
    let (ctx, _) = session().await;
    let want = [
        0.13903743315508021,
        0.14583333333333334,
        0.23809523809523808,
        0.325,
        0.4888888888888889,
        0.5238095238095238,
        0.5,
        0.5,
        0.5,
        0.5,
        0.3333333333333333,
        0.3333333333333333,
        0.0,
        0.0,
        0.0,
        0.0,
    ];
    let keys: Vec<String> = (0..want.len()).map(|k| k.to_string()).collect();
    let want: Vec<(&str, f64)> = keys.iter().map(String::as_str).zip(want).collect();
    let got = rows(&ctx, "SELECT degree, rich_club FROM rich_club(karate)").await;
    assert_rows(&got, &want, "karate");
    // A parallel row, rows both ways and a self-loop are one edge or none.
    let got = rows(&ctx, "SELECT * FROM rich_club(trade)").await;
    let want = [
        ("0 6 9", 0.6),
        ("1 6 9", 0.6),
        ("2 4 5", 0.8333333333333334),
        ("3 2 1", 1.0),
    ];
    assert_rows(&got, &want, "trade");
    // Two nodes, and nothing.
    let pair = "SELECT * FROM rich_club(trade, exclude => ['c', 'd', 'e', 'f'])";
    assert_rows(&rows(&ctx, pair).await, &[("0 2 1", 1.0)], "a pair");
    let none = "SELECT * FROM rich_club(trade, exclude => ['a', 'c', 'd', 'e'])";
    assert!(rows(&ctx, none).await.is_empty());
}

#[tokio::test]
async fn errors_say_what_to_write() {
    let (ctx, _) = session().await;
    for (sql, want) in [
        (
            "SELECT * FROM assortativity(karate, kind => 'categorical')",
            "assortativity(kind => 'categorical') says what the node values are, and there are \
             none",
        ),
        (
            "SELECT * FROM assortativity(karate, attribute => club, kind => 'numeric')",
            "use kind => 'categorical'",
        ),
        (
            "SELECT * FROM assortativity(karate, attribute => club, kind => 'nominal')",
            "is not supported; use one of 'auto', 'numeric', 'categorical'",
        ),
        (
            "SELECT * FROM assortativity(karate, attribute => [club])",
            "assortativity(attribute =>): the node values must be numbers or categories",
        ),
        (
            "SELECT * FROM assortativity(karate, attribute => 'NaN'::double)",
            "a node's value is NaN or an infinity",
        ),
        (
            "SELECT * FROM assortativity(karate, attribute => club, values => (SELECT id, club \
             FROM members))",
            "assortativity() takes 'values' or 'attribute', not both",
        ),
        (
            "SELECT * FROM mixing_matrix(karate, attribute => club, values => (SELECT id, club \
             FROM members))",
            "mixing_matrix() takes 'values' or 'attribute', not both",
        ),
        (
            "SELECT * FROM mixing_matrix(karate)",
            "mixing_matrix() needs the value of each node: values => (SELECT id, value FROM \
             ...), a query of node ids and values, or attribute => <expr>, an expression over \
             the graph's node table. Write mixing_matrix(<graph>, values => (SELECT id, value \
             FROM ...), direction => 'out')",
        ),
        (
            "SELECT * FROM mixing_matrix(karate, values => 'club')",
            "mixing_matrix(values =>) must be a query of two columns, node ids then values, as \
             values => (SELECT id, value FROM ...); got 'club'",
        ),
        (
            "SELECT * FROM mixing_matrix(karate, values => (SELECT id FROM members))",
            "two columns, node ids then values, as values => (SELECT id, value FROM ...); it \
             returns 1 columns",
        ),
        (
            "SELECT * FROM mixing_matrix(karate, attribute => clubb)",
            "mixing_matrix(attribute =>): ",
        ),
        (
            "SELECT * FROM mixing_matrix(karate, values => (SELECT src, dst FROM ties))",
            "more than one value; give each node one row",
        ),
        (
            "SELECT * FROM rich_club(karate, direction => 'both')",
            "rich_club() has no parameter 'direction'",
        ),
    ] {
        let got = error(&ctx, sql).await;
        assert!(got.contains(want), "{sql}: {got}");
    }
}

#[tokio::test]
async fn explain_shows_the_call() {
    let (ctx, _) = session().await;
    for (call, want) in [
        (
            "assortativity(karate, attribute => club)",
            "kind => 'categorical'",
        ),
        (
            "mixing_matrix(karate, attribute => club)",
            "mixing_matrix(values => (SELECT id, club FROM karate.nodes), direction => 'out')",
        ),
    ] {
        let plan = batches(&ctx, &format!("EXPLAIN SELECT * FROM {call}")).await;
        let text = datafusion::arrow::util::pretty::pretty_format_batches(&plan)
            .unwrap()
            .to_string();
        assert!(text.contains(want), "{text}");
    }
}
