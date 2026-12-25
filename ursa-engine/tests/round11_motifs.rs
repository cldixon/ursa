//! `reciprocity`, `node_reciprocity`, `dyad_census`, `triad_census` and
//! `directed_triangles` in SQL (URSA-189).
//!
//! Expected values are literals from NetworkX 3.7 over `G`, the `nx.DiGraph`
//! of the rows without self-loops: `nx.overall_reciprocity(G)`,
//! `nx.reciprocity(G, G.nodes)`, `nx.triadic_census(G)` and the 3-node
//! cycles of `nx.simple_cycles(G, length_bound=3)`; the feed-forward
//! triangles from a scan of every node triple in Python. python-igraph
//! 1.0.0's `reciprocity`, `dyad_census` and `triad_census` over the
//! simplified graph agree (over the rows as they are, its `reciprocity`
//! counts a parallel row as an edge more).

use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

type Said = Arc<Mutex<Vec<String>>>;

const TYPES: [&str; 16] = [
    "003", "012", "102", "021D", "021U", "021C", "111D", "111U", "030T", "030C", "201", "120D",
    "120U", "120C", "210", "300",
];

/// - `karate`: 34 nodes, no edge both ways;
/// - `small`: a parallel row (a-b), rows both ways (a-b, c-d, c-e),
///   self-loops (e, and g, which has no other edge), and h on no row;
/// - `net`: 200 nodes and 3,200 rows, 137 of them parallel or self-loops,
///   820 pairs both ways; `half` splits its rows;
/// - `oneway`: the rows of `net` whose reverse is not one.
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
    let ties = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    for (table, sql) in [
        ("ties", format!("SELECT src, dst FROM '{}'", ties.display())),
        ("members", "SELECT value AS id FROM range(0, 34)".into()),
        (
            "links",
            "SELECT * FROM (VALUES ('a', 'b'), ('a', 'b'), ('b', 'a'), ('b', 'c'), ('c', 'a'), \
             ('c', 'd'), ('d', 'c'), ('d', 'e'), ('e', 'c'), ('c', 'e'), ('e', 'e'), ('a', 'd'), \
             ('f', 'e'), ('g', 'g')) AS t(src, dst)"
                .into(),
        ),
        (
            "letters",
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h')) \
             AS t(id)"
                .into(),
        ),
        (
            "rows",
            "WITH r AS (SELECT value AS i, (value * 7919 % 10007) % 200 AS s, \
             ((value * value * 31 + value * 17) % 10007) % 200 AS d FROM range(0, 2400)) \
             SELECT s AS src, d AS dst, i % 2 AS half FROM r \
             UNION ALL SELECT d, s, i % 2 FROM r WHERE i % 3 = 0"
                .into(),
        ),
        ("people", "SELECT value AS id FROM range(0, 200)".into()),
        (
            "unanswered",
            "SELECT src, dst FROM rows r WHERE NOT EXISTS \
             (SELECT 1 FROM rows b WHERE b.src = r.dst AND b.dst = r.src)"
                .into(),
        ),
    ] {
        ctx.sql(&format!("CREATE TABLE {table} AS {sql}"))
            .await
            .unwrap()
            .collect()
            .await
            .unwrap();
    }
    for (graph, edges, vertices) in [
        ("karate", "ties", "members"),
        ("small", "links", "letters"),
        ("net", "rows", "people"),
        ("oneway", "unanswered", "people"),
    ] {
        make_graph(&ctx, graph, edges, vertices).await;
    }
    (ctx, said)
}

async fn make_graph(ctx: &SessionContext, graph: &str, edges: &str, vertices: &str) {
    let def = GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
        vertices: Some(VertexTable::new(TableReference::bare(vertices), "id")),
    };
    create_graph(ctx, def, false, false).await.unwrap();
}

/// The rows `sql` returns, each as its values joined by spaces.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches: Vec<RecordBatch> = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let options = FormatOptions::default().with_null("NULL");
    let mut out = Vec::new();
    for b in batches {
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

async fn error(ctx: &SessionContext, sql: &str) -> String {
    match ctx.sql(sql).await {
        Ok(frame) => match frame.collect().await {
            Ok(_) => panic!("{sql} should have failed"),
            Err(e) => user_message(&e),
        },
        Err(e) => user_message(&e),
    }
}

async fn assert_triads(ctx: &SessionContext, args: &str, want: [u64; 16]) {
    let got = rows(ctx, &format!("SELECT * FROM triad_census({args})")).await;
    let want: Vec<String> = TYPES
        .iter()
        .zip(want)
        .map(|(t, n)| format!("{t} {n}"))
        .collect();
    assert_eq!(got, want, "{args}");
}

/// Every node of `small` but c, whose edges make its triangles.
const NOT_C: &str = "small, exclude => ['c']";

#[tokio::test]
async fn reciprocity_is_networkxs() {
    let (ctx, _) = session().await;
    for (args, want) in [
        ("karate", "0.0"),
        ("small", "0.5454545454545454"),
        ("net", "0.5354227881162259"),
        ("oneway", "0.0"),
        (NOT_C, "0.4"),
        // b -> a goes, and with it the pair both ways.
        ("small, exclude_edges => (SELECT 'b', 'a')", "0.4"),
        // A self-loop is no edge.
        ("small, exclude => ['a', 'b', 'c', 'd', 'e', 'f']", "NULL"),
    ] {
        let got = rows(&ctx, &format!("SELECT * FROM reciprocity({args})")).await;
        assert_eq!(got, [want], "{args}");
    }
    // The census says it too, and igraph's other definition (`mode='ratio'`):
    // the share of the joined pairs that are joined both ways.
    let got = rows(
        &ctx,
        "SELECT 2 * mutual / (2 * mutual + asymmetric), mutual / (mutual + asymmetric) FROM \
         (SELECT 1.0::double * max(pairs) FILTER (WHERE dyad = 'mutual') AS mutual, \
          max(pairs) FILTER (WHERE dyad = 'asymmetric') AS asymmetric FROM dyad_census(net))",
    )
    .await;
    assert_eq!(got, ["0.5354227881162259 0.3655818100757913"]);
}

#[tokio::test]
async fn node_reciprocity_is_networkxs() {
    let (ctx, _) = session().await;
    // g has only a self-loop and h no row: no edge.
    assert_eq!(
        rows(&ctx, "SELECT * FROM node_reciprocity(small)").await,
        [
            "a 0.5",
            "b 0.6666666666666666",
            "c 0.6666666666666666",
            "d 0.5",
            "e 0.5",
            "f 0.0",
            "g NULL",
            "h NULL"
        ]
    );
    assert_eq!(
        rows(&ctx, &format!("SELECT * FROM node_reciprocity({NOT_C})")).await,
        [
            "a 0.6666666666666666",
            "b 1.0",
            "d 0.0",
            "e 0.0",
            "f 0.0",
            "g NULL",
            "h NULL"
        ]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*), round(sum(node_reciprocity), 9), \
             round(sum((id + 1) * node_reciprocity), 6) FROM node_reciprocity(net)"
        )
        .await,
        ["200 106.254439407 10645.600818"]
    );
    // Beside other functions, in one call.
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, back, t_cycles, t_feed_forward FROM algorithms(small, \
             back => node_reciprocity(), t => directed_triangles()) WHERE id = 'c'"
        )
        .await,
        ["c 0.6666666666666666 3 5"]
    );
}

#[tokio::test]
async fn dyad_census_is_igraphs() {
    let (ctx, _) = session().await;
    for (args, [mutual, asymmetric, null]) in [
        ("karate", [0, 78, 483]),
        ("small", [3, 5, 20]),
        ("net", [820, 1423, 17657]),
        ("oneway", [0, 1423, 18477]),
        (NOT_C, [1, 3, 17]),
        // One node, and none.
        (
            "small, exclude => ['a', 'b', 'c', 'd', 'e', 'f', 'g']",
            [0; 3],
        ),
        ("small, exclude => (SELECT id FROM letters)", [0; 3]),
    ] {
        assert_eq!(
            rows(&ctx, &format!("SELECT * FROM dyad_census({args})")).await,
            [
                format!("mutual {mutual}"),
                format!("asymmetric {asymmetric}"),
                format!("null {null}")
            ],
            "{args}"
        );
    }
}

#[tokio::test]
async fn triad_census_is_networkxs() {
    let (ctx, said) = session().await;
    for (args, want) in [
        (
            "karate",
            [3971, 1575, 0, 164, 186, 43, 0, 0, 45, 0, 0, 0, 0, 0, 0, 0],
        ),
        ("small", [21, 16, 9, 0, 1, 1, 3, 2, 0, 0, 0, 0, 0, 2, 1, 0]),
        (NOT_C, [18, 10, 4, 0, 1, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        (
            "net",
            [
                916577, 222741, 128533, 4043, 4502, 9005, 10273, 10295, 305, 131, 5689, 184, 201,
                417, 433, 71,
            ],
        ),
        (
            "oneway",
            [
                1050870, 243742, 0, 4227, 4703, 9422, 0, 0, 305, 131, 0, 0, 0, 0, 0, 0,
            ],
        ),
        // Two nodes make no triple.
        ("small, exclude => ['c', 'd', 'e', 'f', 'g', 'h']", [0; 16]),
    ] {
        assert_triads(&ctx, args, want).await;
    }
    // Only the columns asked for, and no notice: every count fits.
    assert_eq!(
        rows(&ctx, "SELECT sum(triads) FROM triad_census(net)").await,
        ["1313400"]
    );
    let said = said.lock().unwrap();
    assert!(!said.iter().any(|n| n.contains("triad")), "{said:?}");
}

/// The empty triads of 4 million nodes are more than an `Int64` holds.
#[tokio::test]
async fn a_count_past_int64_is_null_with_a_notice() {
    let (ctx, said) = session().await;
    let nodes = "CREATE TABLE many AS SELECT value AS id FROM range(0, 4000000)";
    ctx.sql(nodes).await.unwrap().collect().await.unwrap();
    make_graph(&ctx, "sparse", "rows", "many").await;
    let got = rows(&ctx, "SELECT * FROM triad_census(sparse) LIMIT 3").await;
    // C(n, 3) less the rest; and by n for a pair of nodes with an edge, less
    // the triads of the 200 nodes that have others.
    let pairs = 3_999_800u64;
    assert_eq!(
        got,
        [
            "003 NULL".to_string(),
            format!("012 {}", 1423 * pairs + 222741),
            format!("102 {}", 820 * pairs + 128533)
        ]
    );
    let n = 4_000_000u128;
    let some = 1423 * u128::from(pairs) + 820 * u128::from(pairs) + 1_313_400 - 916_577;
    let empty = n * (n - 1) * (n - 2) / 6 - some;
    let said = said.lock().unwrap();
    let want = format!(
        "triad_census() found {empty} triads of type 003, more than an Int64 holds, so their \
         count is NULL"
    );
    assert!(said.contains(&want), "{want}: {said:?}");
}

#[tokio::test]
async fn directed_triangles_are_a_scan_of_every_triple() {
    let (ctx, _) = session().await;
    assert_eq!(
        rows(&ctx, "SELECT * FROM directed_triangles(small)").await,
        ["a 2 2", "b 1 1", "c 3 5", "d 2 4", "e 1 3", "f 0 0", "g 0 0", "h 0 0"]
    );
    // Without c, no triangle is left.
    assert_eq!(
        rows(&ctx, &format!("SELECT * FROM directed_triangles({NOT_C})")).await,
        ["a 0 0", "b 0 0", "d 0 0", "e 0 0", "f 0 0", "g 0 0", "h 0 0"]
    );
    let members = "SELECT id, feed_forward FROM directed_triangles(karate) \
                   WHERE feed_forward > 9 ORDER BY id";
    assert_eq!(
        rows(&ctx, members).await,
        ["0 18", "1 12", "2 11", "3 10", "32 13", "33 15"]
    );
    for (graph, want) in [
        ("karate", "0 135 0 18 0 2026"),
        ("net", "3369 9651 34 111 341678 976400"),
        ("oneway", "393 915 7 16 39748 92222"),
    ] {
        let sql = format!(
            "SELECT sum(cycles), sum(feed_forward), max(cycles), max(feed_forward), \
             sum((id + 1) * cycles::bigint), sum((id + 1) * feed_forward::bigint) \
             FROM directed_triangles({graph})"
        );
        assert_eq!(rows(&ctx, &sql).await, [want], "{graph}");
    }
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM directed_triangles(net) WHERE id IN (0, 1, 2, 199)"
        )
        .await,
        ["0 13 35", "1 10 31", "2 22 63", "199 16 44"]
    );
}

/// The triangles in the graph are those of the triad census: on a graph with
/// no edge both ways the 3-cycles are its 030C and the feed-forward ones its
/// 030T, and in general each type holds as many as its mutual pairs allow.
#[tokio::test]
async fn directed_triangles_agree_with_the_triad_census() {
    let (ctx, _) = session().await;
    let sums = |graph: &str| {
        format!("SELECT sum(cycles::bigint) / 3, sum(feed_forward::bigint) / 3 FROM directed_triangles({graph})")
    };
    for graph in ["karate", "oneway"] {
        let census = format!(
            "SELECT sum(triads) FILTER (WHERE triad = '030C'), \
             sum(triads) FILTER (WHERE triad = '030T') FROM triad_census({graph})"
        );
        assert_eq!(rows(&ctx, &sums(graph)).await, rows(&ctx, &census).await);
    }
    for graph in ["karate", "small", "net", "oneway"] {
        let census = format!(
            "SELECT sum(triads * c), sum(triads * f) FROM triad_census({graph}) JOIN (VALUES \
             ('030T', 0, 1), ('030C', 1, 0), ('120D', 0, 2), ('120U', 0, 2), ('120C', 1, 1), \
             ('210', 1, 3), ('300', 2, 6)) AS t(triad, c, f) USING (triad)"
        );
        assert_eq!(rows(&ctx, &sums(graph)).await, rows(&ctx, &census).await);
    }
}

/// One run per value of an edge column, as the graph of its rows alone.
#[tokio::test]
async fn one_run_per_partition() {
    let (ctx, _) = session().await;
    for half in 0..2 {
        ctx.sql(&format!(
            "CREATE TABLE half{half} AS SELECT src, dst FROM rows WHERE half = {half}"
        ))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
        make_graph(&ctx, &format!("g{half}"), &format!("half{half}"), "people").await;
        for (columns, call) in [
            ("reciprocity", "reciprocity"),
            ("id, node_reciprocity", "node_reciprocity"),
            ("id, cycles, feed_forward", "directed_triangles"),
        ] {
            let all = format!(
                "SELECT {columns} FROM {call}(net, partition => half) WHERE half = {half} \
                 ORDER BY 1"
            );
            let alone = format!("SELECT {columns} FROM {call}(g{half}) ORDER BY 1");
            assert_eq!(rows(&ctx, &all).await, rows(&ctx, &alone).await, "{call}");
        }
    }
}

#[tokio::test]
async fn errors_say_what_to_write() {
    let (ctx, _) = session().await;
    for (sql, want) in [
        (
            "SELECT * FROM triad_census(small, direction => 'both')",
            "triad_census() has no parameter 'direction'",
        ),
        (
            "SELECT * FROM reciprocity(small, direction => 'both')",
            "reciprocity() has no parameter 'direction'. Its parameters are: exclude, exclude_edges, \
             partition",
        ),
        (
            "SELECT * FROM dyad_census(small, exclude => ['z'])",
            "'z' is not a node of graph 'small'",
        ),
    ] {
        let got = error(&ctx, sql).await;
        assert!(got.contains(want), "{sql}: {got}");
    }
}
