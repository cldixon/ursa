//! Round 16, centrality (URSA-226, part of URSA-232), in SQL: sampled
//! `harmonic`, `sample_size`, the `start` of a `random_walk`,
//! `personalized_pagerank(per_seed => true)`, `tol => 0`, and the notice of a
//! call that was given no seed.
//!
//! The expected scores are NetworkX 3.7's, over the karate club's bundled
//! CSV: `G = nx.DiGraph(rows)`, `U = nx.Graph(G)`. Each literal says which
//! call gave it. What has no reference is held to what it stands for: a call
//! per seed, the same count as a fraction, the walk's own first row. That a
//! sampled score is the sum over the drawn nodes, by a search from each node,
//! is tested beside the kernel (`ursa-core`'s `algo::sampled_harmonic`).

use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, table: &str, sql: &str) {
    ctx.sql(&format!("CREATE VIEW {table} AS {sql}"))
        .await
        .unwrap();
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: None,
    });
}

type Said = Arc<Mutex<Vec<String>>>;

/// `karate`, `lesmis` (string ids and a weight) and `paid`, whose edges have
/// times; and the notices said.
async fn session() -> (SessionContext, Said) {
    let ctx = new_session();
    for (graph, file) in [
        ("karate", "karate_edges.csv"),
        ("lesmis", "lesmis_edges.csv"),
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(file);
        let rows = format!("SELECT * FROM '{}'", path.display());
        define(&ctx, graph, &format!("{graph}_rows"), &rows).await;
    }
    let paid = "SELECT * FROM (VALUES (1, 2, 10), (2, 3, 20)) AS t(src, dst, at)";
    define(&ctx, "paid", "paid_rows", paid).await;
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

async fn try_rows(ctx: &SessionContext, sql: &str) -> Result<Vec<Vec<String>>, String> {
    let frame = ctx.sql(sql).await.map_err(|e| user_message(&e))?;
    let batches = frame.collect().await.map_err(|e| user_message(&e))?;
    let options = FormatOptions::default().with_null("NULL");
    let mut out = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c, &options).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            out.push(columns.iter().map(|c| c.value(i).to_string()).collect());
        }
    }
    Ok(out)
}

/// Each row's values, a float as text that gives every bit of it.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<Vec<String>> {
    let rows = try_rows(ctx, sql).await;
    rows.unwrap_or_else(|e| panic!("{sql}: {e}"))
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    try_rows(ctx, sql).await.expect_err(sql)
}

/// The column names of `sql`.
async fn names(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let frame = ctx.sql(sql).await.unwrap();
    let fields = frame.schema().fields().iter();
    fields.map(|f| f.name().clone()).collect()
}

/// The last column of `sql`, as numbers.
async fn scores(ctx: &SessionContext, sql: &str) -> Vec<f64> {
    let rows = rows(ctx, sql).await;
    rows.iter()
        .map(|r| r.last().unwrap().parse().unwrap())
        .collect()
}

/// `nx.harmonic_centrality` of nodes 0 to 33: over `G.reverse()` ('out'), `G`
/// ('in') and `U` ('both').
const HARMONIC: [(&str, [f64; 34]); 3] = [
    (
        "out",
        [
            19.5,
            11.833333333333334,
            10.0,
            3.5,
            2.5,
            3.0,
            1.0,
            0.0,
            3.0,
            1.0,
            0.0,
            0.0,
            0.0,
            1.0,
            2.0,
            2.0,
            0.0,
            0.0,
            2.0,
            1.0,
            2.0,
            0.0,
            2.0,
            5.5,
            4.0,
            2.0,
            2.5,
            1.0,
            2.5,
            2.0,
            2.0,
            2.0,
            1.0,
            0.0,
        ],
    ),
    (
        "in",
        [
            0.0,
            1.0,
            2.0,
            3.0,
            1.0,
            1.0,
            3.0,
            4.0,
            2.5,
            2.0,
            3.0,
            1.0,
            3.0,
            4.0,
            0.0,
            0.0,
            3.0,
            2.0,
            0.0,
            2.0,
            0.0,
            2.0,
            0.0,
            0.0,
            0.0,
            2.0,
            0.0,
            4.0,
            2.0,
            2.0,
            3.0,
            5.333333333333333,
            14.0,
            20.0,
        ],
    ),
    (
        "both",
        [
            23.16666666666666,
            19.16666666666667,
            21.0,
            17.66666666666667,
            14.66666666666667,
            15.16666666666667,
            15.16666666666667,
            16.41666666666667,
            18.5,
            15.583333333333334,
            14.66666666666667,
            13.500000000000004,
            14.000000000000004,
            18.5,
            14.200000000000003,
            14.200000000000003,
            11.099999999999996,
            14.16666666666667,
            14.200000000000003,
            17.5,
            14.200000000000003,
            14.16666666666667,
            14.200000000000003,
            16.033333333333335,
            13.916666666666666,
            13.916666666666664,
            13.950000000000001,
            16.916666666666664,
            16.416666666666664,
            15.366666666666669,
            16.916666666666668,
            19.333333333333336,
            20.916666666666668,
            23.25,
        ],
    ),
];

/// The mean of the estimates over 400 seeds is NetworkX's exact score, within
/// 5 standard errors of the mean, at every node and in every direction. A
/// search along the wrong way, or another scale, fails this.
#[tokio::test]
async fn sampled_harmonic_is_unbiased() {
    let (ctx, _) = session().await;
    let runs = 400;
    for (direction, want) in HARMONIC {
        let call = |args: &str| {
            format!("SELECT * FROM harmonic(karate, direction => '{direction}'{args}) ORDER BY id")
        };
        for (got, want) in scores(&ctx, &call("")).await.iter().zip(want) {
            assert!((got - want).abs() < 1e-12, "{direction}: {got} {want}");
        }
        let (mut sum, mut squares) = ([0.0; 34], [0.0; 34]);
        for seed in 0..runs {
            let got = scores(&ctx, &call(&format!(", sample_size => 12, seed => {seed}"))).await;
            assert_eq!(got.len(), 34);
            for (v, x) in got.iter().enumerate() {
                sum[v] += x;
                squares[v] += x * x;
            }
        }
        for (v, want) in want.iter().enumerate() {
            let mean = sum[v] / f64::from(runs);
            let variance = (squares[v] / f64::from(runs) - mean * mean).max(0.0);
            let error = (variance / f64::from(runs)).sqrt();
            assert!(
                (mean - want).abs() <= 5.0 * error + 1e-9,
                "{direction} {v}: {mean}, not {want}, give or take {error}"
            );
        }
    }
}

/// A sample of every node is the exact score to the bit, without a notice;
/// a smaller one states its error, which holds.
#[tokio::test]
async fn sampled_harmonic_states_its_error() {
    let (ctx, said) = session().await;
    for args in [
        "",
        ", weight => weight",
        ", direction => 'in'",
        ", direction => 'both'",
    ] {
        let sql = |more: &str| format!("SELECT * FROM harmonic(lesmis{args}{more}) ORDER BY id");
        let exact = rows(&ctx, &sql("")).await;
        for more in [
            ", sample => 1.0, seed => 4",
            ", sample => NULL",
            ", sample_size => 77",
            ", sample_size => 1000, seed => 2",
            ", seed => 3",
        ] {
            assert_eq!(rows(&ctx, &sql(more)).await, exact, "{args}{more}");
        }
        assert_eq!(taken(&said), [""; 0], "{args}");
    }
    // sqrt(ln(2 * 77 / 0.05) / (2 * 39)) = 0.3209 of 77 = 24.7.
    let sql = |more: &str| {
        format!("SELECT * FROM harmonic(lesmis, direction => 'both'{more}) ORDER BY id")
    };
    let sampled = scores(&ctx, &sql(", sample => 0.5, seed => 1")).await;
    assert_eq!(
        taken(&said),
        [
            "harmonic() is an estimate from 39 of 77 nodes: at 95% confidence, every score is \
             within 24.7 of the exact one (32.1% of 77, the number of nodes); a larger sample is \
             closer"
        ]
    );
    let exact = scores(&ctx, &sql("")).await;
    let far = sampled.iter().zip(&exact).map(|(a, b)| (a - b).abs());
    let far = far.fold(0.0, f64::max);
    assert!(far > 0.0 && far <= 24.7, "{far}");
    // The seed picks the nodes; beside another function, without some nodes,
    // and per partition it runs too.
    let again = scores(&ctx, &sql(", sample => 0.5, seed => 1")).await;
    assert_eq!(again, sampled);
    assert_ne!(
        scores(&ctx, &sql(", sample => 0.5, seed => 2")).await,
        sampled
    );
    taken(&said);
    for sql in [
        "SELECT * FROM algorithms(karate, degree(), harmonic(sample_size => 10))",
        "SELECT * FROM harmonic(karate, sample_size => 10, exclude => [33])",
    ] {
        rows(&ctx, sql).await;
        let lines = taken(&said);
        assert_eq!(lines.len(), 1, "{sql}: {lines:?}");
        assert!(lines[0].starts_with("harmonic() is an estimate from 10 of 3"));
    }
}

/// `sample_size => k` is the `sample` that draws k nodes.
#[tokio::test]
async fn a_sample_can_be_a_number_of_nodes() {
    let (ctx, said) = session().await;
    for function in ["betweenness", "edge_betweenness", "closeness", "harmonic"] {
        for direction in ["out", "in", "both"] {
            let sql = |sample: &str| {
                format!(
                    "SELECT * FROM {function}(karate, direction => '{direction}', seed => 3, \
                     {sample})"
                )
            };
            // 5 / 34 and 17 / 34.
            for (size, share) in [(5, "0.147"), (17, "0.5")] {
                assert_eq!(
                    rows(&ctx, &sql(&format!("sample_size => {size}"))).await,
                    rows(&ctx, &sql(&format!("sample => {share}"))).await,
                    "{function} {direction} {size}"
                );
            }
            let exact = rows(&ctx, &sql("sample => NULL")).await;
            assert_ne!(rows(&ctx, &sql("sample_size => 2")).await, exact);
            for all in ["34", "35", "4294967295", "NULL"] {
                let sql = sql(&format!("sample_size => {all}"));
                assert_eq!(rows(&ctx, &sql).await, exact, "{sql}");
            }
        }
        let of = |args: &str| format!("SELECT * FROM {function}(karate, {args})");
        assert_eq!(
            error(&ctx, &of("sample => 0.5, sample_size => 5")).await,
            format!(
                "{function}() takes sample =>, a fraction of the nodes, or sample_size =>, a \
                 number of them, not both"
            )
        );
        assert_eq!(
            error(&ctx, &of("sample_size => 0")).await,
            format!("{function}(sample_size =>) must be at least 1; got 0")
        );
        assert_eq!(
            error(&ctx, &of("sample_size => 0.5")).await,
            format!(
                "{function}(sample_size =>) must be a non-negative integer below 2^32, or NULL; \
                 got 0.5"
            )
        );
        for theirs in ["n_samples", "num_sources"] {
            let message = error(&ctx, &of(&format!("{theirs} => 5"))).await;
            assert!(message.contains("did you mean 'sample_size'?"), "{message}");
        }
    }
    taken(&said);
    // Scaled from the same counts, normalized or not.
    let sql = "SELECT max(abs(a.betweenness - b.betweenness / (33.0 * 32.0))) FROM \
               betweenness(karate, sample_size => 9, normalized => true) AS a JOIN \
               betweenness(karate, sample_size => 9) AS b USING (id)";
    assert!(scores(&ctx, sql).await[0] < 1e-15);
    // Asked for, a sampled betweenness says nothing.
    assert_eq!(taken(&said), [""; 0]);
}

/// `start`, the last column, is the `id` of the walk's row at step 0.
#[tokio::test]
async fn a_walk_says_where_it_started() {
    let (ctx, _) = session().await;
    let walk = "random_walk(karate, seeds => [0, 5, 33], steps => 6, walks_per_node => 4, \
                direction => 'both', restart => 0.2, random_seed => 3)";
    assert_eq!(
        names(&ctx, &format!("SELECT * FROM {walk}")).await,
        ["walk_id", "step", "id", "start"]
    );
    let all = rows(&ctx, &format!("SELECT * FROM {walk}")).await;
    assert_eq!(all.len(), 3 * 4 * 7);
    for row in &all {
        let first = all.iter().find(|r| r[0] == row[0] && r[1] == "0").unwrap();
        assert_eq!(row[3], first[2], "{row:?}");
        let walk: usize = row[0].parse().unwrap();
        assert_eq!(row[3], ["0", "5", "33"][walk / 4], "{row:?}");
    }
    // Read alone, and to group by.
    let starts = rows(&ctx, &format!("SELECT start FROM {walk}")).await;
    let column: Vec<_> = all.iter().map(|r| vec![r[3].clone()]).collect();
    assert_eq!(starts, column);
    let counts =
        format!("SELECT start, count(DISTINCT walk_id) FROM {walk} GROUP BY start ORDER BY 1");
    assert_eq!(
        rows(&ctx, &counts).await,
        [["0", "4"], ["5", "4"], ["33", "4"]]
    );
    // String ids; a walk with nowhere to go; no walk at all.
    let sql = "SELECT DISTINCT start FROM random_walk(lesmis, seeds => 'Marius', steps => 3)";
    assert_eq!(rows(&ctx, sql).await, [["Marius"]]);
    let sql = "SELECT * FROM random_walk(karate, seeds => 33, steps => 3)";
    assert_eq!(rows(&ctx, sql).await, [["0", "0", "33", "33"]]);
    let sql = "SELECT start FROM random_walk(karate, seeds => [], steps => 3)";
    assert!(rows(&ctx, sql).await.is_empty());
}

/// Each seed's rows are those of a call for it alone, to the bit, and the
/// scores NetworkX's.
#[tokio::test]
async fn personalized_pagerank_per_seed() {
    let (ctx, said) = session().await;
    let call = |seeds: &str, args: &str| {
        format!("SELECT * FROM personalized_pagerank(karate, seeds => {seeds}{args})")
    };
    let sql = call("[33, 0, 33, 5]", ", per_seed => true");
    assert_eq!(
        names(&ctx, &sql).await,
        ["seed", "id", "personalized_pagerank"]
    );
    let plain = ["id", "personalized_pagerank"];
    assert_eq!(names(&ctx, &call("0", "")).await, plain);
    assert_eq!(names(&ctx, &call("0", ", per_seed => false")).await, plain);
    for args in [
        "",
        ", direction => 'in'",
        ", direction => 'both', damping => 0.6",
        ", direction => 'both', weight => 1.0 + src",
        ", exclude => [2, 9]",
        ", exclude => [2, 9], direction => 'both'",
    ] {
        let mut want = Vec::new();
        // In the order given, a repeated one once.
        for seed in ["33", "0", "5"] {
            for row in rows(&ctx, &call(seed, args)).await {
                want.push([vec![seed.to_string()], row].concat());
            }
        }
        let sql = call("[33, 0, 33, 5]", &format!("{args}, per_seed => true"));
        assert_eq!(rows(&ctx, &sql).await, want, "{sql}");
    }
    assert_eq!(taken(&said), [""; 0]);

    // nx.pagerank(U, personalization={s: 1}, tol=1e-15, max_iter=100000).
    for (seed, want) in [
        (
            0,
            [
                (0, 0.2663736031484216),
                (1, 0.06488790798684252),
                (2, 0.05494775351279118),
            ],
        ),
        (
            33,
            [
                (33, 0.26763790586725356),
                (32, 0.09017033216967062),
                (0, 0.04818822513241159),
            ],
        ),
        (
            5,
            [
                (5, 0.2292023107807766),
                (0, 0.15105833553575346),
                (6, 0.10051150298133368),
            ],
        ),
    ] {
        let sql = format!(
            "SELECT id, personalized_pagerank FROM personalized_pagerank(karate, \
             seeds => (SELECT * FROM (VALUES (0), (33), (5))), direction => 'both', \
             tol => 1e-14, max_iter => 1000, per_seed => true) WHERE seed = {seed} \
             ORDER BY personalized_pagerank DESC LIMIT 3"
        );
        for (row, (id, score)) in rows(&ctx, &sql).await.iter().zip(want) {
            assert_eq!(row[0], id.to_string(), "{sql}");
            let got: f64 = row[1].parse().unwrap();
            assert!((got - score).abs() < 1e-12, "{sql}: {got}");
        }
    }

    // Columns on their own, string ids, and no seed.
    let sql = "SELECT seed, count(*) FROM personalized_pagerank(lesmis, per_seed => true, \
               seeds => ['Marius', 'Cosette']) GROUP BY seed ORDER BY seed";
    assert_eq!(rows(&ctx, sql).await, [["Cosette", "77"], ["Marius", "77"]]);
    let every = "SELECT count(*), round(sum(personalized_pagerank), 9) FROM \
                 personalized_pagerank(karate, seeds => (SELECT src FROM karate_rows UNION \
                 SELECT dst FROM karate_rows), per_seed => true)";
    assert_eq!(rows(&ctx, every).await, [["1156", "34.0"]]);
    let none = call("[]", ", per_seed => true");
    assert!(rows(&ctx, &none).await.is_empty());
    taken(&said);

    // One line, not one per seed.
    rows(
        &ctx,
        &call("[0, 1, 2]", ", per_seed => true, max_iter => 2"),
    )
    .await;
    let lines = taken(&said);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("personalized_pagerank() did not converge in 2 iterations"));

    assert_eq!(
        error(&ctx, &call("(SELECT 0, 2.0)", ", per_seed => true")).await,
        "personalized_pagerank(per_seed => true) runs each seed on its own, where a weight for \
         it changes nothing; give seeds as a query of one column"
    );
}

/// `tol => 0` is a fixed number of iterations, which is what the caller
/// asked for: no notice. A `tol` above it still has one.
#[tokio::test]
async fn a_fixed_number_of_iterations_says_nothing() {
    let (ctx, said) = session().await;
    for call in [
        "pagerank(karate, ",
        "pagerank(karate, direction => 'both', weight => 1.0 + src, ",
        "eigenvector(karate, direction => 'both', ",
        "katz(karate, ",
        "hits(karate, ",
        "personalized_pagerank(karate, seeds => [0, 1], ",
        "personalized_pagerank(karate, seeds => [0, 1], per_seed => true, ",
    ] {
        for tol in ["0", "0.0"] {
            rows(
                &ctx,
                &format!("SELECT * FROM {call}max_iter => 2, tol => {tol})"),
            )
            .await;
            assert_eq!(taken(&said), [""; 0], "{call}");
        }
        rows(
            &ctx,
            &format!("SELECT * FROM {call}max_iter => 2, tol => 1e-300)"),
        )
        .await;
        let lines = taken(&said);
        assert_eq!(lines.len(), 1, "{call}: {lines:?}");
        assert!(
            lines[0].contains("did not converge in 2 iterations"),
            "{lines:?}"
        );
    }
    // Ten rounds of the power iteration by hand, from 1 / 34 (numpy 2).
    let sql = "SELECT pagerank FROM pagerank(karate, max_iter => 10, tol => 0) \
               ORDER BY pagerank DESC LIMIT 4";
    let want = [
        0.2590491773753371,
        0.09548948104425681,
        0.04592580168141821,
        0.042585890157331566,
    ];
    for (got, want) in scores(&ctx, sql).await.iter().zip(want) {
        assert!((got - want).abs() < 1e-15, "{got} {want}");
    }
    // katz still says that it diverged.
    rows(
        &ctx,
        "SELECT * FROM katz(karate, direction => 'both', alpha => 3, tol => 0)",
    )
    .await;
    let lines = taken(&said);
    assert!(
        lines.len() == 1 && lines[0].starts_with("katz() diverged"),
        "{lines:?}"
    );
}

/// A call that needs seeds and was given none says why its answer is empty,
/// or all zeros; the answer is as it was.
#[tokio::test]
async fn no_seed_is_said() {
    let (ctx, said) = session().await;
    for (call, count) in [
        ("hop(karate, seeds => {})", 0),
        ("hop(karate, seeds => {}, per_seed => false)", 0),
        ("random_walk(karate, seeds => {}, steps => 3)", 0),
        ("personalized_pagerank(karate, seeds => {})", 34),
        (
            "personalized_pagerank(karate, seeds => {}, per_seed => true)",
            0,
        ),
        ("temporal_reach(paid, seeds => {}, time => at)", 0),
        ("cascade(karate, seeds => {}, runs => 5)", 34),
        ("cascade_size(karate, seeds => {}, runs => 5)", 1),
        (
            "sir(karate, seeds => {}, beta => 0.5, gamma => 0.5, steps => 3, runs => 5)",
            4,
        ),
    ] {
        let name = call.split('(').next().unwrap();
        for (seeds, why) in [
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
            let sql = format!("SELECT * FROM {}", call.replace("{}", seeds));
            assert_eq!(rows(&ctx, &sql).await.len(), count, "{sql}");
            assert_eq!(
                taken(&said),
                [format!(
                    "{name}(seeds =>): no seed was given ({why}), so there is nothing to start \
                     from"
                )],
                "{sql}"
            );
        }
        // One seed is enough.
        rows(
            &ctx,
            &format!("SELECT * FROM {}", call.replace("{}", "[NULL, 1]")),
        )
        .await;
        assert_eq!(taken(&said), [""; 0], "{call}");
    }
    // Optional here: NULL is every node.
    rows(
        &ctx,
        "SELECT * FROM node_similarity(karate, seeds => NULL, top_k => 1)",
    )
    .await;
    assert_eq!(taken(&said), [""; 0]);
    ctx.sql("SET ursa.notices = 'off'")
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    rows(&ctx, "SELECT * FROM hop(karate, seeds => NULL)").await;
    assert_eq!(taken(&said), [""; 0]);
}
