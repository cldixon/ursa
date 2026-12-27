//! Round 18, small gaps (URSA-244), in SQL: the notice of a call that was
//! given no node, `brokerage_roles(expected => true)`, and the `condition` of
//! an output in `ursa_functions()`.
//!
//! The references for the expected counts:
//!
//! - `small`, by hand: Python that goes over all 720 (or 120) ways to deal the
//!   groups out, in fractions;
//! - the email study's sample: the shares of the expected counts of
//!   `sna::brokerage` (sna 2.8, R 4.5) in its expected total, times the
//!   broker's paths; and for the z-scores 200,000 shuffles by numpy 2.5.
//!
//! That the mean and the standard deviation are those of all the ways is also
//! tested beside the kernel (`ursa-core`'s `algo::brokerage_chance`).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, rows: &str, nodes: Option<&str>) {
    for (name, sql) in [("rows", Some(rows)), ("nodes", nodes)] {
        if let Some(sql) = sql {
            let sql = format!("CREATE VIEW {graph}_{name} AS {sql}");
            ctx.sql(&sql).await.unwrap();
        }
    }
    let table = |t: &str| TableReference::bare(format!("{graph}_{t}"));
    let def = GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(table("rows"), "src", "dst"),
        vertices: nodes.map(|_| VertexTable::new(table("nodes"), "id")),
    };
    create_graph(ctx, def, false, false).await.unwrap();
}

type Said = Arc<Mutex<Vec<String>>>;

/// - `paid`: a cycle 1 → 2 → 3 → 1 and a way out of it, 3 → 4 → 5, whose edges
///   have times.
/// - `small`: a to f with rows both ways, parallel rows and a self-loop; g
///   alone (`round16_community`'s).
/// - `email`: the email study's sample, 127 people and their departments.
async fn session() -> (SessionContext, Said) {
    let ctx = new_session();
    define(
        &ctx,
        "paid",
        "SELECT * FROM (VALUES (1, 2, 1), (2, 3, 2), (3, 1, 3), (3, 4, 4), (4, 5, 5)) \
         AS t(src, dst, at)",
        None,
    )
    .await;
    define(
        &ctx,
        "small",
        "SELECT * FROM (VALUES ('a', 'b'), ('a', 'b'), ('b', 'a'), ('b', 'c'), ('c', 'd'), \
         ('c', 'a'), ('a', 'c'), ('d', 'd'), ('d', 'e'), ('e', 'c'), ('e', 'b'), ('f', 'a'), \
         ('e', 'f')) AS t(src, dst)",
        Some("SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g')) AS t(id)"),
    )
    .await;
    let email = |file: &str| {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../usecases/email/sample");
        format!("SELECT * FROM '{}'", sample.join(file).display())
    };
    let (rows, nodes) = (email("edges.parquet"), email("nodes.parquet"));
    define(&ctx, "email", &rows, Some(&nodes)).await;
    let said = Said::default();
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    (ctx, said)
}

/// The notices since the last call, but for the default direction's.
fn taken(said: &Said) -> Vec<String> {
    let mut lines = std::mem::take(&mut *said.lock().unwrap());
    lines.retain(|n| !n.contains("followed out-edges, the default direction"));
    lines
}

/// The names of the columns, then the rows.
async fn table(ctx: &SessionContext, sql: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let frame = ctx.sql(sql).await.map_err(|e| user_message(&e))?;
    let fields = frame.schema().fields().iter();
    let names = fields.map(|f| f.name().clone()).collect();
    let batches = frame.collect().await.map_err(|e| user_message(&e))?;
    let options = FormatOptions::default().with_null("NULL");
    let mut rows = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
            .collect();
        for row in 0..b.num_rows() {
            let cells: Vec<String> = columns.iter().map(|c| c.value(row).to_string()).collect();
            rows.push(cells.join(" "));
        }
    }
    Ok((names, rows))
}

async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let table = table(ctx, sql).await;
    table.unwrap_or_else(|e| panic!("{sql}: {e}")).1
}

/// A call of each function that takes nodes, for each parameter that does:
/// the parameter, the call with `{}` for its value, what one of them is
/// called, what having none leaves, and how many rows the answer then has.
const CALLS: &[(&str, &str, &str, &str, usize)] = &[
    ("seeds", "hop(paid, seeds => {})", "seed", START, 0),
    (
        "seeds",
        "random_walk(paid, seeds => {}, steps => 2)",
        "seed",
        START,
        0,
    ),
    (
        "seeds",
        "personalized_pagerank(paid, seeds => {})",
        "seed",
        START,
        5,
    ),
    (
        "seeds",
        "temporal_reach(paid, seeds => {}, time => at)",
        "seed",
        START,
        0,
    ),
    (
        "seeds",
        "cascade(paid, seeds => {}, runs => 5)",
        "seed",
        START,
        5,
    ),
    (
        "seeds",
        "cascade_size(paid, seeds => {}, runs => 5)",
        "seed",
        START,
        1,
    ),
    (
        "seeds",
        "sir(paid, seeds => {}, beta => 0.5, gamma => 0.5, steps => 2, runs => 5)",
        "seed",
        START,
        3,
    ),
    (
        "seeds",
        "node_similarity(paid, seeds => {})",
        "seed",
        "there is nothing to compare",
        0,
    ),
    (
        "source",
        "distances(paid, source => {})",
        "source",
        START,
        0,
    ),
    (
        "source",
        "find_cycle(paid, source => {})",
        "source",
        START,
        0,
    ),
    (
        "nodes",
        "induced_edges(paid, nodes => {})",
        "node",
        EMPTY,
        0,
    ),
    (
        "nodes",
        "group_betweenness(paid, nodes => {})",
        "node",
        EMPTY,
        1,
    ),
    (
        "source",
        "shortest_path(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "shortest_path(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "k_shortest_paths(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "k_shortest_paths(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "all_shortest_paths(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "all_shortest_paths(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "max_flow(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "max_flow(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "max_flow_edges(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "max_flow_edges(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "min_cut(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "min_cut(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "node_connectivity(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "node_connectivity(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "min_node_cut(paid, source => {}, target => 5)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "min_node_cut(paid, source => 1, target => {})",
        "target",
        REACH,
        0,
    ),
    (
        "source",
        "betweenness_subset(paid, source => {}, target => 5)",
        "source",
        START,
        5,
    ),
    (
        "target",
        "betweenness_subset(paid, source => 1, target => {})",
        "target",
        REACH,
        5,
    ),
    (
        "source",
        "edge_betweenness_subset(paid, source => {}, target => 5)",
        "source",
        START,
        5,
    ),
    (
        "target",
        "edge_betweenness_subset(paid, source => 1, target => {})",
        "target",
        REACH,
        5,
    ),
    (
        "source",
        "earliest_arrival(paid, source => {}, target => 5, time => at)",
        "source",
        START,
        0,
    ),
    (
        "target",
        "earliest_arrival(paid, source => 1, target => {}, time => at)",
        "target",
        REACH,
        0,
    ),
];
const START: &str = "there is nothing to start from";
const REACH: &str = "there is nothing to reach";
const EMPTY: &str = "the set is empty";

/// Every parameter that takes node ids says so when it is given none, and the
/// answer is as it was.
#[tokio::test]
async fn no_node_is_said() {
    let (ctx, said) = session().await;
    let function = |call: &str| call.split('(').next().unwrap().to_string();
    // The calls above are all there are.
    let sql = "SELECT name, p['name'], p['type'] FROM (SELECT name, unnest(parameters) AS p \
               FROM ursa_functions()) WHERE p['type'] LIKE 'node id%' AND p['name'] <> 'exclude'";
    let listed: BTreeSet<String> = rows(&ctx, sql).await.into_iter().collect();
    let one = |f: &str| {
        listed
            .iter()
            .any(|l| l.starts_with(&format!("{f} ")) && l.ends_with(" id"))
    };
    let called: BTreeSet<String> = CALLS
        .iter()
        .map(|(param, call, ..)| {
            let f = function(call);
            let ids = if one(&f) { "id" } else { "ids" };
            format!("{f} {param} node {ids}")
        })
        .collect();
    assert_eq!(called, listed);

    for (param, call, what, so, count) in CALLS {
        let f = function(call);
        for (value, why) in [
            ("NULL", "it is NULL"),
            ("[NULL, NULL]", "it is NULL"),
            ("[]", "the list is empty"),
            (
                "(SELECT src FROM paid_rows WHERE src > 9)",
                "its query returned no rows",
            ),
            (
                "(SELECT CAST(NULL AS BIGINT))",
                "its query returned only NULL",
            ),
        ] {
            // One node is no list, and an optional one may be NULL.
            let optional = matches!(f.as_str(), "find_cycle" | "node_similarity");
            if value.starts_with('[') && one(&f) || value == "NULL" && optional {
                continue;
            }
            let sql = format!("SELECT * FROM {}", call.replace("{}", value));
            assert_eq!(rows(&ctx, &sql).await.len(), *count, "{sql}");
            let want = format!("{f}({param} =>): no {what} was given ({why}), so {so}");
            assert_eq!(taken(&said), [want], "{sql}");
        }
        // A node: nothing to say. One not in the graph is an error, or from
        // a query is skipped with a notice.
        let node = if *param == "target" { "5" } else { "1" };
        rows(&ctx, &format!("SELECT * FROM {}", call.replace("{}", node))).await;
        assert_eq!(taken(&said), [""; 0], "{call}");
        if f != "induced_edges" {
            let sql = format!("SELECT * FROM {}", call.replace("{}", "99"));
            let error = table(&ctx, &sql).await.unwrap_err();
            let want = format!("{f}({param} =>): 99 is not a node of graph 'paid'");
            assert!(error.starts_with(&want), "{sql}: {error}");
            let sql = format!("SELECT * FROM {}", call.replace("{}", "(SELECT 99)"));
            assert_eq!(rows(&ctx, &sql).await.len(), *count, "{sql}");
            let want = format!(
                "{f}({param} =>): skipped 1 id from the query that is not a node of graph 'paid'"
            );
            assert_eq!(taken(&said), [want], "{sql}");
        }
    }
    // Neither end.
    rows(
        &ctx,
        "SELECT * FROM shortest_path(paid, source => NULL, target => NULL)",
    )
    .await;
    assert_eq!(taken(&said).len(), 2);
}

/// NULL for a parameter a call can do without is not one it was denied, and a
/// call that has an answer without labels has nothing to say.
#[tokio::test]
async fn an_optional_node_is_not_missed() {
    let (ctx, said) = session().await;
    for (call, count) in [
        ("find_cycle(paid)", 3),
        ("find_cycle(paid, source => NULL)", 3),
        (
            "node_similarity(paid, seeds => NULL, pairs => NULL, top_k => 1, direction => 'both')",
            5,
        ),
        ("node_similarity(paid, pairs => (SELECT 1, 3))", 1),
        (
            "modularity(paid, communities => (SELECT src, 1 FROM paid_rows WHERE src > 9))",
            1,
        ),
        ("hop(paid, seeds => 1, exclude => NULL)", 1),
        ("hop(paid, seeds => 1, exclude => [])", 1),
    ] {
        let sql = format!("SELECT * FROM {call}");
        assert_eq!(rows(&ctx, &sql).await.len(), count, "{sql}");
        assert_eq!(taken(&said), [""; 0], "{sql}");
    }
}

/// A query of two columns gives none by its rows.
#[tokio::test]
async fn no_pair_and_no_community_is_said() {
    let (ctx, said) = session().await;
    for (call, what) in [
        ("node_similarity(pairs =>)", "pair"),
        ("community_stats(communities =>)", "community"),
    ] {
        for (query, why) in [
            (
                "SELECT src, dst FROM paid_rows WHERE src > 9",
                "its query returned no rows",
            ),
            (
                "SELECT CAST(NULL AS BIGINT), 1 UNION ALL SELECT 2, CAST(NULL AS BIGINT)",
                "each row of its query has a NULL",
            ),
        ] {
            let sql = call
                .replace("(", "(paid, ")
                .replace("=>", &format!("=> ({query})"));
            let sql = format!("SELECT * FROM {sql}");
            assert_eq!(rows(&ctx, &sql).await, [""; 0], "{sql}");
            let want = format!("{call}: no {what} was given ({why}), so there is nothing to score");
            assert_eq!(taken(&said), [want], "{sql}");
        }
        let sql = call
            .replace("(", "(paid, ")
            .replace("=>", "=> (SELECT 1, 3 UNION ALL SELECT NULL, 1)");
        assert_eq!(rows(&ctx, &format!("SELECT * FROM {sql}")).await.len(), 1);
        assert_eq!(taken(&said), [""; 0], "{sql}");
    }
}

/// `induced_edges` takes any ids, and says so only when none is a node.
#[tokio::test]
async fn a_set_of_no_nodes_is_said() {
    let (ctx, said) = session().await;
    for (nodes, count, want) in [
        ("99", 0, Some("the id given is not a node")),
        (
            "[98, 99, 99, NULL]",
            0,
            Some("none of the 2 ids given is a node"),
        ),
        ("(SELECT 99)", 0, Some("the id given is not a node")),
        ("[1, 2, 99]", 1, None),
        ("[1, 99]", 0, None),
    ] {
        let sql = format!("SELECT * FROM induced_edges(paid, nodes => {nodes})");
        assert_eq!(rows(&ctx, &sql).await.len(), count, "{sql}");
        let want = want
            .map(|w| format!("induced_edges(nodes =>): {w} of graph 'paid', so the set is empty"));
        assert_eq!(taken(&said), Vec::from_iter(want), "{sql}");
    }
}

/// The calls of one `LATERAL` join say it once, and the next statement again.
#[tokio::test]
async fn a_lateral_join_says_it_once() {
    let (ctx, said) = session().await;
    let sql = "SELECT a, b, step FROM (VALUES (NULL, 1), (NULL, 2), (NULL, 3), (1, 3), (1, NULL)) \
               AS t(a, b), LATERAL shortest_path(paid, source => t.a, target => t.b) \
               ORDER BY step";
    for _ in 0..2 {
        assert_eq!(rows(&ctx, sql).await, ["1 3 0", "1 3 1"]);
        assert_eq!(
            taken(&said),
            [
                "shortest_path(source =>): no source was given (it is NULL), so there is nothing \
                 to start from",
                "shortest_path(target =>): no target was given (it is NULL), so there is nothing \
                 to reach"
            ]
        );
    }
}

const GROUPS: &str = "groups => (SELECT * FROM (VALUES ('a', 1), ('b', 1), ('c', 2), ('d', 2), \
                      ('e', 3), ('f', 1), ('g', 1)) AS t(id, g))";
const ROLES: [&str; 5] = [
    "coordinator",
    "itinerant",
    "gatekeeper",
    "representative",
    "liaison",
];

/// The columns `<role>_<of>`, to six decimals.
fn rounded(of: &str) -> String {
    ROLES.map(|r| format!("round({r}_{of}, 6)")).join(", ")
}

#[tokio::test]
async fn expected_brokerage_by_hand() {
    let (ctx, said) = session().await;
    let call = format!("brokerage_roles(small, {GROUPS}, expected => true)");
    // The counts are the columns they were, before the new ones.
    let (names, _) = table(&ctx, &format!("SELECT * FROM {call}")).await.unwrap();
    let (plain, counts) = table(
        &ctx,
        &format!("SELECT * FROM brokerage_roles(small, {GROUPS})"),
    )
    .await
    .unwrap();
    assert_eq!(names[..7], plain[..]);
    let new: Vec<String> = ["expected", "z"]
        .iter()
        .flat_map(|of| ROLES.map(|r| format!("{r}_{of}")))
        .collect();
    assert_eq!(names[7..], new);
    let sql = format!("SELECT id, {}, total FROM {call}", ROLES.join(", "));
    assert_eq!(rows(&ctx, &sql).await, counts);

    // As fractions: a's are 3/5, 1/5, 9/10, 9/10 and 2/5.
    let sql = format!("SELECT id, {} FROM {call}", rounded("expected"));
    assert_eq!(
        rows(&ctx, &sql).await,
        [
            "a 0.6 0.2 0.9 0.9 0.4",
            "b 0.2 0.066667 0.3 0.3 0.133333",
            "c 0.0 1.6 0.666667 0.666667 1.066667",
            "d 0.0 0.4 0.166667 0.166667 0.266667",
            "e 0.0 1.4 0.0 0.0 1.6",
            "f 0.2 0.066667 0.3 0.3 0.133333",
            "g 0.0 0.0 0.0 0.0 0.0"
        ]
    );
    // NULL where the count is the same however the groups fall: c is of a
    // group of two, so it is never a coordinator.
    let sql = format!("SELECT id, {} FROM {call}", rounded("z"));
    assert_eq!(
        rows(&ctx, &sql).await,
        [
            "a 0.544331 -0.5 0.120386 0.120386 -0.685994",
            "b -0.5 -0.267261 1.527525 -0.654654 -0.392232",
            "c NULL -1.477098 2.110579 -0.894427 -0.069171",
            "d NULL -0.816497 -0.447214 2.236068 -0.603023",
            "e NULL -0.5 NULL NULL 0.5",
            "f -0.5 -0.267261 1.527525 -0.654654 -0.392232",
            "g NULL NULL NULL NULL NULL"
        ]
    );
    assert_eq!(taken(&said), [""; 0]);
}

/// A node left out, and a node without a group, are dealt none: the others'
/// numbers are the same either way.
#[tokio::test]
async fn expected_brokerage_leaves_nodes_out() {
    let (ctx, _) = session().await;
    let columns = format!("id, {}, {}", rounded("expected"), rounded("z"));
    let mut want = vec![
        "a 0.1 0.1 0.3 0.3 0.2 -0.333333 -0.333333 1.527525 -0.654654 -0.5",
        "b 0.1 0.1 0.3 0.3 0.2 -0.333333 -0.333333 1.527525 -0.654654 -0.5",
        "c 0.0 1.2 0.8 0.8 1.2 NULL -1.376494 1.886484 -1.069045 -0.229416",
        "d 0.0 0.3 0.2 0.2 0.3 NULL -0.654654 -0.5 2.0 -0.654654",
        "e 0.0 0.8 0.0 0.0 1.2 NULL 0.333333 NULL NULL -0.333333",
        "g 0.0 0.0 0.0 0.0 0.0 NULL NULL NULL NULL NULL",
    ];
    let sql = format!(
        "SELECT {columns} FROM brokerage_roles(small, {GROUPS}, expected => true, exclude => 'f')"
    );
    assert_eq!(rows(&ctx, &sql).await, want);
    want.insert(5, "f NULL NULL NULL NULL NULL NULL NULL NULL NULL NULL");
    let groups = GROUPS.replace("('f', 1)", "('f', NULL)");
    let sql = format!("SELECT {columns} FROM brokerage_roles(small, {groups}, expected => true)");
    assert_eq!(rows(&ctx, &sql).await, want);
    // One group: every path is a coordinator's, whoever is in it.
    let sql = "SELECT count(*) FROM brokerage_roles(small, groups => (SELECT id, 1 FROM \
               small_nodes), expected => true) WHERE coordinator = total AND \
               coordinator_expected = total AND liaison_expected = 0 AND coordinator_z IS NULL \
               AND liaison_z IS NULL";
    assert_eq!(rows(&ctx, sql).await, ["7"]);
}

async fn numbers(ctx: &SessionContext, sql: &str) -> Vec<f64> {
    let rows = rows(ctx, sql).await;
    let cells = rows.iter().flat_map(|r| r.split(' '));
    cells.map(|x| x.parse().unwrap()).collect()
}

#[tokio::test]
async fn expected_brokerage_of_the_email_sample() {
    let (ctx, _) = session().await;
    let call = "brokerage_roles(email, groups => (SELECT id, department FROM email_nodes), \
                expected => true)";
    let list = |of: &str| ROLES.map(|r| format!("{r}_{of}")).join(", ");
    let sql = format!(
        "SELECT {} FROM {call} WHERE id IN (20, 114, 115) ORDER BY id",
        list("expected")
    );
    // sna 2.8: b$raw.nli[, "t"] * b$exp.nli[, 1:5] / b$exp.nli[, "t"].
    let want = [
        5.57142857142857,
        16.92,
        22.2857142857143,
        22.2857142857143,
        67.9371428571429,
        33.05714285714286,
        100.392,
        132.2285714285715,
        132.2285714285715,
        403.0937142857143,
        26.02285714285714,
        109.234285714286,
        121.8342857142857,
        121.8342857142857,
        431.0742857142858,
    ];
    let got = numbers(&ctx, &sql).await;
    assert_eq!(got.len(), want.len());
    for (got, want) in got.iter().zip(want) {
        assert!((got - want).abs() < 1e-10, "{got} {want}");
    }
    let sums = ROLES.map(|r| format!("sum({r}_expected)")).join(", ");
    let got = numbers(&ctx, &format!("SELECT {sums} FROM {call}")).await;
    let want = [
        331.531682539683,
        1484.509333333333,
        1573.714349206349,
        1573.714349206349,
        5904.530285714286,
    ];
    for (got, want) in got.iter().zip(want) {
        assert!((got - want).abs() < 1e-8, "{got} {want}");
    }
    // numpy: (count - mean) / sd over 200,000 shuffles.
    let sql = format!(
        "SELECT {} FROM {call} WHERE id IN (20, 114, 115) ORDER BY id",
        list("z")
    );
    let want = [
        20.081, -2.753, -0.801, -2.284, -3.914, -1.117, -2.276, -0.295, -0.295, 1.317, -0.708,
        -2.127, -0.054, 0.007, 0.888,
    ];
    let got = numbers(&ctx, &sql).await;
    assert_eq!(got.len(), want.len());
    for (got, want) in got.iter().zip(want) {
        assert!(
            (got - want).abs() < 0.01 * want.abs() + 0.01,
            "{got} {want}"
        );
    }
}

/// The outputs `ursa_functions()` lists without a condition are the columns of
/// a plain call, and all it lists those of a call that meets it.
#[tokio::test]
async fn a_conditional_output_says_when() {
    let (ctx, _) = session().await;
    let sql = "SELECT name, o['name'], o['condition'] FROM (SELECT name, unnest(outputs) AS o \
               FROM ursa_functions()) WHERE o['condition'] IS NOT NULL AND name <> \
               'brokerage_roles'";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "articulation_points stranded_weight with values or attribute",
            "personalized_pagerank seed with per_seed => true",
            "rewire copy with copies",
        ]
    );
    let sql = "SELECT o['condition'], count(*) FROM (SELECT unnest(outputs) AS o FROM \
               ursa_functions() WHERE name = 'brokerage_roles') GROUP BY 1 ORDER BY 2";
    assert_eq!(
        rows(&ctx, sql).await,
        ["NULL 7", "with expected => true 10"]
    );
    for (function, plain, with) in [
        (
            "articulation_points",
            "paid",
            "values => (SELECT src, 1.0 FROM paid_rows WHERE src < 3)",
        ),
        (
            "personalized_pagerank",
            "paid, seeds => 1",
            "per_seed => true",
        ),
        ("rewire", "paid, seed => 1", "copies => 2"),
        (
            "brokerage_roles",
            "small, groups => (SELECT id, 1 FROM small_nodes)",
            "expected => true",
        ),
    ] {
        for (args, condition) in [
            (plain.to_string(), "WHERE o['condition'] IS NULL"),
            (format!("{plain}, {with}"), ""),
        ] {
            let call = format!("SELECT * FROM {function}({args})");
            let (mut columns, _) = table(&ctx, &call).await.unwrap();
            // An algorithm's `id` is not listed.
            if function == "articulation_points" {
                columns.remove(0);
            }
            let sql = format!(
                "SELECT o['name'] FROM (SELECT unnest(outputs) AS o FROM ursa_functions() \
                 WHERE name = '{function}') {condition}"
            );
            assert_eq!(rows(&ctx, &sql).await, columns, "{call}");
        }
    }
}
