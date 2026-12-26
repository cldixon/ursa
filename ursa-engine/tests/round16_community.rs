//! `label_propagation(synchronous => true)`, `clustering_coefficient(mode =>)`
//! and `brokerage_roles` in SQL (URSA-232).
//!
//! The references:
//!
//! - LDBC Graphalytics' two example graphs with its own outputs for CDLP and
//!   LCC, and a made-up graph of 1,200 nodes whose outputs come from the plain
//!   Python in `usecases/standard-graphs/fixture.py`, all under
//!   `usecases/standard-graphs/sample/graphalytics`;
//! - NetworkX 3.7: `nx.clustering` of the `nx.DiGraph` of the rows;
//! - the email study's `MATCH` query (`usecases/email/queries/06-broker-roles.sql`)
//!   and the numbers it expects;
//! - for the rest, a few lines of Python that follow each definition word for
//!   word (every node's votes counted, every `a -> b -> c` looked at).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::{ArrayRef, Int64Array};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path)
}

/// Graph `graph` over the tables `<graph>_rows` and, if `nodes`,
/// `<graph>_nodes`.
async fn over(ctx: &SessionContext, graph: &str, nodes: bool) {
    let table = |t: &str| TableReference::bare(format!("{graph}_{t}"));
    let def = GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(table("rows"), "src", "dst"),
        vertices: nodes.then(|| VertexTable::new(table("nodes"), "id")),
    };
    create_graph(ctx, def, false, false).await.unwrap();
}

async fn define(ctx: &SessionContext, graph: &str, rows: &str, nodes: Option<&str>) {
    let views = [("rows", Some(rows)), ("nodes", nodes)];
    for (name, sql) in views {
        if let Some(sql) = sql {
            let sql = format!("CREATE VIEW {graph}_{name} AS {sql}");
            ctx.sql(&sql).await.unwrap();
        }
    }
    over(ctx, graph, nodes.is_some()).await;
}

/// - `karate`: 34 nodes, each friendship one directed row.
/// - `email`: the email study's sample, 127 people and their departments.
/// - `small`: a to f with rows both ways, parallel rows and a self-loop; g
///   alone.
/// - `names`: string ids, the first seen not the smallest; a self-loop at
///   lone, and alone on no edge.
async fn session() -> SessionContext {
    let ctx = new_session();
    let karate = repo("datasets/karate_edges.csv");
    let karate = format!("SELECT src, dst FROM '{}'", karate.display());
    define(&ctx, "karate", &karate, None).await;
    let email = |file: &str| {
        let path = repo("usecases/email/sample").join(file);
        format!("SELECT * FROM '{}'", path.display())
    };
    let (rows, nodes) = (email("edges.parquet"), email("nodes.parquet"));
    define(&ctx, "email", &rows, Some(&nodes)).await;
    define(
        &ctx,
        "small",
        "SELECT * FROM (VALUES ('a', 'b'), ('a', 'b'), ('b', 'a'), ('b', 'c'), ('c', 'd'), \
         ('c', 'a'), ('a', 'c'), ('d', 'd'), ('d', 'e'), ('e', 'c'), ('e', 'b'), ('f', 'a'), \
         ('e', 'f')) AS t(src, dst)",
        Some("SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g')) AS t(id)"),
    )
    .await;
    define(
        &ctx,
        "names",
        "SELECT * FROM (VALUES ('b10', 'b9', 1), ('b9', 'a', 1), ('a', 'b10', 1), \
         ('Z', 'b9', 3), ('é', 'b10', 1), ('é', 'z', 1), ('z', 'q', 1), ('q', 'é', 5), \
         ('q', 'lone', 1), ('lone', 'lone', 0)) AS t(src, dst, w)",
        Some(
            "SELECT * FROM (VALUES ('b10'), ('b9'), ('a'), ('Z'), ('é'), ('z'), ('q'), \
             ('lone'), ('alone')) AS t(id)",
        ),
    )
    .await;
    ctx
}

/// The rows `sql` returns, each its values as text with a space between.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let mut out = Vec::new();
    for b in batches {
        let options = FormatOptions::default().with_null("NULL");
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c, &options).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            let row: Vec<String> = columns.iter().map(|c| c.value(i).to_string()).collect();
            out.push(row.join(" "));
        }
    }
    out
}

async fn one(ctx: &SessionContext, sql: &str) -> String {
    rows(ctx, sql).await.join("; ")
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    let e = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await.expect_err(sql),
        Err(e) => e,
    };
    user_message(&e)
}

fn notices(ctx: &SessionContext) -> Arc<Mutex<Vec<String>>> {
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    said
}

/// A Graphalytics file's lines, each its fields.
fn fields(name: &str, suffix: &str) -> Vec<Vec<String>> {
    let path = repo("usecases/standard-graphs/sample/graphalytics")
        .join(name)
        .join(format!("{name}{suffix}"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    text.lines()
        .map(|l| l.split_whitespace().map(str::to_string).collect())
        .collect()
}

/// The graph `name` of Graphalytics' layout as the graph `g`, its edges as
/// the file lists them, and with every edge the other way too if `both_ways`.
/// The nodes come in descending order, so that a node's number says nothing
/// about its id.
async fn graphalytics(name: &str, both_ways: bool) -> SessionContext {
    let id = |s: &String| s.parse::<i64>().unwrap();
    let ctx = new_session();
    let mut nodes: Vec<i64> = fields(name, ".v").iter().map(|f| id(&f[0])).collect();
    nodes.sort_unstable_by(|a, b| b.cmp(a));
    let edges = fields(name, ".e");
    let mut ends: Vec<(i64, i64)> = edges.iter().map(|f| (id(&f[0]), id(&f[1]))).collect();
    if both_ways {
        ends.extend(ends.clone().into_iter().map(|(s, d)| (d, s)));
    }
    let (src, dst): (Vec<i64>, Vec<i64>) = ends.into_iter().unzip();
    let column = |x: Vec<i64>| -> ArrayRef { Arc::new(Int64Array::from(x)) };
    let rows = [("src", column(src)), ("dst", column(dst))];
    let nodes = [("id", column(nodes))];
    ctx.register_batch("g_rows", RecordBatch::try_from_iter(rows).unwrap())
        .unwrap();
    ctx.register_batch("g_nodes", RecordBatch::try_from_iter(nodes).unwrap())
        .unwrap();
    over(&ctx, "g", true).await;
    ctx
}

/// The graphs with reference outputs: whether they are directed, and the
/// rounds of CDLP their properties files set.
const GRAPHALYTICS: [(&str, bool, u32); 3] = [
    ("example-directed", true, 2),
    ("example-undirected", false, 2),
    ("fixture", true, 10),
];

/// Label by label, as LDBC's validator compares them.
#[tokio::test]
async fn cdlp_is_graphalytics() {
    for (name, _, rounds) in GRAPHALYTICS {
        let want: Vec<String> = fields(name, "-CDLP").iter().map(|f| f.join(" ")).collect();
        // An undirected graph: each edge once, or both ways.
        for both_ways in [false, true] {
            if both_ways && name != "example-undirected" {
                continue;
            }
            let ctx = graphalytics(name, both_ways).await;
            let sql = format!(
                "SELECT id, label_propagation FROM label_propagation(g, synchronous => true, \
                 max_iter => {rounds}) ORDER BY id"
            );
            assert_eq!(rows(&ctx, &sql).await, want, "{name}");
        }
    }
}

/// On a graph large enough for its index to be renumbered for locality
/// (65,536 edges), with parallel rows, self-loops and ids that run against the
/// order they are seen in: the rounds written out in SQL, as
/// `usecases/standard-graphs/validate.py` does.
#[tokio::test]
async fn cdlp_is_the_rounds_in_sql() {
    let ctx = new_session();
    define(
        &ctx,
        "g",
        "SELECT 9999 - src AS src, 9999 - dst AS dst \
         FROM rmat(scale => 12, edge_factor => 17, seed => 4)",
        None,
    )
    .await;
    let run = |sql: String| {
        let ctx = &ctx;
        async move { rows(ctx, &sql).await }
    };
    run(
        "CREATE TABLE ties AS SELECT src AS id, dst AS other FROM g_rows \
         UNION ALL SELECT dst, src FROM g_rows"
            .into(),
    )
    .await;
    run("CREATE TABLE labels0 AS SELECT DISTINCT id, id AS label FROM ties".into()).await;
    for round in 1..=3 {
        let before = round - 1;
        run(format!(
            "CREATE TABLE labels{round} AS SELECT id, label FROM (
               SELECT id, label, row_number() OVER (PARTITION BY id ORDER BY votes DESC, label) AS p
               FROM (SELECT t.id, l.label, count(*) AS votes FROM ties t
                     JOIN labels{before} l ON l.id = t.other GROUP BY t.id, l.label))
             WHERE p = 1"
        ))
        .await;
        let sql = |from: &str| format!("SELECT id, label FROM {from} ORDER BY id");
        let got = sql(&format!(
            "(SELECT id, label_propagation AS label FROM label_propagation(g, \
             synchronous => true, max_iter => {round}))"
        ));
        let want = run(sql(&format!("labels{round}"))).await;
        assert!(want.len() > 3_000);
        assert_eq!(run(got).await, want, "round {round}");
    }
}

/// Within LDBC's 0.01%, and in fact within rounding.
#[tokio::test]
async fn lcc_is_graphalytics() {
    for (name, directed, _) in GRAPHALYTICS {
        let modes: &[&str] = match directed {
            true => &["graphalytics"],
            // Every edge both ways: all three are one coefficient.
            false => &["graphalytics", "undirected", "fagiolo"],
        };
        let ctx = graphalytics(name, !directed).await;
        for mode in modes {
            let sql = format!(
                "SELECT id, clustering_coefficient FROM clustering_coefficient(g, \
                 mode => '{mode}') ORDER BY id"
            );
            let got = rows(&ctx, &sql).await;
            let want = fields(name, "-LCC");
            assert_eq!(got.len(), want.len());
            for (got, want) in got.iter().zip(want) {
                let (id, x) = got.split_once(' ').unwrap();
                assert_eq!(id, want[0], "{name}");
                let (x, want): (f64, f64) = (x.parse().unwrap(), want[1].parse().unwrap());
                assert!(
                    (x - want).abs() <= 1e-12,
                    "{name}, {mode}, {id}: {x} {want}"
                );
            }
        }
    }
}

/// Ties go by the ids, as strings compare, and not by the order the nodes
/// are first seen in.
#[tokio::test]
async fn string_ids_tie_in_their_order() {
    let ctx = session().await;
    // In the order of the node table: b10, b9, a, Z, é, z, q, lone, alone.
    for (options, want) in [
        ("max_iter => 1", "a Z b10 b9 b10 q lone lone alone"),
        ("max_iter => 2", "b10 a Z Z a b10 b10 lone alone"),
        ("max_iter => 3", "a Z a a b10 a a lone alone"),
        ("max_iter => 10", "Z a Z Z a a a lone alone"),
        // A row of weight 0 casts no vote.
        ("max_iter => 1, weight => w", "a Z b10 b9 q q é q alone"),
        ("max_iter => 2, weight => w", "Z b9 Z Z é q q é alone"),
        ("max_iter => 10, weight => w", "Z b9 Z Z é q q é alone"),
        // Neither is read.
        (
            "max_iter => 3, seed => 7, parallel => true",
            "a Z a a b10 a a lone alone",
        ),
    ] {
        let sql = format!(
            "SELECT label_propagation FROM label_propagation(names, synchronous => true, {options})"
        );
        assert_eq!(rows(&ctx, &sql).await.join(" "), want, "{options}");
    }
    // The column is of the ids' type, and can be joined to them.
    let sql = "SELECT DISTINCT arrow_typeof(label_propagation) FROM label_propagation(names, \
               synchronous => true, max_iter => 2)";
    assert_eq!(one(&ctx, sql).await, "Utf8");
    let sql = "SELECT count(*) FROM label_propagation(names, synchronous => true, max_iter => 2) \
               JOIN names_nodes n ON n.id = label_propagation";
    assert_eq!(one(&ctx, sql).await, "9");
    // Inside algorithms(), beside the default, whose labels are numbers.
    let sql = "SELECT string_agg(s, ' '), min(arrow_typeof(d)) FROM algorithms(names, \
               s => label_propagation(synchronous => true, max_iter => 2), \
               d => label_propagation(seed => 1))";
    assert_eq!(
        one(&ctx, sql).await,
        "b10 a Z Z a b10 b10 lone alone UInt32"
    );
    for output in ["view", "dictionary"] {
        let set = format!("SET ursa.id_output = '{output}'");
        ctx.sql(&set).await.unwrap().collect().await.unwrap();
        let sql = "SELECT id, label_propagation FROM label_propagation(names, \
                   synchronous => true, max_iter => 2) ORDER BY id LIMIT 3";
        let want = ["Z Z", "a Z", "alone alone"];
        assert_eq!(rows(&ctx, sql).await, want, "{output}");
    }
}

/// A node or an edge left out is as if it had never been there.
#[tokio::test]
async fn synchronous_labels_without_some_nodes_and_edges() {
    let ctx = session().await;
    define(
        &ctx,
        "kept",
        "SELECT src, dst FROM karate_rows WHERE src NOT IN (0, 5) AND dst NOT IN (0, 5) AND \
         NOT (src = 2 AND dst = 3)",
        Some(
            "SELECT * FROM (SELECT src AS id FROM karate_rows UNION SELECT dst FROM karate_rows) \
             WHERE id NOT IN (0, 5) ORDER BY id DESC",
        ),
    )
    .await;
    for rounds in [1, 2, 9] {
        let run = |graph: &str, options: &str| {
            format!(
                "SELECT id, label_propagation FROM label_propagation({graph}, \
                 synchronous => true, max_iter => {rounds}{options}) ORDER BY id"
            )
        };
        let left_out = ", exclude => [0, 5], exclude_edges => (SELECT 2, 3)";
        let got = rows(&ctx, &run("karate", left_out)).await;
        assert_eq!(got.len(), 32);
        assert_eq!(got, rows(&ctx, &run("kept", "")).await, "{rounds}");
    }
}

#[tokio::test]
async fn the_rounds_may_not_settle_and_labels_are_its_own() {
    let ctx = session().await;
    let said = notices(&ctx);
    let taken = || std::mem::take(&mut *said.lock().unwrap());
    // A clique settles, and says nothing.
    define(
        &ctx,
        "clique",
        "SELECT * FROM (VALUES (7, 3), (3, 5), (5, 7)) AS t(src, dst)",
        None,
    )
    .await;
    let sql = "SELECT DISTINCT label_propagation FROM label_propagation(clique, \
               synchronous => true)";
    assert_eq!(one(&ctx, sql).await, "3");
    assert_eq!(taken(), [""; 0]);
    rows(
        &ctx,
        "SELECT * FROM label_propagation(names, synchronous => true, max_iter => 10)",
    )
    .await;
    assert_eq!(
        taken(),
        [
            "label_propagation(synchronous => true): labels were still changing after 10 rounds \
             (max_iter => 10). Labels updated all at once can swap between nodes for ever, so \
             more rounds may not settle them"
        ]
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM label_propagation(names, synchronous => true, \
             labels => (SELECT 'a', 'x'))"
        )
        .await,
        "label_propagation(synchronous => true) starts every node from a label of its own, so it \
         takes no 'labels'; leave one of the two out"
    );
}

/// `nx.clustering(nx.DiGraph(rows))`, NetworkX 3.7, and Graphalytics' by its
/// definition.
#[tokio::test]
async fn directed_clustering() {
    let ctx = session().await;
    let half = "0.16666666666666666";
    let third = "0.3333333333333333";
    for (mode, want) in [
        (
            "fagiolo",
            format!("a 0.25; b 0.5; c {third}; d 0.5; e {half}; f 0.0; g 0.0"),
        ),
        (
            "graphalytics",
            format!("a {half}; b 0.5; c {third}; d 0.5; e {half}; f 0.0; g 0.0"),
        ),
    ] {
        let sql = format!(
            "SELECT id, clustering_coefficient FROM clustering_coefficient(small, \
             mode => '{mode}') ORDER BY id"
        );
        assert_eq!(one(&ctx, &sql).await, want);
    }
    for (graph, mode, ids, want, sum) in [
        (
            "karate",
            "fagiolo",
            "0, 1, 2, 33",
            [
                0.075,
                0.16666666666666666,
                0.12222222222222222,
                0.05514705882352941,
            ]
            .as_slice(),
            9.7008541295306,
        ),
        (
            "email",
            "fagiolo",
            "20, 114, 115",
            &[0.315989847715736, 0.07931034482758621, 0.06896551724137931],
            32.697098538691584,
        ),
        (
            "email",
            "graphalytics",
            "20, 114, 115",
            &[0.3125, 0.07931034482758621, 0.06896551724137931],
            32.371561896805986,
        ),
    ] {
        let from = format!("FROM clustering_coefficient({graph}, mode => '{mode}')");
        let sql = format!("SELECT clustering_coefficient {from} WHERE id IN ({ids}) ORDER BY id");
        let got: Vec<f64> = rows(&ctx, &sql)
            .await
            .iter()
            .map(|x| x.parse().unwrap())
            .collect();
        assert_eq!(got, want, "{graph}, {mode}");
        let total = one(&ctx, &format!("SELECT sum(clustering_coefficient) {from}")).await;
        let total: f64 = total.parse().unwrap();
        assert!((total - sum).abs() < 1e-10, "{graph}, {mode}: {total}");
    }
    // The default is what it was, and one call can take all three.
    let sql = "SELECT count(*) FROM algorithms(email, u => clustering_coefficient(), \
               f => clustering_coefficient(mode => 'fagiolo'), \
               g => clustering_coefficient(mode => 'graphalytics')) a \
               JOIN clustering_coefficient(email) c ON c.id = a.id \
               JOIN clustering_coefficient(email, mode => 'fagiolo') f ON f.id = a.id \
               JOIN clustering_coefficient(email, mode => 'graphalytics') g ON g.id = a.id \
               JOIN clustering_coefficient(email, mode => 'undirected') u ON u.id = a.id \
               WHERE a.u = c.clustering_coefficient AND a.f = f.clustering_coefficient AND \
               a.g = g.clustering_coefficient AND a.u = u.clustering_coefficient";
    assert_eq!(one(&ctx, sql).await, "127");
}

#[tokio::test]
async fn directed_clustering_refuses_a_weight() {
    let ctx = session().await;
    for (call, want) in [
        (
            "clustering_coefficient(names, mode => 'fagiolo', weight => w)",
            "clustering_coefficient(mode => 'fagiolo') takes no weight; only mode => \
             'undirected' does",
        ),
        (
            "algorithms(names, clustering_coefficient(weight => w, mode => 'graphalytics'))",
            "algorithms(): clustering_coefficient(mode => 'graphalytics') takes no weight; only \
             mode => 'undirected' does",
        ),
        (
            "clustering_coefficient(names, mode => 'directed')",
            "clustering_coefficient(mode => 'directed') is not supported; use one of 'undirected', \
             'graphalytics', 'fagiolo'",
        ),
    ] {
        let got = error(&ctx, &format!("SELECT * FROM {call}")).await;
        assert_eq!(got, want, "{call}");
    }
}

const DEPARTMENTS: &str = "groups => (SELECT id, department FROM email_nodes)";

/// The email study's numbers, and its `MATCH` query person by person.
#[tokio::test]
async fn the_email_studys_brokers() {
    let ctx = session().await;
    let sql = format!(
        "SELECT sum(coordinator), sum(itinerant), sum(gatekeeper), sum(representative), \
         sum(liaison), sum(total), count(*) FROM brokerage_roles(email, {DEPARTMENTS})"
    );
    assert_eq!(one(&ctx, &sql).await, "4417 229 2148 2209 1865 10868 127");
    let sql =
        format!("SELECT * FROM brokerage_roles(email, {DEPARTMENTS}) WHERE id IN (20, 114, 115) ORDER BY id");
    assert_eq!(
        rows(&ctx, &sql).await,
        [
            "20 120 0 15 0 0 135",
            "114 9 54 123 123 492 801",
            "115 13 64 120 122 491 810"
        ]
    );
    let sql = format!(
        "WITH chains AS (
           SELECT a.id AS a, b.id AS b, c.id AS c, a.department AS da, b.department AS db,
                  c.department AS dc
           FROM (SELECT DISTINCT src, dst FROM email_rows WHERE src <> dst) x
           JOIN (SELECT DISTINCT src, dst FROM email_rows WHERE src <> dst) y ON y.src = x.dst
           JOIN email_nodes a ON a.id = x.src JOIN email_nodes b ON b.id = x.dst
           JOIN email_nodes c ON c.id = y.dst
           WHERE x.src <> y.dst
             AND NOT EXISTS (SELECT 1 FROM email_rows l WHERE l.src = x.src AND l.dst = y.dst)
         ), counted AS (
           SELECT b, sum(CASE WHEN da = db AND db = dc THEN 1 ELSE 0 END) AS coordinator,
                  sum(CASE WHEN da = dc AND da <> db THEN 1 ELSE 0 END) AS itinerant,
                  sum(CASE WHEN db = dc AND da <> db THEN 1 ELSE 0 END) AS gatekeeper,
                  sum(CASE WHEN da = db AND db <> dc THEN 1 ELSE 0 END) AS representative,
                  sum(CASE WHEN da <> db AND db <> dc AND da <> dc THEN 1 ELSE 0 END) AS liaison
           FROM chains GROUP BY b)
         SELECT count(*) FROM brokerage_roles(email, {DEPARTMENTS}) r
         LEFT JOIN counted c ON c.b = r.id
         WHERE r.coordinator = coalesce(c.coordinator, 0) AND r.itinerant = coalesce(c.itinerant, 0)
           AND r.gatekeeper = coalesce(c.gatekeeper, 0)
           AND r.representative = coalesce(c.representative, 0)
           AND r.liaison = coalesce(c.liaison, 0)"
    );
    assert_eq!(one(&ctx, &sql).await, "127");
}

const GROUPS: &str = "groups => (SELECT * FROM (VALUES ('a', 1), ('b', 1), ('c', 2), ('d', 2), \
                      ('e', 3), ('f', 1), ('g', 1)) AS t(id, g))";

/// Rows both ways, parallel rows, a self-loop and a node alone.
#[tokio::test]
async fn brokers_by_hand() {
    let ctx = session().await;
    let said = notices(&ctx);
    let sql = format!("SELECT * FROM brokerage_roles(small, {GROUPS})");
    assert_eq!(
        rows(&ctx, &sql).await,
        [
            "a 1 0 1 1 0 3",
            "b 0 0 1 0 0 1",
            "c 0 0 3 0 1 4",
            "d 0 0 0 1 0 1",
            "e 0 1 0 0 2 3",
            "f 0 0 1 0 0 1",
            "g 0 0 0 0 0 0"
        ]
    );
    assert_eq!(said.lock().unwrap().as_slice(), [""; 0]);
    // The graph without f, and f in the graph without a group, count the
    // same paths; only the second has a row for f.
    let sql = format!("SELECT * FROM brokerage_roles(small, {GROUPS}, exclude => 'f')");
    let mut want = vec![
        "a 0 0 1 0 0 1",
        "b 0 0 1 0 0 1",
        "c 0 0 3 0 1 4",
        "d 0 0 0 1 0 1",
        "e 0 1 0 0 1 2",
        "g 0 0 0 0 0 0",
    ];
    assert_eq!(rows(&ctx, &sql).await, want);
    want.insert(5, "f NULL NULL NULL NULL NULL NULL");
    for f in ["", " UNION ALL SELECT 'f', NULL"] {
        let sql = format!(
            "SELECT * FROM brokerage_roles(small, groups => (SELECT * FROM (VALUES ('a', 'x'), \
             ('b', 'x'), ('c', 'y'), ('d', 'y'), ('e', 'z'), ('g', 'x')) AS t(id, g){f}))"
        );
        assert_eq!(rows(&ctx, &sql).await, want);
        assert_eq!(
            std::mem::take(&mut *said.lock().unwrap()),
            [
                "brokerage_roles(): 1 of 7 nodes have no group, so their counts are NULL and no \
                 path through or between them is counted"
            ]
        );
    }
}

#[tokio::test]
async fn brokers_when_some_have_no_group() {
    let ctx = session().await;
    let groups = "groups => (SELECT id, department FROM email_nodes WHERE id % 5 <> 0)";
    let sql = format!(
        "SELECT sum(coordinator), sum(itinerant), sum(gatekeeper), sum(representative), \
         sum(liaison), count(*), count(total) FROM brokerage_roles(email, {groups})"
    );
    assert_eq!(one(&ctx, &sql).await, "2125 109 1100 1115 913 127 101");
    // One group for all: every open path is a coordinator's.
    let sql = "SELECT sum(coordinator), sum(total) FROM brokerage_roles(email, \
               groups => (SELECT id, 'all' FROM email_nodes))";
    assert_eq!(one(&ctx, sql).await, "10868 10868");
    assert!(error(&ctx, "SELECT * FROM brokerage_roles(email)")
        .await
        .starts_with("brokerage_roles() needs 'groups'"));
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM brokerage_roles(email, groups => (SELECT 1, 'a' UNION ALL SELECT 1, \
             'b'))"
        )
        .await,
        "brokerage_roles(groups =>) gives node 1 more than one group; give each node one row"
    );
}
