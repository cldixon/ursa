//! The graph generators (`erdos_renyi`, `barabasi_albert`, `watts_strogatz`,
//! `rmat`, `stochastic_block_model`) and the null model `rewire` in SQL
//! (URSA-194).
//!
//! No other library makes the same draws, so nothing here is compared with one
//! edge for edge. What a model fixes is checked exactly (edge counts, degrees,
//! simplicity, the block structure), and what it leaves to chance against its
//! expectation, within five standard deviations. The models are NetworkX
//! 3.7's `fast_gnp_random_graph`, `gnm_random_graph`, `barabasi_albert_graph`,
//! `watts_strogatz_graph` and `stochastic_block_model`, and the default number
//! of swaps python-igraph 1.0.0's `Graph.rewire`. The triangles of rewired
//! graphs are python-igraph's.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use datafusion::arrow::array::{AsArray, RecordBatch};
use datafusion::arrow::datatypes::Int64Type;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, new_session_with_config, user_message};

type Edges = Vec<(i64, i64)>;

async fn batches(ctx: &SessionContext, sql: &str) -> Vec<RecordBatch> {
    match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)))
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

/// The rows of `call`, in the order they come.
async fn edges(ctx: &SessionContext, call: &str) -> Edges {
    let mut out = Vec::new();
    for b in batches(ctx, &format!("SELECT src, dst FROM {call}")).await {
        let (s, d) = (b.column(0), b.column(1));
        let (s, d) = (s.as_primitive::<Int64Type>(), d.as_primitive::<Int64Type>());
        out.extend(s.values().iter().copied().zip(d.values().iter().copied()));
    }
    out
}

/// The one number `sql` returns.
async fn number(ctx: &SessionContext, sql: &str) -> f64 {
    let batches = batches(
        ctx,
        &format!("SELECT CAST(x AS DOUBLE) AS x FROM ({sql}) t(x)"),
    )
    .await;
    let row = batches.iter().find(|b| b.num_rows() > 0).expect("a row");
    row.column(0)
        .as_primitive::<datafusion::arrow::datatypes::Float64Type>()
        .value(0)
}

/// `graph` over the rows of `call`, its nodes `0..n`.
async fn define(ctx: &SessionContext, graph: &str, call: &str, n: usize) {
    for sql in [
        format!("CREATE TABLE {graph}_e AS SELECT * FROM {call}"),
        format!("CREATE TABLE {graph}_v AS SELECT value AS id FROM range(0, {n})"),
    ] {
        batches(ctx, &sql).await;
    }
    let def = GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(format!("{graph}_e")), "src", "dst"),
        vertices: Some(VertexTable::new(
            TableReference::bare(format!("{graph}_v")),
            "id",
        )),
    };
    create_graph(ctx, def, false, false).await.unwrap();
}

async fn karate(ctx: &SessionContext) {
    let ties = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    define(ctx, "karate", &format!("'{}'", ties.display()), 34).await;
}

/// No self-loop, no edge twice (either way round, unless `directed`), and
/// every id in `0..n`.
fn assert_simple(edges: &Edges, n: i64, directed: bool) {
    let mut seen = HashSet::new();
    for &(s, d) in edges {
        assert!((0..n).contains(&s) && (0..n).contains(&d), "{s} {d}");
        assert_ne!(s, d);
        let key = if directed {
            (s, d)
        } else {
            (s.min(d), s.max(d))
        };
        assert!(seen.insert(key), "{s} {d} twice");
    }
}

/// `got` is within five standard deviations of a binomial's mean.
fn assert_binomial(got: usize, trials: f64, p: f64) {
    let (mean, sigma) = (trials * p, (trials * p * (1.0 - p)).sqrt());
    assert!(
        (got as f64 - mean).abs() <= 5.0 * sigma,
        "{got}, expected {mean} +- {sigma}"
    );
}

fn degrees(edges: &Edges) -> BTreeMap<i64, usize> {
    let mut out = BTreeMap::new();
    for &(s, d) in edges {
        *out.entry(s).or_default() += 1;
        *out.entry(d).or_default() += 1;
    }
    out
}

#[tokio::test]
async fn erdos_renyi_with_m_has_m_edges() {
    let ctx = new_session();
    // Few of the pairs, more than half of them, all and none.
    for (n, m, directed) in [
        (1000, 5000, false),
        (1000, 5000, true),
        (300, 40_000, false),
        (300, 80_000, true),
        (100, 4950, false),
        (100, 9900, true),
        (100, 0, false),
        (0, 0, false),
        (1, 0, true),
    ] {
        let call = format!("erdos_renyi(n => {n}, m => {m}, directed => {directed}, seed => 3)");
        let e = edges(&ctx, &call).await;
        assert_eq!(e.len(), m, "{call}");
        assert_simple(&e, n, directed);
        if directed && m == 5000 {
            assert!(e.iter().any(|(s, d)| s > d));
        } else if !directed {
            assert!(e.iter().all(|(s, d)| s < d), "{call}");
        }
    }
}

#[tokio::test]
async fn erdos_renyi_with_p_has_a_binomial_number_of_edges() {
    let ctx = new_session();
    for (n, p, directed) in [
        (2000, 0.01, false),
        (2000, 0.01, true),
        (500, 0.7, false),
        (30_000, 0.001, false),
        (100_000, 0.00001, true),
    ] {
        let call = format!("erdos_renyi(n => {n}, p => {p}, directed => {directed}, seed => 5)");
        let e = edges(&ctx, &call).await;
        assert_simple(&e, n, directed);
        let pairs = n as f64 * (n - 1) as f64 / if directed { 1.0 } else { 2.0 };
        assert_binomial(e.len(), pairs, p);
        // The low half of the ids has a quarter of the pairs.
        let low = e.iter().filter(|(s, d)| s.max(d) < &(n / 2)).count();
        let half = (n / 2) as f64;
        let low_pairs = half * (half - 1.0) / if directed { 1.0 } else { 2.0 };
        assert_binomial(low, low_pairs, p);
    }
    assert_eq!(edges(&ctx, "erdos_renyi(n => 50, p => 0)").await, []);
    let all = edges(&ctx, "erdos_renyi(n => 50, p => 1)").await;
    assert_eq!(all.len(), 1225);
    assert_simple(&all, 50, false);
}

#[tokio::test]
async fn barabasi_albert_grows_by_preferential_attachment() {
    let ctx = new_session();
    let mut largest = Vec::new();
    for n in [1000i64, 10_000, 100_000] {
        let e = edges(
            &ctx,
            &format!("barabasi_albert(n => {n}, m => 3, seed => 1)"),
        )
        .await;
        assert_eq!(e.len() as i64, 3 * (n - 3));
        assert_simple(&e, n, false);
        // The star, then three edges from each node to earlier ones.
        assert_eq!(e[..3], [(0, 1), (0, 2), (0, 3)]);
        for (i, (s, d)) in e[3..].iter().enumerate() {
            assert_eq!(*s, 4 + i as i64 / 3);
            assert!(d < s);
        }
        largest.push(*degrees(&e).values().max().unwrap() as f64);
    }
    // The largest degree grows as the square root of n, by about 3.2 each
    // time; attached at random it would grow by a constant.
    assert!(largest[1] > 1.8 * largest[0], "{largest:?}");
    assert!(largest[2] > 1.8 * largest[1], "{largest:?}");

    define(
        &ctx,
        "ba",
        "barabasi_albert(n => 1000, m => 1, seed => 4)",
        1000,
    )
    .await;
    let parts = "SELECT count(DISTINCT connected_components) FROM connected_components(ba)";
    assert_eq!(number(&ctx, parts).await, 1.0);
    // The largest m there is: the star alone.
    let star = edges(&ctx, "barabasi_albert(n => 5, m => 4)").await;
    assert_eq!(star, [(0, 1), (0, 2), (0, 3), (0, 4)]);
}

#[tokio::test]
async fn watts_strogatz_is_a_ring_with_edges_moved() {
    let ctx = new_session();
    // The ring: clustering 3 (k - 2) / (4 (k - 1)) exactly, at every node.
    for (i, k) in [4usize, 6, 10].into_iter().enumerate() {
        let call = format!("watts_strogatz(n => 200, k => {k}, p => 0)");
        let e = edges(&ctx, &call).await;
        assert_eq!(e.len(), 200 * k / 2);
        assert!(degrees(&e).values().all(|d| *d == k));
        define(&ctx, &format!("ring{i}"), &call, 200).await;
        let want = 3.0 * (k as f64 - 2.0) / (4.0 * (k as f64 - 1.0));
        for of in ["min", "max"] {
            let sql =
                format!("SELECT {of}(clustering_coefficient) FROM clustering_coefficient(ring{i})");
            assert!((number(&ctx, &sql).await - want).abs() < 1e-12, "{sql}");
        }
    }
    // Moved, the number of edges stays, and about p of them leave the ring (a
    // few of them for a place on it).
    let on_ring = |&&(s, d): &&(i64, i64)| (1..=3).contains(&(d - s).rem_euclid(5000));
    for p in [0.1, 0.5, 1.0] {
        let e = edges(
            &ctx,
            &format!("watts_strogatz(n => 5000, k => 6, p => {p}, seed => 2)"),
        )
        .await;
        assert_eq!(e.len(), 15_000);
        assert_simple(&e, 5000, false);
        // Each node keeps the near end of its three edges.
        assert!(e.iter().enumerate().all(|(i, (s, _))| *s == i as i64 / 3));
        let moved = e.len() - e.iter().filter(on_ring).count();
        assert_binomial(moved, 15_000.0, p * (1.0 - 6.0 / 5000.0));
    }
    // A small world: a few long edges shorten the paths and leave the
    // clustering.
    define(
        &ctx,
        "small",
        "watts_strogatz(n => 1000, k => 10, p => 0.02, seed => 1)",
        1000,
    )
    .await;
    define(
        &ctx,
        "lattice",
        "watts_strogatz(n => 1000, k => 10, p => 0)",
        1000,
    )
    .await;
    let path = |g: &str| {
        format!(
            "SELECT avg_path_length FROM avg_path_length({g}, direction => 'both', sample => 1.0)"
        )
    };
    let clustering = |g: &str| format!("SELECT transitivity FROM transitivity({g})");
    assert!(number(&ctx, &path("small")).await < 0.25 * number(&ctx, &path("lattice")).await);
    assert!(
        number(&ctx, &clustering("small")).await > 0.8 * number(&ctx, &clustering("lattice")).await
    );

    // k odd is k - 1, k = n the complete graph, and k below 2 no edge.
    let odd = edges(&ctx, "watts_strogatz(n => 50, k => 5, p => 0.3, seed => 1)").await;
    let even = edges(&ctx, "watts_strogatz(n => 50, k => 4, p => 0.3, seed => 1)").await;
    assert_eq!(odd, even);
    let complete = edges(&ctx, "watts_strogatz(n => 6, k => 6, p => 0.5)").await;
    assert_eq!(complete.len(), 15);
    assert_simple(&complete, 6, false);
    // Every node is joined to every other: no edge has anywhere to go.
    let full = edges(&ctx, "watts_strogatz(n => 5, k => 4, p => 1)").await;
    assert_eq!(full.len(), 10);
    assert_simple(&full, 5, false);
    assert_eq!(
        edges(&ctx, "watts_strogatz(n => 9, k => 1, p => 1)").await,
        []
    );
}

#[tokio::test]
async fn rmat_has_every_edge_drawn() {
    let ctx = new_session();
    let e = edges(&ctx, "rmat(scale => 12, seed => 7)").await;
    assert_eq!(e.len(), 16 << 12);
    assert!(e.iter().all(|(s, d)| s.max(d) < &4096 && s.min(d) >= &0));
    // Each bit of an edge is a draw of its own: the top one, and the lowest.
    for bit in [11, 0] {
        let quadrant = |a: i64, b: i64| {
            let q = |(s, d): &&(i64, i64)| (s >> bit & 1, d >> bit & 1) == (a, b);
            e.iter().filter(q).count()
        };
        for ((a, b), p) in [
            ((0, 0), 0.57),
            ((0, 1), 0.19),
            ((1, 0), 0.19),
            ((1, 1), 0.05),
        ] {
            assert_binomial(quadrant(a, b), 65_536.0, p);
        }
    }
    // As Graph500's, it repeats edges and joins nodes to themselves.
    assert!(e.iter().any(|(s, d)| s == d));
    assert!(e.iter().collect::<HashSet<_>>().len() < e.len());

    let even = "rmat(scale => 3, edge_factor => 1000, a => 0.25, b => 0.25, c => 0.25, seed => 1)";
    let e = edges(&ctx, even).await;
    assert_eq!(e.len(), 8000);
    for s in 0..8 {
        assert_binomial(e.iter().filter(|e| e.0 == s).count(), 8000.0, 0.125);
    }
}

#[tokio::test]
async fn stochastic_block_model_joins_blocks_as_asked() {
    let ctx = new_session();
    let e = edges(
        &ctx,
        "stochastic_block_model(sizes => [300, 500, 200], p_in => 0.1, p_out => 0.01, seed => 1)",
    )
    .await;
    assert_simple(&e, 1000, false);
    assert!(e.iter().all(|(s, d)| s < d));
    let block = |v: i64| usize::from(v >= 300) + usize::from(v >= 800);
    let mut count = [[0usize; 3]; 3];
    for &(s, d) in &e {
        count[block(s)][block(d)] += 1;
    }
    for (b, size) in [300.0, 500.0, 200.0].into_iter().enumerate() {
        assert_binomial(count[b][b], size * (size - 1.0) / 2.0, 0.1);
    }
    for (a, b, pairs) in [(0, 1, 150_000.0), (0, 2, 60_000.0), (1, 2, 100_000.0)] {
        assert_binomial(count[a][b], pairs, 0.01);
    }
    // Certain and impossible edges: a clique for each block, an empty block
    // and one of a single node included; and the reverse.
    let sizes = "sizes => [3, 0, 1, 2]";
    let mut cliques = edges(
        &ctx,
        &format!("stochastic_block_model({sizes}, p_in => 1, p_out => 0)"),
    )
    .await;
    cliques.sort_unstable();
    assert_eq!(cliques, [(0, 1), (0, 2), (1, 2), (4, 5)]);
    let across = edges(
        &ctx,
        &format!("stochastic_block_model({sizes}, p_in => 0, p_out => 1)"),
    )
    .await;
    assert_eq!(across.len(), 15 - 4);
    assert_simple(&across, 6, false);
    // Louvain finds the planted blocks.
    define(
        &ctx,
        "planted",
        "stochastic_block_model(sizes => [100, 100, 100], p_in => 0.3, p_out => 0.01, seed => 2)",
        300,
    )
    .await;
    let found = "SELECT count(DISTINCT id / 100 * 1000 + louvain) * 10 + count(DISTINCT louvain) \
                 FROM louvain(planted, seed => 1)";
    assert_eq!(number(&ctx, found).await, 33.0);
}

const CALLS: [&str; 6] = [
    "erdos_renyi(n => 3000, p => 0.05",
    "erdos_renyi(n => 3000, m => 200000",
    "barabasi_albert(n => 50000, m => 4",
    "watts_strogatz(n => 50000, k => 8, p => 0.2",
    "rmat(scale => 14",
    "stochastic_block_model(sizes => [1000, 2000], p_in => 0.08, p_out => 0.01",
];

/// One seed gives the same rows in the same order, whatever the session's
/// partitions and batches; another seed, or none, gives others. The thread
/// count is varied in `ursa-core`'s `algo::generate` and `ursa-cli`'s
/// `cli.rs`.
#[tokio::test]
async fn a_seed_gives_the_same_rows() {
    let ctx = new_session();
    let config = datafusion::prelude::SessionConfig::new()
        .with_target_partitions(1)
        .with_batch_size(1000);
    let other = new_session_with_config(config);
    for call in CALLS {
        let one = edges(&ctx, &format!("{call}, seed => 1)")).await;
        assert!(one.len() > 100_000, "{call}: several blocks");
        assert_eq!(one, edges(&other, &format!("{call}, seed => 1)")).await);
        assert_ne!(one, edges(&ctx, &format!("{call}, seed => 2)")).await);
        let (a, b) = (format!("{call})"), format!("{call}, seed => NULL)"));
        assert_ne!(edges(&ctx, &a).await, edges(&ctx, &b).await, "{call}");
    }
}

/// A call without a seed draws one when it is planned: `EXPLAIN` shows it, and
/// a view is one graph however often it is read.
#[tokio::test]
async fn a_drawn_seed_is_part_of_the_plan() {
    let ctx = new_session();
    karate(&ctx).await;
    batches(
        &ctx,
        "CREATE VIEW v AS SELECT * FROM erdos_renyi(n => 99, m => 300)",
    )
    .await;
    batches(&ctx, "CREATE VIEW w AS SELECT * FROM rewire(karate)").await;
    for view in ["v", "w"] {
        assert_eq!(edges(&ctx, view).await, edges(&ctx, view).await);
    }
    let def = GraphDef {
        name: "g".into(),
        edges: EdgeTable::new(TableReference::bare("v"), "src", "dst"),
        vertices: None,
    };
    create_graph(&ctx, def, false, false).await.unwrap();
    let same = "SELECT count(*) FROM degree(g, direction => 'both') a \
                JOIN (SELECT id, count(*) AS n FROM (SELECT src AS id FROM v UNION ALL \
                SELECT dst FROM v) GROUP BY id) b USING (id) WHERE a.degree = b.n";
    let nodes = degrees(&edges(&ctx, "v").await).len() as f64;
    assert_eq!(number(&ctx, same).await, nodes);

    for call in ["erdos_renyi(n => 99, m => 300)", "rewire(karate)"] {
        let plan = batches(&ctx, &format!("EXPLAIN SELECT * FROM {call}")).await;
        let text = datafusion::arrow::util::pretty::pretty_format_batches(&plan)
            .unwrap()
            .to_string();
        let seed = text.split("seed => ").nth(1).expect(&text);
        let digits = seed.chars().take_while(char::is_ascii_digit).count();
        assert!(digits > 0, "{text}");
    }
}

/// Rows are made as they are read, so the first few of a graph too large to
/// make are there at once.
#[tokio::test]
async fn a_limit_stops_early() {
    let ctx = new_session();
    for call in [
        "rmat(scale => 32, edge_factor => 1000000)",
        "erdos_renyi(n => 4294967295, p => 0.5, directed => true)",
        "stochastic_block_model(sizes => [2000000000, 2000000000], p_in => 0.1, p_out => 0.1)",
    ] {
        let sql = format!("SELECT * FROM {call} LIMIT 5");
        let rows: usize = batches(&ctx, &sql).await.iter().map(|b| b.num_rows()).sum();
        assert_eq!(rows, 5, "{call}");
    }
    // The models that must hold their edges count them against the limit.
    batches(&ctx, "SET datafusion.runtime.memory_limit = '1M'").await;
    for call in [
        "barabasi_albert(n => 1000000, m => 4)",
        "watts_strogatz(n => 1000000, k => 4, p => 0.1)",
        "erdos_renyi(n => 100000, m => 1000000)",
    ] {
        let e = error(&ctx, &format!("SELECT * FROM {call} LIMIT 5")).await;
        assert!(e.contains("Failed to allocate"), "{call}: {e}");
    }
}

/// Out-degrees and in-degrees.
fn directed_degrees(edges: &Edges) -> [BTreeMap<i64, usize>; 2] {
    let mut out = [BTreeMap::new(), BTreeMap::new()];
    for &(s, d) in edges {
        *out[0].entry(s).or_default() += 1;
        *out[1].entry(d).or_default() += 1;
    }
    out
}

#[tokio::test]
async fn rewire_keeps_every_degree() {
    let ctx = new_session();
    karate(&ctx).await;
    // Repeated rows, rows both ways and self-loops.
    define(
        &ctx,
        "messy",
        "rmat(scale => 8, edge_factor => 6, seed => 1)",
        256,
    )
    .await;
    for (graph, n) in [("karate", 34), ("messy", 256)] {
        let rows = edges(&ctx, &format!("{graph}_e")).await;
        let simple: HashSet<_> = rows.iter().copied().filter(|(s, d)| s != d).collect();
        let simple: Edges = simple.into_iter().collect();
        let pairs: HashSet<_> = simple.iter().map(|&(s, d)| (s.min(d), s.max(d))).collect();
        let pairs: Edges = pairs.into_iter().collect();
        for seed in 0..5 {
            let out = edges(&ctx, &format!("rewire({graph}, seed => {seed})")).await;
            assert_simple(&out, n, true);
            assert_eq!(directed_degrees(&out), directed_degrees(&simple));
            let both = format!("rewire({graph}, seed => {seed}, direction => 'both')");
            let both = edges(&ctx, &both).await;
            assert_simple(&both, n, false);
            assert_eq!(degrees(&both), degrees(&pairs));
            // Most of the edges are others.
            let kept = |got: &Edges, had: &Edges| {
                let had: HashSet<_> = had.iter().collect();
                got.iter().filter(|e| had.contains(e)).count()
            };
            assert!(kept(&out, &simple) < simple.len() * 3 / 5);
        }
        // No swaps, no change.
        let mut same = edges(&ctx, &format!("rewire({graph}, swaps => 0)")).await;
        let mut want = simple.clone();
        same.sort_unstable();
        want.sort_unstable();
        assert_eq!(same, want);
    }
    let call = |seed: u32| format!("rewire(messy, seed => {seed})");
    let one = edges(&ctx, &call(1)).await;
    assert_eq!(one, edges(&ctx, &call(1)).await);
    assert_ne!(one, edges(&ctx, &call(2)).await);
    // The default is ten swaps for each distinct edge.
    let swaps = format!("rewire(messy, seed => 1, swaps => {})", 10 * one.len());
    assert_eq!(one, edges(&ctx, &swaps).await);
}

#[tokio::test]
async fn rewire_reads_the_graph_it_is_given() {
    let ctx = new_session();
    karate(&ctx).await;
    // An excluded node is gone, with its edges.
    let left = edges(
        &ctx,
        "rewire(karate, exclude => [0, 33], direction => 'both')",
    )
    .await;
    assert_eq!(left.len(), 78 - 16 - 17);
    assert!(left
        .iter()
        .all(|(s, d)| ![0, 33].contains(s) && ![0, 33].contains(d)));
    // Strings, a graph of one edge and one of none.
    for sql in [
        "CREATE TABLE words AS SELECT 'n' || src AS src, 'n' || dst AS dst FROM karate_e",
        "CREATE TABLE lone AS SELECT 1 AS src, 2 AS dst",
        "CREATE TABLE none AS SELECT 1 AS src, 1 AS dst",
    ] {
        batches(&ctx, sql).await;
    }
    for table in ["words", "lone", "none"] {
        let def = GraphDef {
            name: format!("g_{table}"),
            edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
            vertices: None,
        };
        create_graph(&ctx, def, false, false).await.unwrap();
    }
    let strings = "SELECT count(*) FROM rewire(g_words) WHERE src LIKE 'n%' AND dst LIKE 'n%'";
    assert_eq!(number(&ctx, strings).await, 78.0);
    assert_eq!(edges(&ctx, "rewire(g_lone)").await, [(1, 2)]);
    assert_eq!(edges(&ctx, "rewire(g_none)").await, []);
}

/// The recipe of the docs: forty rewired copies in one table, and a statistic
/// of each with `partition =>`. The expected triangles of a copy are
/// python-igraph's: the mean and standard deviation over 3,000 graphs of
/// `Graph.rewire(10 * ecount)` (NetworkX's `double_edge_swap` agrees).
#[tokio::test]
async fn rewired_graphs_have_the_triangles_igraph_gives_them() {
    let ctx = new_session();
    for (name, real, mean, sigma) in [("karate", 45, 39.33, 4.53), ("lesmis", 467, 196.85, 12.08)] {
        let file = format!("../datasets/{name}_edges.csv");
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        let copies: Vec<String> = (1..=40)
            .map(|r| {
                format!("SELECT {r} AS r, * FROM rewire({name}, direction => 'both', seed => {r})")
            })
            .collect();
        for (graph, sql) in [
            (
                name.to_string(),
                format!("SELECT * FROM '{}'", file.display()),
            ),
            (format!("{name}_null"), copies.join(" UNION ALL ")),
        ] {
            batches(&ctx, &format!("CREATE TABLE {graph}_t AS {sql}")).await;
            let def = GraphDef {
                edges: EdgeTable::new(TableReference::bare(format!("{graph}_t")), "src", "dst"),
                name: graph,
                vertices: None,
            };
            create_graph(&ctx, def, false, false).await.unwrap();
        }
        let sql = format!("SELECT triangles FROM transitivity({name})");
        assert_eq!(number(&ctx, &sql).await, f64::from(real));
        let sql = format!("SELECT avg(triangles) FROM transitivity({name}_null, partition => r)");
        let got = number(&ctx, &sql).await;
        let error = sigma / 40f64.sqrt();
        assert!((got - mean).abs() < 5.0 * error, "{name}: {got}");
    }
}

/// The docs' small-world recipe, `nx.sigma` over rewired copies: a small world
/// is far above 1, and a random graph is near it.
#[tokio::test]
async fn small_world_sigma() {
    let ctx = new_session();
    let mut sigma = Vec::new();
    for (g, call) in [
        (
            "ws",
            "watts_strogatz(n => 1000, k => 10, p => 0.05, seed => 1)",
        ),
        ("er", "erdos_renyi(n => 1000, m => 5000, seed => 1)"),
    ] {
        define(&ctx, g, call, 1000).await;
        let copies = [1, 2, 3].map(|r| {
            format!("SELECT {r} AS copy, * FROM rewire({g}, direction => 'both', seed => {r})")
        });
        let rows = copies.join(" UNION ALL ");
        batches(&ctx, &format!("CREATE TABLE {g}_t AS {rows}")).await;
        let def = GraphDef {
            name: format!("{g}_null"),
            edges: EdgeTable::new(TableReference::bare(format!("{g}_t")), "src", "dst"),
            vertices: None,
        };
        create_graph(&ctx, def, false, false).await.unwrap();
        let sql = format!(
            "SELECT (c.real / c.random) / (l.real / l.random) \
             FROM (SELECT (SELECT transitivity FROM transitivity({g})) AS real, \
                          avg(transitivity) AS random \
                   FROM transitivity({g}_null, partition => copy)) c, \
                  (SELECT (SELECT avg_path_length \
                           FROM avg_path_length({g}, direction => 'both')) AS real, \
                          avg(avg_path_length) AS random \
                   FROM avg_path_length({g}_null, direction => 'both', partition => copy)) l"
        );
        sigma.push(number(&ctx, &sql).await);
    }
    assert!(sigma[0] > 20.0, "{sigma:?}");
    assert!((sigma[1] - 1.0).abs() < 0.3, "{sigma:?}");
}

#[tokio::test]
async fn errors_say_what_to_write() {
    let ctx = new_session();
    karate(&ctx).await;
    for (call, want) in [
        (
            "erdos_renyi(n => 10)",
            "erdos_renyi() needs one of p, the probability of each edge, and m, the number of \
             edges: erdos_renyi(n => 1000, p => 0.01) or erdos_renyi(n => 1000, m => 5000)",
        ),
        (
            "erdos_renyi(n => 10, p => 0.1, m => 3)",
            "erdos_renyi() takes only one of p, the probability of each edge, and m, the number \
             of edges: erdos_renyi(n => 1000, p => 0.01) or erdos_renyi(n => 1000, m => 5000)",
        ),
        (
            "erdos_renyi(n => 10, m => 46)",
            "erdos_renyi(m =>) must be at most 45, the pairs of 10 nodes; got 46",
        ),
        (
            "erdos_renyi(n => 10, p => 1.5)",
            "erdos_renyi(p =>) must be between 0 and 1; got 1.5",
        ),
        (
            "erdos_renyi(100, 0.1)",
            "erdos_renyi() takes no graph, and its parameters by name, as name => value; got \
             100. Write erdos_renyi(n => <integer>, p => NULL, m => NULL, directed => false, \
             seed => NULL)",
        ),
        (
            "erdos_renyi(m => 3)",
            "erdos_renyi() needs 'n': erdos_renyi(n => <integer>, p => NULL, m => NULL, \
             directed => false, seed => NULL)",
        ),
        (
            "erdos_renyi(n => 10, p => 0.1, sead => 1)",
            "erdos_renyi() has no parameter 'sead'; did you mean 'seed'? Its parameters are: n, \
             p, m, directed, seed",
        ),
        (
            "erdos_renyi(n => 10, n => 11, p => 0.1)",
            "erdos_renyi() was given 'n' more than once",
        ),
        (
            "erdos_renyi(n => 5 + 5, p => 0.1)",
            "erdos_renyi(n =>) must be a literal (a number, a boolean or NULL); got 5 + 5",
        ),
        (
            "barabasi_albert(n => 5, m => 5)",
            "barabasi_albert(m =>) must be below n, as each new node joins m earlier ones; got \
             m => 5, n => 5",
        ),
        (
            "barabasi_albert(n => 5, m => 0)",
            "barabasi_albert(m =>) must be at least 1; got 0",
        ),
        (
            "watts_strogatz(n => 5, k => 6, p => 0.1)",
            "watts_strogatz(k =>) must be at most n; got k => 6, n => 5",
        ),
        (
            "rmat(scale => 33)",
            "rmat(scale =>) must be between 1 and 32; got 33",
        ),
        (
            "rmat(scale => 3, a => 0.9)",
            "rmat(): a, b and c are probabilities of one choice, so they add up to at most 1; \
             got 1.28",
        ),
        (
            "stochastic_block_model(sizes => 5, p_in => 1, p_out => 0)",
            "stochastic_block_model(sizes =>) must be a list of non-negative integers below \
             2^32, such as [100, 50]; got 5",
        ),
        (
            "stochastic_block_model(p_in => 1, p_out => 0)",
            "stochastic_block_model() needs 'sizes': stochastic_block_model(sizes => \
             [<integer>, ...], p_in => <number>, p_out => <number>, seed => NULL)",
        ),
        (
            "stochastic_block_model(sizes => [4000000000, 4000000000], p_in => 1, p_out => 0)",
            "stochastic_block_model(sizes =>) must add up to less than 2^32 nodes; got \
             8000000000",
        ),
        (
            "rewire(karate, direction => 'in')",
            "rewire(direction => 'in') is not supported; use one of 'out', 'both'",
        ),
        (
            "rewire(karate, swaps => -1)",
            "rewire(swaps =>) must be a non-negative integer below 2^32, or NULL; got -1",
        ),
    ] {
        assert_eq!(error(&ctx, &format!("SELECT * FROM {call}")).await, want);
    }
    // DuckDB's spelling of a named argument, and LATERAL, are calls too.
    let e = edges(&ctx, "erdos_renyi(n = 10, m := 45)").await;
    assert_eq!(e.len(), 45);
    let lateral = "SELECT count(*) FROM range(0, 3) r, LATERAL erdos_renyi(n => 10, m => 7) g";
    assert_eq!(number(&ctx, lateral).await, 21.0);
}

#[tokio::test]
async fn ursa_functions_lists_the_generators() {
    let ctx = new_session();
    let sql = "SELECT string_agg(name, ' ') FROM ursa_functions() WHERE family = 'generator'";
    let b = batches(&ctx, sql).await;
    assert_eq!(
        datafusion::arrow::util::display::array_value_to_string(b[0].column(0), 0).unwrap(),
        "erdos_renyi barabasi_albert watts_strogatz rmat stochastic_block_model"
    );
    let named = "SELECT count(*) FROM ursa_functions() \
                 WHERE (family = 'generator' OR name = 'rewire') AND networkx LIKE 'nx.%'";
    assert_eq!(number(&ctx, named).await, 5.0);
}
