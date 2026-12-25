//! `cascade`, `cascade_size`, `sir`, `influence_maximization` and `voterank`
//! in SQL (URSA-198).
//!
//! NetworkX and igraph have none of the first four. What they are held to:
//!
//! - Closed forms on a path and a star, and the cases with no chance in them.
//! - `mess`: the exact values, by adding up all 2^15 ways its 15 rows can be
//!   live or not in Python (reached shares, mean steps, the mean and the
//!   standard deviation of the size, and the best sets of 1 to 3 seeds of all
//!   there are).
//! - `karate`: a plain simulation in Python that draws a random number for each
//!   edge as it is met, 400,000 cascades and 60,000 epidemics. A share is held
//!   to five standard deviations of the two samples' difference.
//! - Greedy seed selection, to `cascade_size` of every pair of nodes on the
//!   same runs.
//!
//! `voterank`'s lists are `nx.voterank`'s, NetworkX 3.7, over the `nx.Graph` or
//! `nx.DiGraph` of the rows, the nodes added in the node table's order.

use std::path::Path;

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, rows: &str, nodes: Option<&str>) {
    let edges = format!("{graph}_rows");
    ctx.sql(&format!("CREATE VIEW {edges} AS {rows}"))
        .await
        .unwrap();
    let vertices = format!("{graph}_nodes");
    if let Some(sql) = nodes {
        ctx.sql(&format!("CREATE VIEW {vertices} AS {sql}"))
            .await
            .unwrap();
    }
    let def = GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
        vertices: nodes.map(|_| VertexTable::new(TableReference::bare(vertices), "id")),
    };
    create_graph(ctx, def, false, false).await.unwrap();
}

/// - `karate`: 34 nodes, each friendship one row.
/// - `path`: 0 -> 1 -> ... -> 11. `star`: 0 -> 1, ..., 0 -> 8.
/// - `grid`: 5 by 5, numbered along the rows.
/// - `mess`: a -> b twice and b -> a; self-loops on c and on i, which has no
///   other edge; p is a probability per row.
async fn session() -> SessionContext {
    let ctx = new_session();
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    let n = |n: usize| {
        format!(
            "SELECT value AS id FROM generate_series(0, {}) ORDER BY id",
            n - 1
        )
    };
    define(
        &ctx,
        "karate",
        &format!("SELECT src, dst FROM '{}'", file("karate_edges.csv")),
        Some(&format!("SELECT id FROM '{}'", file("karate_nodes.csv"))),
    )
    .await;
    define(
        &ctx,
        "path",
        "SELECT value AS src, value + 1 AS dst FROM generate_series(0, 10)",
        Some(&n(12)),
    )
    .await;
    define(
        &ctx,
        "star",
        "SELECT 0 AS src, value AS dst FROM generate_series(1, 8)",
        Some(&n(9)),
    )
    .await;
    define(
        &ctx,
        "grid",
        "SELECT value AS src, value + 1 AS dst FROM generate_series(0, 24) WHERE value % 5 < 4 \
         UNION ALL SELECT value, value + 5 FROM generate_series(0, 19)",
        Some(&n(25)),
    )
    .await;
    define(
        &ctx,
        "mess",
        "SELECT * FROM (VALUES ('a', 'b', 0.5), ('b', 'a', 0.3), ('a', 'b', 0.2), \
         ('b', 'c', 0.6), ('c', 'a', 0.1), ('c', 'c', 0.9), ('d', 'c', 0.7), ('d', 'e', 0.4), \
         ('e', 'f', 0.8), ('f', 'g', 0.5), ('g', 'd', 0.25), ('h', 'a', 1.0), \
         ('b', 'h', 0.35), ('d', 'b', 0.0), ('i', 'i', 0.5)) AS t(src, dst, p)",
        Some(
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h'), \
             ('i')) AS t(id)",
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

async fn error(ctx: &SessionContext, sql: &str) -> String {
    let e = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await.expect_err(sql),
        Err(e) => e,
    };
    user_message(&e)
}

/// The rows of numbers `sql` returns; NULL is NaN.
async fn numbers(ctx: &SessionContext, sql: &str) -> Vec<Vec<f64>> {
    let number = |x: &str| match x {
        "NULL" => f64::NAN,
        x => x.parse().unwrap(),
    };
    let rows = rows(ctx, sql).await;
    rows.iter()
        .map(|r| r.split(' ').map(number).collect())
        .collect()
}

/// Holds `got` to `want` within five standard errors, `sd` over `runs`.
fn close(got: f64, want: f64, sd: f64, runs: f64, what: &str) {
    let error = 5.0 * sd / runs.sqrt() + 1e-9;
    assert!(
        (got - want).abs() <= error,
        "{what}: {got}, not {want} within {error}"
    );
}

/// The standard deviation of a yes with probability `p`.
fn sd(p: f64) -> f64 {
    (p * (1.0 - p)).max(0.0).sqrt()
}

#[tokio::test]
async fn cascades_on_a_path_and_a_star() {
    let ctx = session().await;
    let runs: f64 = 200_000.0;
    let sql = "SELECT id, reached_share, mean_step FROM cascade(path, seeds => 2, \
               probability => 0.7, runs => 200000) ORDER BY id";
    for row in numbers(&ctx, sql).await {
        let far = row[0] - 2.0;
        let share = if far < 0.0 { 0.0 } else { 0.7f64.powf(far) };
        close(row[1], share, sd(share), runs, sql);
        match far < 0.0 {
            true => assert!(row[2].is_nan()),
            // One way there, so always the same step.
            false => assert_eq!(row[2], far),
        }
    }
    // The size: 1 + 0.7 + 0.7^2 + ... + 0.7^9.
    let sql = "SELECT * FROM cascade_size(path, seeds => 2, probability => 0.7, runs => 200000)";
    let size = &numbers(&ctx, sql).await[0];
    let mean = (1.0 - 0.7f64.powi(10)) / 0.3;
    let square: f64 = (0..10).map(|d| f64::from(2 * d + 1) * 0.7f64.powi(d)).sum();
    let deviation = (square - mean * mean).sqrt();
    close(size[0], mean, deviation, runs, sql);
    assert!((size[1] - deviation).abs() < 0.03, "{size:?}");
    assert_eq!(size[2..], [1.0, 10.0]);
    // The hub reaches a binomial number of the 8 leaves; a leaf, the hub and
    // then the other 7.
    let sql = "SELECT * FROM cascade_size(star, seeds => 0, probability => 0.3, runs => 200000)";
    let size = &numbers(&ctx, sql).await[0];
    close(size[0], 1.0 + 8.0 * 0.3, (8.0 * 0.21f64).sqrt(), runs, sql);
    assert!((size[1] - (8.0 * 0.21f64).sqrt()).abs() < 0.02);
    let sql = "SELECT id, reached_share, mean_step FROM cascade(star, seeds => 5, \
               probability => 0.3, direction => 'both', runs => 200000) ORDER BY id";
    for row in numbers(&ctx, sql).await {
        let (share, step) = match row[0] as i64 {
            5 => (1.0, 0.0),
            0 => (0.3, 1.0),
            _ => (0.09, 2.0),
        };
        close(row[1], share, sd(share), runs, sql);
        assert_eq!(row[2], step);
    }
}

#[tokio::test]
async fn certain_and_impossible_cascades() {
    let ctx = session().await;
    // Probability 1 is a search: the hop distances.
    for direction in ["out", "in", "both"] {
        let sql = format!(
            "SELECT id, 1.0, distance::DOUBLE FROM hop(karate, seeds => 5, steps => 40, \
             direction => '{direction}') UNION ALL SELECT 5, 1.0, 0.0 ORDER BY id"
        );
        let cascade = format!(
            "SELECT id, reached_share, mean_step FROM cascade(karate, seeds => 5, \
             probability => 1, direction => '{direction}', runs => 7) \
             WHERE reached_share > 0 ORDER BY id"
        );
        assert_eq!(rows(&ctx, &cascade).await, rows(&ctx, &sql).await);
    }
    let sizes = "SELECT * FROM cascade_size(karate, seeds => [0, 5, 0], direction => 'both', ";
    assert_eq!(
        rows(&ctx, &format!("{sizes} probability => 1, runs => 3)")).await,
        ["34.0 0.0 34 34"]
    );
    assert_eq!(
        rows(&ctx, &format!("{sizes} probability => 0, runs => 3)")).await,
        ["2.0 0.0 2 2"]
    );
    assert_eq!(
        rows(&ctx, &format!("{sizes} probability => 0, runs => 1)")).await,
        ["2.0 NULL 2 2"]
    );
}

/// Per direction and probability, exactly: each node's share and mean step
/// (NaN for never), then the size's mean and standard deviation.
type Exact = (&'static str, &'static str, [(f64, f64); 9], f64, f64);

#[tokio::test]
async fn cascades_match_the_sum_over_every_outcome() {
    const NEVER: (f64, f64) = (0.0, f64::NAN);
    const SEED: (f64, f64) = (1.0, 0.0);
    #[rustfmt::skip]
    let exact: [Exact; 6] = [
        ("out", "probability => 0.4", [SEED, (0.784, 1.0), (0.58816, 1.319912949), SEED,
            (0.4, 1.0), (0.16, 2.0), (0.064, 3.0), (0.3136, 2.0), NEVER],
            4.30976, 1.298739859),
        ("out", "weight => p", [SEED, (0.6, 1.0), (0.808, 1.133663366), SEED,
            (0.4, 1.0), (0.32, 2.0), (0.16, 3.0), (0.21, 2.0), NEVER],
            4.498, 1.493745628),
        ("in", "probability => 0.4", [SEED, (0.57664, 1.306326304), (0.4, 1.0), SEED,
            (0.064, 3.0), (0.16, 2.0), (0.4, 1.0), (0.4, 1.0), NEVER],
            4.00064, 1.314643035),
        ("in", "weight => p", [SEED, (0.5723, 1.475799406), (0.1, 1.0), SEED,
            (0.1, 3.0), (0.125, 2.0), (0.25, 1.0), (1.0, 1.0), NEVER],
            4.1473, 1.132822894),
        ("both", "probability => 0.4", [SEED, (0.919005184, 1.052888912),
            (0.768323584, 1.170903992), SEED, (0.4384, 1.175182482), (0.2944, 2.0),
            (0.4384, 1.175182482), (0.616858624, 1.364461546), NEVER],
            5.475387392, 1.348105616),
        ("both", "weight => p", [SEED, (0.897716, 1.197964612), (0.862516, 1.172045504), SEED,
            (0.46, 1.260869565), (0.405, 2.0), (0.37, 1.648648649), (1.0, 1.0), NEVER],
            5.995232, 1.378526135),
    ];
    let ctx = session().await;
    let runs: f64 = 200_000.0;
    for (direction, chance, nodes, mean, deviation) in exact {
        let args = format!(
            "(mess, seeds => ['a', 'd'], {chance}, direction => '{direction}', runs => 200000)"
        );
        let sql = format!("SELECT reached_share, mean_step FROM cascade{args} ORDER BY id");
        let got = numbers(&ctx, &sql).await;
        assert_eq!(got.len(), 9);
        for (row, (share, step)) in got.iter().zip(nodes) {
            close(row[0], share, sd(share), runs, &sql);
            match step.is_nan() {
                true => assert!(row[1].is_nan()),
                // A step here is at most 5 from its mean, and mostly within 1.
                false => close(row[1], step, 1.0, runs * share, &sql),
            }
        }
        let sql = format!("SELECT * FROM cascade_size{args}");
        let size = &numbers(&ctx, &sql).await[0];
        close(size[0], mean, deviation, runs, &sql);
        assert!((size[1] - deviation).abs() < 0.015, "{sql}: {size:?}");
        let total: f64 = got.iter().map(|r| r[0]).sum();
        assert!((total - size[0]).abs() < 1e-9, "the same runs: {sql}");
    }
}

#[tokio::test]
async fn cascades_on_karate_match_a_plain_simulation() {
    #[rustfmt::skip]
    let simulated = [
        (1.0, 0.0), (0.2266, 1.598), (0.2104, 1.627), (0.2023, 1.553), (0.1601, 1.287),
        (0.2602, 1.141), (0.26, 1.143), (0.18, 1.489), (0.1561, 1.48), (0.0357, 2.905),
        (0.1606, 1.285), (0.1205, 1.0), (0.1405, 1.217), (0.1853, 1.56), (0.0201, 3.64),
        (0.0198, 3.655), (1.0, 0.0), (0.1432, 1.253), (0.0201, 3.674), (0.1505, 1.365),
        (0.0196, 3.662), (0.1428, 1.251), (0.02, 3.654), (0.0275, 3.727), (0.0226, 2.792),
        (0.0216, 2.793), (0.0136, 3.851), (0.04, 3.028), (0.0497, 2.68), (0.0231, 3.814),
        (0.0613, 2.777), (0.1381, 1.363), (0.0773, 2.77), (0.0936, 2.647),
    ];
    let ctx = session().await;
    let args = "(karate, seeds => [0, 16], probability => 0.12, direction => 'both', \
                runs => 400000, seed => 5)";
    // The variance of a difference of two samples of 400,000.
    let runs: f64 = 200_000.0;
    let sql = format!("SELECT reached_share, mean_step FROM cascade{args} ORDER BY id");
    for (row, (share, step)) in numbers(&ctx, &sql).await.iter().zip(simulated) {
        // The shares above are rounded to 4 places, the steps to 3.
        assert!((row[0] - share).abs() < 5.0 * sd(share) / runs.sqrt() + 5e-5);
        let spread = 1.5 / (runs * share).sqrt();
        assert!(
            (row[1] - step).abs() < 5.0 * spread + 5e-4,
            "{row:?} {step}"
        );
    }
    let sql = format!("SELECT * FROM cascade_size{args}");
    let size = &numbers(&ctx, &sql).await[0];
    close(size[0], 5.4029275, 2.8211, runs, &sql);
    assert!((size[1] - 2.8211).abs() < 0.03, "{size:?}");
}

#[tokio::test]
async fn epidemics_match_a_plain_simulation() {
    // The mean of each state per step, then its standard deviation.
    #[rustfmt::skip]
    let simulated: [[f64; 6]; 13] = [
        [33.0000, 1.0000, 0.0000, 0.000, 0.000, 0.000],
        [30.6045, 3.0946, 0.3009, 1.429, 1.499, 0.459],
        [28.2047, 4.5660, 1.2293, 2.452, 2.446, 0.966],
        [25.8082, 5.5945, 2.5974, 3.650, 3.285, 1.465],
        [23.5436, 6.1822, 4.2742, 4.829, 3.851, 2.100],
        [21.5271, 6.3393, 6.1336, 5.832, 4.092, 2.879],
        [19.8170, 6.1439, 8.0391, 6.610, 4.068, 3.723],
        [18.4378, 5.6858, 9.8764, 7.182, 3.890, 4.533],
        [17.3594, 5.0628, 11.5777, 7.591, 3.619, 5.278],
        [16.5401, 4.3658, 13.0941, 7.887, 3.325, 5.926],
        [15.9244, 3.6683, 14.4073, 8.094, 3.004, 6.468],
        [15.4677, 3.0325, 15.4999, 8.247, 2.712, 6.913],
        [15.1378, 2.4552, 16.4070, 8.357, 2.421, 7.277],
    ];
    let ctx = session().await;
    let sql = "SELECT * FROM sir(karate, seeds => 0, beta => 0.15, gamma => 0.3, steps => 12, \
               direction => 'both', runs => 60000)";
    let got = numbers(&ctx, sql).await;
    assert_eq!(got.len(), 13);
    for (step, (row, want)) in got.iter().zip(simulated).enumerate() {
        assert_eq!(row[0], step as f64);
        assert!((row[1] + row[2] + row[3] - 34.0).abs() < 1e-9);
        for state in 0..3 {
            // Half the runs: the difference of two samples.
            let what = format!("step {step}, state {state}");
            close(
                row[state + 1],
                want[state],
                want[state + 3] + 1e-3,
                30_000.0,
                &what,
            );
        }
    }
}

#[tokio::test]
async fn epidemics_in_closed_form() {
    let ctx = session().await;
    let sir = |args: &str| format!("SELECT * FROM sir({args})");
    // One node further each step, ill for that step only; then nothing.
    assert_eq!(
        rows(
            &ctx,
            &sir("path, seeds => 8, beta => 1, gamma => 1, steps => 5, runs => 4")
        )
        .await,
        [
            "0 11.0 1.0 0.0",
            "1 10.0 1.0 1.0",
            "2 9.0 1.0 2.0",
            "3 8.0 1.0 3.0",
            "4 8.0 0.0 4.0",
            "5 8.0 0.0 4.0"
        ]
    );
    // Without recovery, the nodes within each number of steps.
    assert_eq!(
        rows(
            &ctx,
            &sir("star, seeds => 3, beta => 1, gamma => 0, steps => 3, direction => 'both'")
        )
        .await,
        [
            "0 8.0 1.0 0.0",
            "1 7.0 2.0 0.0",
            "2 0.0 9.0 0.0",
            "3 0.0 9.0 0.0"
        ]
    );
    assert_eq!(
        rows(
            &ctx,
            &sir("star, seeds => 0, beta => 0, gamma => 1, steps => 1")
        )
        .await,
        ["0 8.0 1.0 0.0", "1 8.0 0.0 1.0"]
    );
    // From the hub of the star: a leaf is spared step t with probability
    // E[(1 - beta)^min(t, T)], T the hub's geometric time to recovery.
    let (beta, gamma, runs) = (0.2f64, 0.25f64, 200_000.0);
    let sql = sir("star, seeds => 0, beta => 0.2, gamma => 0.25, steps => 10, runs => 200000");
    let mut spared = 1.0;
    let mut ill = 1.0;
    for (t, row) in numbers(&ctx, &sql).await.iter().enumerate() {
        if t > 0 {
            spared = (1..t as i32)
                .map(|d| (1.0 - gamma).powi(d - 1) * gamma * (1.0 - beta).powi(d))
                .sum::<f64>()
                + (1.0 - gamma).powi(t as i32 - 1) * (1.0 - beta).powi(t as i32);
        }
        // At most 8 leaves, all spared or none: a deviation of 4.
        let most = 8.0 * sd(spared);
        close(row[1], 8.0 * spared, most, runs, "susceptible");
        // The hub is ill after step t with probability (1 - gamma)^t, and a
        // leaf infected in step s with (1 - gamma)^(t - s).
        if t == 1 {
            ill = 0.75 + 8.0 * 0.2;
        }
        if t <= 1 {
            close(row[2], ill, 1.3, runs, "infected");
        }
    }
}

/// What a set of seeds reaches, by `cascade_size` on the default runs.
async fn spread(ctx: &SessionContext, seeds: &[String], args: &str) -> f64 {
    let seeds = seeds.join(", ");
    let sql = format!("SELECT mean_size FROM cascade_size(karate, seeds => [{seeds}], {args})");
    numbers(ctx, &sql).await[0][0]
}

#[tokio::test]
async fn seeds_chosen_are_the_best_of_all_on_the_same_runs() {
    let ctx = session().await;
    for args in [
        "probability => 0.1, direction => 'both', runs => 300, seed => 4",
        "probability => 0.4, runs => 100",
        "weight => 1.0 / (1 + dst), direction => 'in', runs => 100, seed => 8",
    ] {
        let sql = format!(
            "SELECT id, marginal_gain, expected_spread FROM \
                           influence_maximization(karate, k => 4, {args}) ORDER BY rank"
        );
        let found = rows(&ctx, &sql).await;
        assert_eq!(found.len(), 4);
        let mut chosen: Vec<String> = Vec::new();
        let mut before = 0.0;
        let mut last = f64::INFINITY;
        for row in &found {
            let row: Vec<&str> = row.split(' ').collect();
            let (gain, reach): (f64, f64) = (row[1].parse().unwrap(), row[2].parse().unwrap());
            // Every other node instead: none reaches more, and an earlier one
            // reaches less.
            for v in 0..34 {
                let id = v.to_string();
                if chosen.contains(&id) {
                    continue;
                }
                let mut set = chosen.clone();
                set.push(id.clone());
                let other = spread(&ctx, &set, args).await;
                if id == row[0] {
                    assert_eq!(other, reach, "{args}: {set:?}");
                } else if v < row[0].parse().unwrap() {
                    assert!(other < reach, "{args}: {set:?}");
                } else {
                    assert!(other <= reach, "{args}: {set:?}");
                }
            }
            assert!((before + gain - reach).abs() < 1e-9 && gain <= last);
            (before, last) = (reach, gain);
            chosen.push(row[0].to_string());
        }
        // Against every pair there is, greedy or not.
        let pair: f64 = found[1].split(' ').nth(2).unwrap().parse().unwrap();
        let mut best: f64 = 0.0;
        for a in 0..34 {
            for b in a + 1..34 {
                let set = [a.to_string(), b.to_string()];
                best = best.max(spread(&ctx, &set, args).await);
            }
        }
        assert!(
            pair <= best && pair >= 0.75 * best,
            "{args}: {pair} of {best}"
        );
    }
}

/// `mess` at 0.4, where the greedy choice is the best set of its size in
/// exact expectation too, in every direction.
#[tokio::test]
async fn seeds_chosen_are_the_best_in_exact_expectation() {
    let ctx = session().await;
    for (direction, ids, reach) in [
        ("out", ["d", "h", "f"], [3.112026, 4.337792, 5.513792]),
        ("in", ["a", "f", "i"], [2.93856, 4.407547, 5.407547]),
        ("both", ["b", "f", "i"], [4.29331, 5.919937, 6.919937]),
    ] {
        let sql = format!(
            "SELECT id, rank, marginal_gain, expected_spread FROM influence_maximization(mess, \
             k => 3, probability => 0.4, direction => '{direction}', runs => 200000) \
             ORDER BY rank"
        );
        for (i, row) in rows(&ctx, &sql).await.iter().enumerate() {
            let row: Vec<&str> = row.split(' ').collect();
            assert_eq!(row[0], ids[i], "{direction}");
            assert_eq!(row[1], (i + 1).to_string());
            close(row[3].parse().unwrap(), reach[i], 2.0, 200_000.0, direction);
        }
    }
}

#[tokio::test]
async fn certain_influence_is_maximum_coverage() {
    let ctx = session().await;
    // On a path, the first node reaches them all; then nothing is left, and
    // ties go in node order.
    let sql = "SELECT * FROM influence_maximization(path, k => 3, probability => 1, runs => 2)";
    assert_eq!(
        rows(&ctx, sql).await,
        ["1 0 12.0 12.0", "2 1 0.0 12.0", "3 2 0.0 12.0"]
    );
    // {a, b, c, h}, {d, e, f, g} and {i}: d reaches both of the first two.
    let sql = "SELECT * FROM influence_maximization(mess, k => 20, probability => 1, runs => 1)";
    let found = rows(&ctx, sql).await;
    assert_eq!(found[..3], ["1 d 8.0 8.0", "2 i 1.0 9.0", "3 a 0.0 9.0"]);
    assert_eq!(found.len(), 9);
    // Nothing spreads: the first nodes.
    let sql = "SELECT id FROM influence_maximization(karate, k => 3, probability => 0)";
    assert_eq!(rows(&ctx, sql).await, ["0", "1", "2"]);
}

#[tokio::test]
async fn voterank_is_networkx() {
    let ctx = session().await;
    for (args, want) in [
        (
            "karate, k => NULL, direction => 'both'",
            "33 0 32 2 1 5 31 23 6 3 24 29 4 8",
        ),
        ("karate, direction => 'both'", "33 0 32 2 1 5 31 23 6 3"),
        ("karate, k => NULL", "0 2 23 1 5 8 24 26 3 6 4 25"),
        (
            "karate, k => NULL, direction => 'in'",
            "33 32 7 31 6 13 10 25 29 30 12 16 27",
        ),
        ("mess, direction => 'both'", "c d i b f a"),
        ("mess", "b d e f i c"),
        ("mess, direction => 'in'", "a c d f i"),
        ("path, k => NULL, direction => 'both'", "1 4 7 10 2 5 8"),
        (
            "grid, k => NULL, direction => 'both'",
            "6 13 16 3 18 5 21 7 14 23 15 1 9 11 19 17",
        ),
        ("grid, k => 4, direction => 'both'", "6 13 16 3"),
    ] {
        let found = rows(&ctx, &format!("SELECT rank, id FROM voterank({args})")).await;
        let want: Vec<String> = want
            .split(' ')
            .enumerate()
            .map(|(i, id)| format!("{} {id}", i + 1))
            .collect();
        assert_eq!(found, want, "{args}");
    }
}

const CALLS: [&str; 6] = [
    "cascade(random, seeds => [1, 2, 3], runs => 300",
    "cascade(random, seeds => [1, 2, 3], weight => 1.0 / (1 + dst % 9), runs => 300",
    "cascade_size(random, seeds => [1, 2, 3], runs => 300",
    "sir(random, seeds => [1, 2, 3], beta => 0.1, gamma => 0.3, steps => 40, runs => 300",
    "influence_maximization(random, k => 5, probability => 0.05, runs => 60",
    "voterank(random, k => 50",
];

/// The results of [`CALLS`], each way and with no seed, seed 1 and seed 2.
async fn all_calls() -> Vec<(String, Vec<String>)> {
    let ctx = session().await;
    define(
        &ctx,
        "random",
        "SELECT src, dst FROM rmat(scale => 11, edge_factor => 8, seed => 3)",
        None,
    )
    .await;
    let mut found = Vec::new();
    for call in CALLS {
        for direction in ["out", "in", "both"] {
            for seed in ["", ", seed => 1", ", seed => 2"] {
                if call.starts_with("voterank") && !seed.is_empty() {
                    continue;
                }
                let sql = format!("SELECT * FROM {call}, direction => '{direction}'{seed})");
                let got = rows(&ctx, &sql).await;
                found.push((sql, got));
            }
        }
    }
    found
}

/// The same each time, whichever thread takes which run; another with another
/// seed. (On 1 thread as on 4: `ursa-core`'s `algo::influence` tests, as the
/// engine's kernels run on rayon's one global pool.)
#[tokio::test]
async fn one_seed_one_result() {
    let found = all_calls().await;
    assert_eq!(found, all_calls().await);
    for of_seeds in found.chunks(3).take(15) {
        assert!(!of_seeds[0].1.is_empty(), "{}", of_seeds[0].0);
        assert_ne!(of_seeds[1].1, of_seeds[2].1, "{}", of_seeds[1].0);
    }
}

/// An excluded node has no row, is reached by nothing and counts nowhere.
#[tokio::test]
async fn without_some_nodes_and_edges() {
    let ctx = session().await;
    let sql = "SELECT id, reached_share FROM cascade(path, seeds => 0, probability => 1, \
               runs => 2, exclude => 3) ORDER BY id";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "0 1.0", "1 1.0", "2 1.0", "4 0.0", "5 0.0", "6 0.0", "7 0.0", "8 0.0", "9 0.0",
            "10 0.0", "11 0.0"
        ]
    );
    let sql = "SELECT * FROM sir(path, seeds => 0, beta => 1, gamma => 0, steps => 5, \
               exclude => 3, runs => 2) WHERE step = 5";
    assert_eq!(rows(&ctx, sql).await, ["5 8.0 3.0 0.0"]);
    let sql = "SELECT * FROM influence_maximization(path, k => 2, probability => 1, runs => 2, \
               exclude => 0, exclude_edges => (SELECT 5, 6))";
    assert_eq!(rows(&ctx, sql).await, ["1 6 6.0 6.0", "2 1 5.0 11.0"]);
    // nx.voterank of the grid without its middle.
    let sql = "SELECT id FROM voterank(grid, direction => 'both', k => 6, exclude => 12)";
    assert_eq!(rows(&ctx, sql).await, ["6", "18", "8", "16", "1", "9"]);
    // Leaving out nodes the cascade does not reach changes none of its draws.
    let size = |more: &str| {
        format!(
            "SELECT * FROM cascade_size(path, seeds => 4, probability => 0.8, runs => 500{more})"
        )
    };
    assert_eq!(
        rows(&ctx, &size("")).await,
        rows(&ctx, &size(", exclude => [0, 1, 2]")).await
    );
    // Seeds from a query that are not nodes, or no seeds.
    let sql = "SELECT * FROM cascade_size(path, seeds => (SELECT 99 AS id))";
    assert_eq!(rows(&ctx, sql).await, ["0.0 0.0 0 0"]);
}

#[tokio::test]
async fn arguments_are_checked() {
    let ctx = session().await;
    for (call, message) in [
        (
            "cascade(mess, seeds => 'a', weight => 3 * p)",
            "cascade(weight =>) must be a probability, between 0 and 1, for every edge; got 1.5",
        ),
        (
            "cascade(mess, seeds => 'a', weight => p, probability => 0.1)",
            "cascade() takes probability => for every edge, or weight => for each its own, not \
             both",
        ),
        (
            "cascade_size(mess, seeds => 'a', probability => 1.5)",
            "cascade_size(probability =>) must be between 0 and 1; got 1.5",
        ),
        (
            "cascade(mess, seeds => 'a', runs => 0)",
            "cascade(runs =>) must be at least 1; got 0",
        ),
        (
            "cascade(mess, seeds => 'z')",
            "cascade(seeds =>): 'z' is not a node of graph 'mess'",
        ),
        (
            "sir(mess, seeds => 'a', beta => 0.1, steps => 3)",
            "sir() needs 'gamma': sir(<graph>, seeds => [<id>, ...], beta => <number>, gamma => \
             <number>, steps => <integer>, direction => 'out', runs => 1000, seed => NULL)",
        ),
        (
            "sir(mess, seeds => 'a', beta => 0.1, gamma => 2, steps => 3)",
            "sir(gamma =>) must be between 0 and 1; got 2",
        ),
        (
            "influence_maximization(mess, k => 0)",
            "influence_maximization(k =>) must be at least 1; got 0",
        ),
    ] {
        assert_eq!(error(&ctx, &format!("SELECT * FROM {call}")).await, message);
    }
}
