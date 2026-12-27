//! `rewire(shuffle_reciprocal => true)`: pairs of nodes with an edge each way
//! swapped with each other, as the other edges are (URSA-242).
//!
//! No library has this model with draws to compare with, so nothing here is
//! copied from one. What a graph must keep is counted from its edges by brute
//! force, and which graphs there are to reach is found by trying every graph
//! of the size.

use std::collections::{BTreeMap, BTreeSet};

use datafusion::arrow::array::AsArray;
use datafusion::arrow::datatypes::Int64Type;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

type Edges = BTreeSet<(i64, i64)>;

fn define(ctx: &SessionContext, name: &str, table: &str) {
    registry_of(ctx).put(GraphDef {
        name: name.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: None,
    });
}

/// The rows of a query of integers.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<Vec<i64>> {
    let batches = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let mut out = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| c.as_primitive::<Int64Type>())
            .collect();
        out.extend((0..b.num_rows()).map(|i| columns.iter().map(|c| c.value(i)).collect()));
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

/// A session with the graph `g` of these edges.
async fn session(edges: impl IntoIterator<Item = (i64, i64)>) -> SessionContext {
    let ctx = new_session();
    let values: Vec<String> = edges
        .into_iter()
        .map(|(s, d)| format!("({s}, {d})"))
        .collect();
    rows(
        &ctx,
        &format!(
            "CREATE TABLE e AS SELECT * FROM (VALUES {}) t(src, dst)",
            values.join(", ")
        ),
    )
    .await;
    define(&ctx, "g", "e");
    ctx
}

/// The graphs `rewire(g, copies => n, ...)` returns, each checked to be simple.
async fn copies(ctx: &SessionContext, n: usize, options: &str) -> Vec<Edges> {
    let sql = format!("SELECT * FROM rewire(g, copies => {n}{options})");
    let mut out = vec![Edges::new(); n];
    for row in rows(ctx, &sql).await {
        assert_ne!(row[1], row[2], "a self-loop");
        let new = out[row[0] as usize - 1].insert((row[1], row[2]));
        assert!(new, "an edge twice");
    }
    out
}

/// The edges with one the other way.
fn mutual(edges: &Edges) -> Edges {
    let both = edges.iter().filter(|(s, d)| edges.contains(&(*d, *s)));
    both.copied().collect()
}

/// Each node's edges out, edges in and edges each way.
fn degrees(edges: &Edges) -> BTreeMap<i64, [u32; 3]> {
    let mut degrees: BTreeMap<i64, [u32; 3]> = BTreeMap::new();
    for &(s, d) in edges {
        degrees.entry(s).or_default()[0] += 1;
        degrees.entry(d).or_default()[1] += 1;
        if edges.contains(&(d, s)) {
            degrees.entry(s).or_default()[2] += 1;
        }
    }
    degrees
}

/// The number of threes joined both ways, all of them.
fn all_mutual_triangles(edges: &Edges) -> usize {
    let both = mutual(edges);
    let up = |a: i64| both.range((a, a + 1)..(a + 1, i64::MIN)).map(|e| e.1);
    let corners = both.iter().filter(|(a, b)| a < b);
    corners
        .map(|&(a, b)| up(b).filter(|&c| both.contains(&(a, c))).count())
        .sum()
}

/// 60 nodes in groups of six who all answer each other, and 200 edges at
/// random besides, some of them twice, and some self-loops.
async fn groups() -> SessionContext {
    let ctx = new_session();
    rows(
        &ctx,
        "CREATE TABLE e AS WITH n AS (SELECT value AS id FROM generate_series(0, 59)), \
         r AS (SELECT src, dst FROM erdos_renyi(n => 60, m => 200, directed => true, seed => 1)) \
         SELECT a.id AS src, b.id AS dst FROM n a JOIN n b ON a.id / 6 = b.id / 6 \
         UNION ALL SELECT src, dst FROM r UNION ALL SELECT src, dst FROM r WHERE src < 9",
    )
    .await;
    define(&ctx, "g", "e");
    ctx
}

#[tokio::test]
async fn pairs_move_and_every_degree_is_kept() {
    let ctx = groups().await;
    let before = rows(&ctx, "SELECT src, dst FROM e WHERE src <> dst").await;
    let before: Edges = before.into_iter().map(|r| (r[0], r[1])).collect();
    // 20 threes in each of ten groups, at least.
    let threes = all_mutual_triangles(&before);
    assert!(threes >= 200, "{threes}");

    let shuffled = copies(&ctx, 20, ", shuffle_reciprocal => true, seed => 1").await;
    for after in &shuffled {
        assert_eq!(degrees(after), degrees(&before));
        // Few pairs, and few of the other edges, are where they were.
        let (had, has) = (mutual(&before), mutual(after));
        assert_eq!(has.len(), had.len());
        assert!(has.intersection(&had).count() * 3 < had.len());
        let lone = |edges: &Edges| -> Edges { edges.difference(&mutual(edges)).copied().collect() };
        let (had, has) = (lone(&before), lone(after));
        assert!(has.intersection(&had).count() * 3 < had.len());
        // So the threes of the groups are gone, but for a chance few.
        assert!(all_mutual_triangles(after) * 5 < threes);
    }
    assert_eq!(shuffled.iter().collect::<BTreeSet<_>>().len(), 20);
    // Where the pairs stay, so do their triangles.
    for after in copies(&ctx, 5, ", keep_reciprocal => true, seed => 1").await {
        assert_eq!(all_mutual_triangles(&after), threes);
    }
    // No attempts, no change.
    let same = copies(&ctx, 1, ", shuffle_reciprocal => true, swaps => 0").await;
    assert_eq!(same, [before]);
}

/// Copy i is the graph of the seed i - 1 further on, row for row, and the
/// default is ten attempts for each edge and each pair.
#[tokio::test]
async fn a_seed_names_a_graph() {
    let ctx = groups().await;
    let call =
        |options: &str| format!("SELECT * FROM rewire(g, shuffle_reciprocal => true{options})");
    let all = rows(&ctx, &call(", copies => 6, seed => 5")).await;
    let mut singles = Vec::new();
    for i in 1..=6 {
        let one = rows(&ctx, &call(&format!(", seed => {}", 4 + i))).await;
        singles.extend(one.into_iter().map(|r| vec![i, r[0], r[1]]));
    }
    assert_eq!(all, singles);

    let one = &copies(&ctx, 1, ", shuffle_reciprocal => true, seed => 5").await[0];
    let units = one.len() - mutual(one).len() / 2;
    let swaps = format!(", seed => 5, swaps => {}", 10 * units);
    let default = rows(&ctx, &call(", seed => 5")).await;
    assert_eq!(rows(&ctx, &call(&swaps)).await, default);
    let fewer = format!(", seed => 5, swaps => {}", 10 * units - 60);
    assert_ne!(rows(&ctx, &call(&fewer)).await, default);
}

/// Every graph of `n` nodes with the degrees of `start`.
fn all_like(start: &Edges, n: i64) -> BTreeSet<Edges> {
    let pairs: Vec<_> = (0..n).flat_map(|v| (0..v).map(move |u| (u, v))).collect();
    let mut wanted = vec![[0i8; 3]; n as usize];
    for (v, [out, into, both]) in degrees(start) {
        wanted[v as usize] = [out - both, into - both, both].map(|d| d as i8);
    }
    // Pair by pair: nothing, an edge there, back, or each way.
    fn go(
        pairs: &[(i64, i64)],
        left: &mut [[i8; 3]],
        edges: &mut Edges,
        out: &mut BTreeSet<Edges>,
    ) {
        let Some((&(u, v), rest)) = pairs.split_first() else {
            if left.iter().flatten().all(|d| *d == 0) {
                out.insert(edges.clone());
            }
            return;
        };
        go(rest, left, edges, out);
        for (at_u, at_v) in [(0, 1), (1, 0), (2, 2)] {
            left[u as usize][at_u] -= 1;
            left[v as usize][at_v] -= 1;
            if left[u as usize][at_u] >= 0 && left[v as usize][at_v] >= 0 {
                let (there, back) = (at_u != 1, at_u != 0);
                edges.extend(there.then_some((u, v)));
                edges.extend(back.then_some((v, u)));
                go(rest, left, edges, out);
                edges.remove(&(u, v));
                edges.remove(&(v, u));
            }
            left[u as usize][at_u] += 1;
            left[v as usize][at_v] += 1;
        }
    }
    let mut out = BTreeSet::new();
    go(&pairs, &mut wanted, &mut Edges::new(), &mut out);
    out
}

/// Every graph with the three degrees of each node comes out, and as often as
/// any other, with the default number of attempts.
#[tokio::test]
async fn every_graph_is_reached_equally() {
    for (what, n, start, graphs) in [
        // Turned round, or not: no swap does that.
        ("a cycle of three", 3, vec![(0, 1), (1, 2), (2, 0)], 2),
        // Whose middle can only be turned round.
        ("a path", 4, vec![(0, 1), (1, 2), (2, 3)], 2),
        // The three ways to pair four nodes off.
        ("two pairs", 4, vec![(0, 1), (1, 0), (2, 3), (3, 2)], 3),
        (
            "a cycle beside a pair",
            5,
            vec![(0, 1), (1, 2), (2, 0), (3, 4), (4, 3)],
            2,
        ),
        (
            "pairs and edges at the same nodes",
            5,
            vec![(0, 1), (1, 0), (2, 3), (3, 2), (1, 2), (3, 4)],
            4,
        ),
        (
            "the same with six nodes",
            6,
            vec![
                (0, 1),
                (1, 0),
                (2, 3),
                (3, 2),
                (1, 2),
                (3, 4),
                (4, 5),
                (5, 0),
            ],
            28,
        ),
    ] {
        let edges: Edges = start.iter().copied().collect();
        let all = all_like(&edges, n);
        assert!(all.contains(&edges), "{what}");
        let ctx = session(start).await;
        let runs = 300 * all.len();
        let mut found: BTreeMap<Edges, usize> = BTreeMap::new();
        for graph in copies(&ctx, runs, ", shuffle_reciprocal => true, seed => 1").await {
            assert!(all.contains(&graph), "{what}: {graph:?}");
            *found.entry(graph).or_default() += 1;
        }
        let times: Vec<usize> = found.values().copied().collect();
        let chi2: f64 = times
            .iter()
            .map(|&t| (t as f64 - 300.0).powi(2) / 300.0)
            .sum();
        println!(
            "{what}: {} graphs, {} found, {:?} to {:?} times of 300 expected, chi2 {chi2:.1}",
            all.len(),
            found.len(),
            times.iter().min().unwrap(),
            times.iter().max().unwrap()
        );
        assert_eq!(found.len(), all.len(), "{what}");
        assert_eq!(all.len(), graphs, "{what}");
        // Within five standard deviations.
        assert!(
            times.iter().all(|&t| t.abs_diff(300) < 87),
            "{what}: {times:?}"
        );
    }
}

#[tokio::test]
async fn graphs_with_little_to_shuffle() {
    // One edge, one pair, both, and repeats of them: only one graph each.
    for start in [
        vec![(0, 1)],
        vec![(0, 1), (1, 0)],
        vec![(0, 1), (1, 0), (2, 3)],
        vec![(0, 1), (0, 1), (1, 0), (1, 1)],
        vec![(0, 1), (0, 2), (3, 0), (4, 0), (4, 0)],
    ] {
        let edges: Edges = start.iter().copied().filter(|(s, d)| s != d).collect();
        let ctx = session(start).await;
        for graph in copies(&ctx, 20, ", shuffle_reciprocal => true, seed => 3").await {
            assert_eq!(graph, edges);
        }
    }
    let ctx = session([(1, 1)]).await;
    let sql = "SELECT * FROM rewire(g, shuffle_reciprocal => true, copies => 2)";
    assert!(rows(&ctx, sql).await.is_empty());
}

/// The rows of the calls there were before are the same, in the same order.
/// The literals are from the commit before this option (aee3dcdf).
#[tokio::test]
async fn the_other_modes_are_as_they_were() {
    let ctx = groups().await;
    for (options, want) in [
        ("", 18219384997038405524),
        (", direction => 'both'", 7288260434221649602),
        (", keep_reciprocal => true", 3696167120567025946),
        (", shuffle_reciprocal => false", 18219384997038405524),
    ] {
        let sql = format!("SELECT src, dst FROM rewire(g, seed => 7, copies => 2{options})");
        let hash = rows(&ctx, &sql).await.iter().fold(0u64, |h, r| {
            (h ^ (r[0] * 60 + r[1]) as u64).wrapping_mul(0x100_0000_01b3)
        });
        assert_eq!(hash, want, "{options}");
    }
}

#[tokio::test]
async fn the_option_is_checked_and_listed() {
    let ctx = session([(0, 1), (1, 0), (1, 2)]).await;
    for (options, want) in [
        (
            "shuffle_reciprocal => true, direction => 'both'",
            "rewire(shuffle_reciprocal => true) needs direction => 'out': with 'both' an edge \
             has no direction, so no pair has one each way",
        ),
        (
            "shuffle_reciprocal => true, keep_reciprocal => true",
            "rewire() takes keep_reciprocal => true, which leaves pairs with an edge each way \
             where they are, or shuffle_reciprocal => true, which swaps them with each other, \
             not both",
        ),
        (
            "shuffle_mutual => true",
            "rewire() has no parameter 'shuffle_mutual'; did you mean 'shuffle_reciprocal'?",
        ),
    ] {
        let got = error(&ctx, &format!("SELECT * FROM rewire(g, {options})")).await;
        assert!(got.starts_with(want), "{options}: {got}");
    }
    let sql = "EXPLAIN SELECT * FROM rewire(g, shuffle_reciprocal => true, seed => 7)";
    let plan = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let plan = datafusion::arrow::util::pretty::pretty_format_batches(&plan).unwrap();
    let call = "keep_reciprocal => false, shuffle_reciprocal => true, copies => NULL, seed => 7)";
    assert!(plan.to_string().contains(call), "{plan}");
}
