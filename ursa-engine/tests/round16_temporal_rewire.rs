//! `temporal_reach` and `earliest_arrival` with a window from the data, and
//! `rewire`'s `copies` and `keep_reciprocal` (URSA-232).
//!
//! No library's output is copied here. A call whose `start`, `end` or
//! `min_transfer` is read from the data must be the call with that value
//! written in, which `round14_temporal.rs` checks against an exhaustive
//! reference; the values themselves are worked out by hand from the seven
//! rows of `mail`. A rewired copy must be what `rewire` gives with its seed,
//! and the invariants of a swap are counted from the edges by brute force.

use std::collections::{BTreeMap, BTreeSet};

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

fn define(ctx: &SessionContext, name: &str, table: &str) {
    registry_of(ctx).put(GraphDef {
        name: name.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: None,
    });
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
        let options = FormatOptions::default().with_null("-");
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

/// `mail`: who wrote to whom on which day, a table that rows can be added to.
/// The days are 1, 2, 3, 4, 6, 8 and 9: their median is 4.
async fn session() -> SessionContext {
    let ctx = new_session();
    rows(
        &ctx,
        "CREATE TABLE mail AS SELECT *, DATE '2024-01-01' + CAST(day - 1 AS INT) AS date, \
         CAST(DATE '2024-01-01' + CAST(day - 1 AS INT) AS TIMESTAMP) AS ts \
         FROM (VALUES ('a', 'b', 1), ('a', 'c', 2), ('b', 'd', 3), ('a', 'b', 4), \
         ('c', 'd', 6), ('b', 'e', 8), ('d', 'f', 9)) AS t(src, dst, day)",
    )
    .await;
    define(&ctx, "post", "mail");
    ctx
}

/// Each pair of calls: one with a query, one with what it returns.
#[tokio::test]
async fn a_window_from_a_query_is_the_window_it_returns() {
    let ctx = session().await;
    let half = "SELECT id, arrival, hops, predecessor FROM temporal_reach(post, seeds => 'a', \
                time => day, start => (SELECT median(day) FROM mail))";
    // From day 4 on: b on 4, e by b on 8, and d, by c, not at all.
    assert_eq!(rows(&ctx, half).await, ["a 4 0 -", "b 4 1 a", "e 8 2 b"]);
    for (time, given, value) in [
        (
            "day",
            "start => (SELECT median(day) FROM mail)",
            "start => 4",
        ),
        ("day", "start => (SELECT min(day) FROM mail)", "start => 1"),
        // Between two days: the ones inside.
        (
            "day",
            "start => (SELECT avg(day) FROM mail)",
            "start => 4.714285714285714",
        ),
        (
            "day",
            "start => (SELECT quantile_cont(day, 0.25) FROM mail)",
            "start => 2.5",
        ),
        ("day", "end => (SELECT median(day) FROM mail)", "end => 4"),
        (
            "day",
            "start => (SELECT min(day) FROM mail) + 1, end => (SELECT max(day) FROM mail) - 1",
            "start => 2, end => 8",
        ),
        (
            "day",
            "start => 2, end => (SELECT max(day) FROM mail WHERE src = 'c')",
            "start => 2, end => 6",
        ),
        (
            "date",
            "start => DATE '2023-12-31' + CAST((SELECT median(day) FROM mail) AS INT)",
            "start => DATE '2024-01-04'",
        ),
        (
            "date",
            "start => (SELECT max(ts) FROM mail WHERE dst = 'b')",
            "start => DATE '2024-01-04'",
        ),
        (
            "ts",
            "start => (SELECT ts FROM mail ORDER BY ts LIMIT 1 OFFSET 3)",
            "start => TIMESTAMP '2024-01-04'",
        ),
        // A string is read as a time, as a literal one is.
        (
            "ts",
            "start => (SELECT '2024-01-03')",
            "start => '2024-01-03'",
        ),
        // No row, and NULL, are no bound.
        (
            "day",
            "start => (SELECT day FROM mail WHERE src = 'nobody')",
            "start => NULL",
        ),
        (
            "day",
            "end => (SELECT max(day) FROM mail WHERE src = 'nobody')",
            "end => NULL",
        ),
    ] {
        let reach = |bounds: &str| {
            format!(
                "SELECT * FROM temporal_reach(post, seeds => 'a', time => {time}, {bounds}) \
                 ORDER BY id"
            )
        };
        let path = |bounds: &str| {
            format!(
                "SELECT * FROM earliest_arrival(post, source => 'a', target => 'f', time => \
                 {time}, {bounds})"
            )
        };
        for call in [&reach as &dyn Fn(&str) -> String, &path] {
            let (given, value) = (call(given), call(value));
            assert_eq!(
                rows(&ctx, &given).await,
                rows(&ctx, &value).await,
                "{given}"
            );
        }
    }
    // The least wait, too: b's own mail of day 1 waits for nothing, and with
    // two days between, d hears on day 3, and with three, on day 6 by c.
    let wait = |wait: &str| {
        format!(
            "SELECT string_agg(src || dst || departure, ' ' ORDER BY step) FROM \
             earliest_arrival(post, source => 'a', target => 'd', time => day, \
             min_transfer => {wait})"
        )
    };
    let gap = "(SELECT min(day) FROM mail WHERE src = 'b')";
    assert_eq!(rows(&ctx, &wait(gap)).await, ["ac2 cd6"]);
    assert_eq!(rows(&ctx, &wait(&format!("{gap} - 1"))).await, ["ab1 bd3"]);
}

/// A view reads its window when it is read, not when it is made.
#[tokio::test]
async fn a_view_reads_its_window_again() {
    let ctx = session().await;
    rows(
        &ctx,
        "CREATE VIEW late AS SELECT id, arrival FROM temporal_reach(post, seeds => 'a', time => \
         day, start => (SELECT median(day) FROM mail))",
    )
    .await;
    let late = "SELECT * FROM late ORDER BY id";
    assert_eq!(rows(&ctx, late).await, ["a 4", "b 4", "e 8"]);
    // The median of 1, 2, 3, 4, 6, 8, 9, 10, 11 is 6.
    rows(
        &ctx,
        "INSERT INTO mail VALUES ('a', 'g', 10, DATE '2024-03-01', TIMESTAMP '2024-03-01'), ('g', 'h', 11, DATE '2024-03-01', TIMESTAMP '2024-03-01')",
    )
    .await;
    assert_eq!(rows(&ctx, late).await, ["a 6", "g 10", "h 11"]);
    // Nor is it kept in a statement planned once and run twice.
    let frame = ctx.sql(late).await.unwrap();
    let first = frame.clone().collect().await.unwrap();
    rows(
        &ctx,
        "INSERT INTO mail VALUES ('x', 'y', 12, DATE '2024-03-01', TIMESTAMP '2024-03-01'), ('x', 'y', 13, DATE '2024-03-01', TIMESTAMP '2024-03-01')",
    )
    .await;
    let second = frame.collect().await.unwrap();
    assert_ne!(first, second);
    assert_eq!(rows(&ctx, late).await, ["a 8", "g 10", "h 11"]);
}

/// In a LATERAL join, each row's own window: a column, an expression of
/// columns, or a query that reads one.
#[tokio::test]
async fn a_lateral_call_has_a_window_per_row() {
    let ctx = session().await;
    let each = "SELECT s.start, string_agg(r.id || r.arrival, ' ' ORDER BY r.id) \
                FROM (VALUES (1), (4), (9)) s(start), LATERAL temporal_reach(post, seeds => 'a', \
                time => day, start => s.start) r GROUP BY s.start ORDER BY s.start";
    assert_eq!(
        rows(&ctx, each).await,
        ["1 a1 b1 c2 d3 e8 f9", "4 a4 b4 e8", "9 a9"]
    );
    // Within two days of one's own first mail.
    let own = |start: &str, end: &str| {
        format!(
            "SELECT p.id, string_agg(r.id || r.arrival, ' ' ORDER BY r.id) \
             FROM (SELECT src AS id, min(day) AS first FROM mail GROUP BY src) p, \
             LATERAL temporal_reach(post, seeds => p.id, time => day, start => {start}, \
             end => {end}) r GROUP BY p.id ORDER BY p.id"
        )
    };
    let want = ["a a1 b1 c2 d3", "b b3 d3", "c c6 d6", "d d9 f9"];
    for sql in [
        own("p.first", "p.first + 2"),
        own(
            "(SELECT min(day) FROM mail WHERE src = p.id)",
            "(SELECT min(day) FROM mail WHERE src = p.id) + 2",
        ),
    ] {
        assert_eq!(rows(&ctx, &sql).await, want, "{sql}");
    }
    let path = "SELECT w.wait, count(p.step) FROM (VALUES (2), (3), (9)) w(wait) LEFT JOIN \
                LATERAL earliest_arrival(post, source => 'a', target => 'f', time => day, \
                min_transfer => w.wait) p ON TRUE GROUP BY w.wait ORDER BY w.wait";
    assert_eq!(rows(&ctx, path).await, ["2 3", "3 3", "9 0"]);
}

#[tokio::test]
async fn bad_windows_are_explained() {
    let ctx = session().await;
    let reach = "temporal_reach(post, seeds => 'a', time =>";
    let path = "earliest_arrival(post, source => 'a', target => 'f', time =>";
    for (call, want) in [
        (
            format!("{reach} day, start => (SELECT day FROM mail))"),
            "temporal_reach(start => (SELECT day FROM mail)) must be one value; its query \
             returned 7 rows",
        ),
        (
            format!("{reach} day, end => (SELECT day, src FROM mail))"),
            "temporal_reach(end => (SELECT day, src FROM mail)) must be a query of one value; it \
             returns 2 columns",
        ),
        (
            format!("{reach} day, start => (SELECT min(date) FROM mail))"),
            "temporal_reach(start => (SELECT min(date) FROM mail)) must be a number, as the \
             edges' times are of type Int64; got a value of type Date32",
        ),
        (
            format!("{reach} date, start => (SELECT 'soon'))"),
            "temporal_reach(start => (SELECT 'soon')) is not a time of the edges' type, Date32: ",
        ),
        (
            format!("{path} day, min_transfer => (SELECT min(day) - 5 FROM mail))"),
            "earliest_arrival(min_transfer => (SELECT min(day) - 5 FROM mail)) must be at least 0",
        ),
        (
            format!("{path} date, min_transfer => (SELECT 2))"),
            "earliest_arrival(min_transfer => (SELECT 2)) must be an interval, such as INTERVAL \
             '30 minutes', as the edges' times are of type Date32; got a value of type Int64",
        ),
        // A column of the edges is many values: the message says what is one.
        (
            format!("{reach} day, start => day)"),
            "temporal_reach(start => day) must be a constant: ",
        ),
        (
            format!("{reach} day, start => (SELECT min(nothing) FROM mail))"),
            "temporal_reach(start => (SELECT min(nothing) FROM mail)): ",
        ),
        // What changes from run to run is still refused.
        (
            format!("{reach} ts, start => now())"),
            "temporal_reach(start => now()) must be a constant",
        ),
        (
            format!("{reach} ts, start => (SELECT now()))"),
            "temporal_reach(start => (SELECT now())) must not call now(), whose value changes \
             from run to run",
        ),
        (
            format!("{reach} ts, start => (SELECT max(ts) FROM mail WHERE ts < NOW()))"),
            "temporal_reach(start => (SELECT max(ts) FROM mail WHERE ts < NOW())) must not call \
             now(), whose value changes from run to run",
        ),
        (
            format!("{reach} day, end => random() * (SELECT max(day) FROM mail))"),
            "temporal_reach(end => random() * (SELECT max(day) FROM mail)) must not call \
             random(), whose value changes from run to run",
        ),
    ] {
        let got = error(&ctx, &format!("SELECT * FROM {call}")).await;
        let starts = want.ends_with(": ");
        assert!(
            got == want || (starts && got.starts_with(want)),
            "{call}: {got}"
        );
    }
    let got = error(&ctx, &format!("SELECT * FROM {reach} day, start => day)")).await;
    assert!(
        got.ends_with(
            ". For a value from the data, give a query of one value: start => (SELECT ... FROM \
             ...)"
        ),
        "{got}"
    );
    // A column of a table before a call that is not LATERAL is as unknown as
    // the edges' own.
    let sql = format!("SELECT * FROM mail m, {reach} day, start => m.day)");
    let got = error(&ctx, &sql).await;
    assert!(
        got.starts_with("temporal_reach(start => m.day) must be a constant: "),
        "{got}"
    );
    let plan = rows(
        &ctx,
        &format!("EXPLAIN SELECT * FROM {reach} day, start => (SELECT median(day) FROM mail))"),
    )
    .await
    .join("\n");
    assert!(
        plan.contains(
            "temporal_reach(seeds => 'a', time => day, start => (SELECT median(day) FROM mail), \
             direction => 'out')"
        ),
        "{plan}"
    );
}

/// `ties`: 60 nodes and 400 directed edges at random, 60 of them turned round
/// as well, with some repeats and self-loops.
async fn ties() -> SessionContext {
    let ctx = new_session();
    rows(
        &ctx,
        "CREATE TABLE ties AS WITH e AS (SELECT src, dst, row_number() OVER (ORDER BY src, dst) \
         AS n FROM erdos_renyi(n => 60, m => 400, directed => true, seed => 232)) \
         SELECT src, dst FROM e UNION ALL SELECT dst, src FROM e WHERE n % 7 = 0 \
         UNION ALL SELECT src, dst FROM e WHERE n < 5 UNION ALL SELECT src, src AS dst FROM e WHERE n < 9",
    )
    .await;
    define(&ctx, "g", "ties");
    ctx
}

/// Copy i is the graph of the seed i - 1 further on, and there is no column
/// `copy` unless copies are asked for.
#[tokio::test]
async fn copies_are_the_graphs_of_the_next_seeds() {
    let ctx = ties().await;
    for options in [
        "",
        ", direction => 'both'",
        ", keep_reciprocal => true",
        ", swaps => 50",
        ", exclude => [1, 2, 3]",
    ] {
        let one = format!("SELECT * FROM rewire(g, seed => 5{options})");
        let single = rows(&ctx, &one).await;
        let numbered: Vec<String> = single.iter().map(|r| format!("1 {r}")).collect();
        let sql = format!("SELECT * FROM rewire(g, seed => 5, copies => 1{options})");
        assert_eq!(rows(&ctx, &sql).await, numbered, "{sql}");

        let union: Vec<String> = (1..=6)
            .map(|i| {
                let seed = 4 + i;
                format!("SELECT {i} AS copy, * FROM rewire(g, seed => {seed}{options})")
            })
            .collect();
        let mut want = rows(&ctx, &union.join(" UNION ALL ")).await;
        let sql = format!("SELECT * FROM rewire(g, seed => 5, copies => 6{options})");
        let mut got = rows(&ctx, &sql).await;
        assert_eq!(got.len(), 6 * single.len());
        // The copies come in order.
        assert_eq!(got[..single.len()], numbered);
        want.sort();
        got.sort();
        assert_eq!(got, want, "{sql}");
        // Each is another graph.
        let edges: BTreeSet<Vec<&str>> = (1..=6)
            .map(|i| {
                let copy = format!("{i} ");
                got.iter().filter_map(|r| r.strip_prefix(&copy)).collect()
            })
            .collect();
        assert_eq!(edges.len(), 6, "{options}");
    }
    // One column of them, a graph over them, and no edges.
    let sql = "SELECT copy, count(*) FROM rewire(g, seed => 1, copies => 3) GROUP BY copy ORDER \
               BY copy";
    let edges = rows(&ctx, "SELECT count(*) FROM rewire(g)").await;
    let want: Vec<String> = (1..=3).map(|i| format!("{i} {}", edges[0])).collect();
    assert_eq!(rows(&ctx, sql).await, want);
    rows(
        &ctx,
        "CREATE VIEW chance AS SELECT * FROM rewire(g, seed => 1, copies => 3)",
    )
    .await;
    define(&ctx, "nulls", "chance");
    let sql = "SELECT copy, count(*) FROM transitivity(nulls, partition => copy) GROUP BY copy \
               ORDER BY copy";
    assert_eq!(rows(&ctx, sql).await, ["1 1", "2 1", "3 1"]);
    rows(&ctx, "CREATE VIEW none AS SELECT * FROM ties WHERE src < 0").await;
    define(&ctx, "empty", "none");
    let sql = "SELECT * FROM rewire(empty, copies => 3)";
    assert!(rows(&ctx, sql).await.is_empty());
}

/// What `keep_reciprocal` promises, counted from the edges: the pairs with an
/// edge each way are the same ones, and every node keeps its degrees.
#[tokio::test]
async fn reciprocated_pairs_are_kept() {
    let ctx = ties().await;
    type Edges = BTreeSet<(i64, i64)>;
    let edges = |rows: Vec<String>| -> Edges {
        let n = rows.len();
        let pairs = rows.iter().map(|r| {
            let (s, d) = r.split_once(' ').unwrap();
            (s.parse().unwrap(), d.parse().unwrap())
        });
        let set: Edges = pairs.collect();
        assert_eq!(set.len(), n, "an edge twice");
        assert!(set.iter().all(|(s, d)| s != d), "a self-loop");
        set
    };
    let mutual = |e: &Edges| -> Edges {
        let both = e.iter().filter(|(s, d)| e.contains(&(*d, *s)));
        both.copied().collect()
    };
    let degrees = |e: &Edges| {
        let mut d: BTreeMap<i64, (u32, u32)> = BTreeMap::new();
        for &(s, t) in e {
            d.entry(s).or_default().0 += 1;
            d.entry(t).or_default().1 += 1;
        }
        d
    };
    let before = edges(rows(&ctx, "SELECT DISTINCT src, dst FROM ties WHERE src <> dst").await);
    assert!(mutual(&before).len() > 100);
    for seed in 0..8 {
        let sql = |options: &str| format!("SELECT * FROM rewire(g, seed => {seed}{options})");
        let kept = edges(rows(&ctx, &sql(", keep_reciprocal => true")).await);
        assert_eq!(mutual(&kept), mutual(&before));
        assert_eq!(degrees(&kept), degrees(&before));
        // The others are moved: few are where they were.
        let lone = before.len() - mutual(&before).len();
        let stayed = kept.intersection(&before).count() - mutual(&before).len();
        assert!(stayed * 3 < lone, "{stayed} of {lone} stayed");
        // Without the option, pairs are broken up.
        let free = edges(rows(&ctx, &sql("")).await);
        assert_eq!(degrees(&free), degrees(&before));
        assert_ne!(mutual(&free), mutual(&before));
    }
    // The engine's own count agrees.
    rows(
        &ctx,
        "CREATE VIEW kept AS SELECT * FROM rewire(g, seed => 1, keep_reciprocal => true)",
    )
    .await;
    define(&ctx, "h", "kept");
    rows(
        &ctx,
        "CREATE VIEW simple AS SELECT DISTINCT src, dst FROM ties WHERE src <> dst",
    )
    .await;
    define(&ctx, "s", "simple");
    let reciprocity = |g: &str| format!("SELECT reciprocity FROM reciprocity({g})");
    assert_eq!(
        rows(&ctx, &reciprocity("h")).await,
        rows(&ctx, &reciprocity("s")).await
    );
}

/// A swap never turns a lone cycle of three round, as the docs say: it needs
/// two edges with no end in common.
#[tokio::test]
async fn a_lone_three_cycle_is_never_reversed() {
    let ctx = new_session();
    rows(
        &ctx,
        "CREATE VIEW ring AS SELECT * FROM (VALUES (0, 1), (1, 2), (2, 0)) t(src, dst)",
    )
    .await;
    define(&ctx, "ring", "ring");
    let sql = "SELECT DISTINCT src, dst FROM rewire(ring, swaps => 1000, copies => 50, seed => 1) \
               ORDER BY src";
    assert_eq!(rows(&ctx, sql).await, ["0 1", "1 2", "2 0"]);
}

#[tokio::test]
async fn rewire_options_are_checked_and_listed() {
    let ctx = ties().await;
    for (options, want) in [
        (
            "keep_reciprocal => true, direction => 'both'",
            "rewire(keep_reciprocal => true) needs direction => 'out': with 'both' an edge has no \
             direction, so no pair has one each way",
        ),
        ("copies => 0", "rewire(copies =>) must be at least 1; got 0"),
        (
            "n_copies => 3",
            "rewire() has no parameter 'n_copies'; did you mean 'copies'?",
        ),
    ] {
        let got = error(&ctx, &format!("SELECT * FROM rewire(g, {options})")).await;
        assert!(got.starts_with(want), "{options}: {got}");
    }
    let plan = rows(
        &ctx,
        "EXPLAIN SELECT * FROM rewire(g, copies => 4, keep_reciprocal => true, seed => 7)",
    )
    .await
    .join("\n");
    let call = "rewire(swaps => NULL, direction => 'out', keep_reciprocal => true, \
                shuffle_reciprocal => false, copies => 4, seed => 7)";
    assert!(plan.contains(call), "{plan}");
}
