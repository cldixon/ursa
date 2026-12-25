//! `temporal_reach` and `earliest_arrival` in SQL (URSA-197): paths whose
//! edges are taken in an order their times allow.
//!
//! No other library has these, so `REACH` and `PATHS` are literals from an
//! exhaustive reference in Python 3 (`random.Random(197)`): on small random
//! multigraphs, with few times so that ties are common, it lists every path
//! from the seeds that takes no edge row twice, departs from no node before
//! it arrived there (plus `min_transfer`) and stays in the window. A node's
//! arrival is the earliest over its paths; its hops the fewest edges over the
//! paths that reach every node on their way at that node's arrival, and its
//! predecessor and edge the lowest over those. The kernel's own unit tests
//! check it against a second brute force on 600 more graphs.

use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::database::{self, Database, OpenOptions};
use ursa_engine::graph::{index_builds, registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// Rows `from>to@time` (nodes 0 to 5), seeds, direction, start and end, and
/// `id:arrival/hops/predecessor` in order.
const REACH: &[(&str, &str, &str, &str, &str)] = &[
    (
        "0>2@2 2>0@2 2>1@1 0>0@4 1>0@5 0>0@5",
        "[1, 2]",
        "out",
        "- 3",
        "1:-/0/- 2:-/0/- 0:2/1/2",
    ),
    (
        "2>4@5 2>5@4 1>3@1 3>3@2 1>2@3 4>5@5 2>2@3 3>5@5 5>0@5",
        "[2]",
        "both",
        "2 -",
        "2:2/0/- 1:3/1/2 5:4/1/2 4:5/1/2 0:5/2/5 3:5/2/5",
    ),
    (
        "2>3@3 4>2@5 1>2@1 2>1@5 3>1@4 3>1@3 4>3@4",
        "[0, 3]",
        "in",
        "- 3",
        "0:-/0/- 3:-/0/- 2:3/1/3",
    ),
    (
        "2>0@1 3>1@3 0>1@5 1>3@3 2>0@1 1>3@1 2>1@2",
        "[2]",
        "out",
        "2 -",
        "2:2/0/- 1:2/1/2 3:3/2/1",
    ),
    (
        "0>2@5 0>3@1 2>3@1 0>0@2 1>2@5 1>0@3 3>3@1 3>1@4",
        "[2]",
        "both",
        "- -",
        "2:-/0/- 3:1/1/2 0:1/2/3 1:3/3/0",
    ),
    (
        "4>0@2 5>0@1 1>4@1 2>3@5 1>3@2 2>0@3 4>5@1 3>0@3 4>3@5",
        "[2, 5]",
        "in",
        "- -",
        "2:-/0/- 5:-/0/- 4:1/1/5 1:1/2/4",
    ),
    (
        "0>1@4 0>1@2 1>4@2 2>0@5 3>4@3 1>4@3",
        "[0]",
        "out",
        "- -",
        "0:-/0/- 1:2/1/0 4:2/2/1",
    ),
    (
        "1>3@4 4>5@1 2>3@3 5>5@3 0>4@4 3>4@2 3>2@4 2>2@3 0>5@5",
        "[2]",
        "both",
        "- -",
        "2:-/0/- 3:3/1/2 1:4/2/3",
    ),
    (
        "1>0@4 1>0@3 1>1@2 0>1@2 1>2@1 0>2@1 0>2@3 1>0@1",
        "[1, 2]",
        "in",
        "- -",
        "1:-/0/- 2:-/0/- 0:1/1/2",
    ),
    (
        "0>2@1 3>0@3 2>2@4 1>1@5 2>0@5 0>1@4 2>1@1 0>0@5 3>3@1 2>1@4",
        "[0]",
        "out",
        "- 3",
        "0:-/0/- 2:1/1/0 1:1/2/2",
    ),
    (
        "3>1@5 3>3@3 2>3@3 1>2@4 3>3@3 0>3@3 1>3@5 2>3@1",
        "[0, 2]",
        "both",
        "- -",
        "0:-/0/- 2:-/0/- 3:1/1/2 1:4/1/2",
    ),
    (
        "0>0@5 2>1@1 1>0@3 0>1@3 2>1@2 1>1@3 2>1@4 2>0@1 1>0@3",
        "[1]",
        "in",
        "- 3",
        "1:-/0/- 2:1/1/1 0:3/1/1",
    ),
    (
        "3>4@4 0>2@2 1>5@3 4>5@2 2>3@4",
        "[1, 2]",
        "out",
        "- 3",
        "1:-/0/- 2:-/0/- 5:3/1/1",
    ),
    (
        "3>1@2 1>3@3 0>3@2 2>3@4 2>3@1 0>3@4 1>2@1 3>0@2 0>3@5",
        "[0]",
        "both",
        "- -",
        "0:-/0/- 3:2/1/0 1:2/2/3 2:4/2/3",
    ),
    (
        "0>4@1 0>3@2 3>3@2 3>3@4 4>1@4 4>0@3 4>2@1 0>2@5",
        "[1, 2]",
        "in",
        "- -",
        "1:-/0/- 2:-/0/- 4:1/1/2 0:1/2/4",
    ),
    (
        "1>4@1 2>3@1 0>1@2 2>4@5 4>4@2",
        "[1, 2]",
        "out",
        "- 3",
        "1:-/0/- 2:-/0/- 3:1/1/2 4:1/1/1",
    ),
    (
        "1>3@1 2>4@2 0>2@4 4>2@3 2>1@1 2>3@2",
        "[3]",
        "both",
        "- 3",
        "3:-/0/- 1:1/1/3 2:1/2/1 4:2/3/2",
    ),
    (
        "2>0@4 4>4@5 0>2@5 4>1@5 0>3@2 2>3@5 0>4@5 2>2@4 1>0@2 4>2@5",
        "[3, 4]",
        "in",
        "- -",
        "3:-/0/- 4:-/0/- 0:2/1/3 1:2/2/0 2:4/2/0",
    ),
    (
        "1>2@4 0>0@3 2>1@4 0>0@5 2>0@2 0>0@2",
        "[1, 2]",
        "out",
        "- -",
        "1:-/0/- 2:-/0/- 0:2/1/2",
    ),
    (
        "4>1@1 0>4@4 1>2@3 5>3@3 3>0@4",
        "[3]",
        "both",
        "2 4",
        "3:2/0/- 5:3/1/3 0:4/1/3 4:4/2/0",
    ),
    (
        "0>1@4 2>2@1 1>2@2 0>2@4 2>2@2 2>2@3 0>1@2 1>2@5",
        "[1, 2]",
        "in",
        "- -",
        "1:-/0/- 2:-/0/- 0:2/1/1",
    ),
    (
        "1>1@4 2>1@1 0>1@2 2>0@4 0>1@3 1>0@2 2>1@2 0>2@2 2>2@5",
        "[0]",
        "out",
        "2 -",
        "0:2/0/- 1:2/1/0 2:2/1/0",
    ),
    (
        "3>1@1 2>1@4 1>2@4 2>1@1 0>0@2 0>1@2 1>3@2 1>0@3 3>3@3",
        "[0]",
        "both",
        "- -",
        "0:-/0/- 1:2/1/0 3:2/2/1 2:4/2/1",
    ),
    (
        "1>1@2 1>2@2 1>2@4 1>0@3 0>1@4 1>1@1 0>0@3 0>2@2 2>1@3 2>2@4",
        "[0]",
        "in",
        "2 4",
        "0:2/0/- 1:3/1/0 2:3/2/1",
    ),
];

/// Rows `from>to@departs-arrives` (nodes 0 to 5); source, target and
/// min_transfer; direction; start and end; and the path, as
/// `from>to#edge@departure-arrival`.
const PATHS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "4>0@5-5 0>4@3-3 0>3@1-3 2>5@7-9 1>3@3-4 0>4@3-4 0>0@7-9 1>3@4-7 4>5@5-6",
        "0 5 2",
        "out",
        "2 -",
        "0>4#1@3-3 4>5#8@5-6",
    ),
    (
        "2>1@3-4 0>3@2-2 2>1@5-8 1>3@1-3 3>1@7-10 1>3@3-3 0>3@2-2 3>0@1-4",
        "0 2 1",
        "both",
        "- -",
        "0>3#1@2-2 3>1#5@3-3 1>2#2@5-8",
    ),
    (
        "4>1@7-9 0>0@5-8 2>3@6-8 4>1@6-9 1>3@7-10 3>3@3-3 0>4@1-3 1>0@3-5 4>2@5-6",
        "0 4 2",
        "in",
        "- -",
        "0>1#7@3-5 1>4#0@7-9",
    ),
    (
        "4>3@3-3 2>0@2-5 0>0@3-3 0>4@5-8 3>2@3-4 2>0@1-1 4>0@2-2 0>2@2-5 2>0@3-5 0>4@3-3",
        "0 2 0",
        "out",
        "2 -",
        "0>4#9@3-3 4>3#0@3-3 3>2#4@3-4",
    ),
    (
        "4>0@1-3 2>0@1-2 2>4@4-5 4>1@4-7 0>0@6-8 4>1@3-6 3>4@4-5 2>0@2-2 1>3@6-9 4>0@2-5",
        "0 3 0",
        "both",
        "- -",
        "0>4#0@1-3 4>3#6@4-5",
    ),
    (
        "5>5@6-7 2>5@2-4 1>2@4-4 0>0@7-10 0>1@5-6 2>0@1-1 5>1@7-7",
        "0 5 0",
        "in",
        "- -",
        "0>2#5@1-1 2>1#2@4-4 1>5#6@7-7",
    ),
    (
        "0>5@5-5 0>4@7-7 4>5@3-6 2>5@5-5 2>0@5-6 1>3@3-6 4>5@4-5 4>4@2-5 3>5@4-5 2>4@6-8 5>3@6-6",
        "0 3 0",
        "out",
        "2 -",
        "0>5#0@5-5 5>3#10@6-6",
    ),
    (
        "3>2@3-6 3>1@1-4 2>0@1-1 0>3@6-9 2>0@2-4 0>2@2-4 1>3@6-9",
        "0 1 0",
        "both",
        "- -",
        "0>2#2@1-1 2>3#0@3-6 3>1#6@6-9",
    ),
    (
        "2>1@7-9 1>2@5-7 2>3@7-9 1>0@4-4 1>2@2-3 3>3@1-1 0>2@6-8 3>2@7-7",
        "0 2 0",
        "in",
        "2 -",
        "0>1#3@4-4 1>2#0@7-9",
    ),
    (
        "1>4@5-5 2>5@6-9 2>1@3-3 0>1@2-2 2>0@6-6 4>2@7-8 2>5@4-6 3>5@7-8 0>5@7-10 0>4@5-7 1>4@2-2",
        "0 2 0",
        "out",
        "2 -",
        "0>1#3@2-2 1>4#10@2-2 4>2#5@7-8",
    ),
    (
        "2>1@5-5 2>2@1-4 1>1@6-9 1>1@1-2 2>3@1-2 1>0@4-4 1>2@6-9 2>1@5-5",
        "0 2 2",
        "both",
        "- -",
        "0>1#5@4-4 1>2#6@6-9",
    ),
    (
        "4>1@3-3 3>2@4-5 2>3@1-1 1>2@5-8 4>1@1-2 2>4@4-6 0>4@1-3 1>0@1-1",
        "0 2 0",
        "in",
        "- -",
        "0>1#7@1-1 1>4#4@1-2 4>2#5@4-6",
    ),
    (
        "0>0@3-3 1>5@6-8 3>0@6-6 2>4@6-9 3>4@3-5 1>2@1-2 4>5@7-7 0>4@7-7 3>5@4-6 5>0@1-4 4>5@2-2",
        "0 5 0",
        "out",
        "2 -",
        "0>4#7@7-7 4>5#6@7-7",
    ),
    (
        "2>4@7-7 4>2@1-1 1>2@2-2 1>3@2-3 3>2@5-5 2>3@6-6 3>2@5-5 2>4@2-2 0>3@5-5 1>0@5-5",
        "0 4 0",
        "both",
        "- -",
        "0>3#8@5-5 3>2#4@5-5 2>4#0@7-7",
    ),
    (
        "4>2@2-3 4>4@2-5 3>0@2-2 1>3@6-8 1>1@6-7 0>0@4-5 3>4@6-6",
        "0 1 0",
        "in",
        "- -",
        "0>3#2@2-2 3>1#3@6-8",
    ),
    (
        "1>2@6-7 3>1@2-3 2>1@5-8 1>4@3-5 4>2@5-7 5>0@5-7 4>2@3-4 5>0@1-1 5>4@2-3 0>4@2-2 1>0@7-9",
        "0 1 0",
        "out",
        "- -",
        "0>4#9@2-2 4>2#6@3-4 2>1#2@5-8",
    ),
    (
        "4>0@4-5 1>4@6-6 3>2@3-4 5>4@5-6 0>1@1-4 0>1@6-6 4>1@3-4 4>0@2-2 2>4@4-7",
        "0 5 2",
        "both",
        "- 8",
        "0>4#7@2-2 4>5#3@5-6",
    ),
    (
        "3>1@4-4 0>2@2-3 1>2@2-3 2>0@2-2 2>1@3-5 0>3@1-1 3>1@7-8 0>3@4-4 2>1@6-9 2>0@7-8",
        "0 3 0",
        "in",
        "2 -",
        "0>2#3@2-2 2>1#2@2-3 1>3#0@4-4",
    ),
    (
        "3>1@1-4 0>3@1-1 3>2@4-5 3>1@3-4 2>3@1-2 0>3@3-5 0>1@4-7",
        "0 2 0",
        "out",
        "- 8",
        "0>3#1@1-1 3>2#2@4-5",
    ),
    (
        "2>2@3-6 1>1@5-5 3>2@3-3 1>2@3-3 3>0@1-1 0>1@7-9 0>1@1-4 3>0@1-1 1>3@5-8 3>2@3-3",
        "0 1 0",
        "both",
        "- -",
        "0>3#4@1-1 3>2#2@3-3 2>1#3@3-3",
    ),
    (
        "0>0@6-8 3>3@1-4 4>0@7-10 2>0@3-4 1>2@6-9 4>3@5-6 2>4@7-7 3>2@7-9 1>0@4-5 1>4@1-2 3>1@5-5",
        "0 4 0",
        "in",
        "- 8",
        "0>1#8@4-5 1>3#10@5-5 3>4#5@5-6",
    ),
    (
        "1>2@6-6 0>0@3-6 4>1@6-7 0>2@4-7 4>0@6-9 4>0@4-4 2>0@7-7 1>2@2-3 3>0@5-5 2>3@6-7 0>1@3-4",
        "0 3 0",
        "out",
        "2 -",
        "0>1#10@3-4 1>2#0@6-6 2>3#9@6-7",
    ),
    (
        "1>3@2-2 3>3@4-6 4>2@3-4 0>3@6-8 3>0@5-5 4>3@1-2 2>3@7-7 1>3@2-3",
        "0 2 0",
        "both",
        "- -",
        "0>3#4@5-5 3>2#6@7-7",
    ),
    (
        "3>3@6-6 0>4@1-1 0>3@1-1 2>4@7-7 3>2@2-4 0>2@7-9 4>1@1-2 1>0@6-6 1>4@4-4",
        "0 4 0",
        "in",
        "2 -",
        "",
    ),
];

/// Defines graph `name` over the rows of `sql`, and the nodes 0 to 5 or, with
/// `nodes` false, the rows' ends.
fn define(ctx: &SessionContext, name: &str, table: &str, nodes: bool) {
    registry_of(ctx).put(GraphDef {
        name: name.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: nodes.then(|| VertexTable::new(TableReference::bare("six"), "id")),
    });
}

async fn run(ctx: &SessionContext, sql: &str) {
    ctx.sql(sql).await.unwrap().collect().await.unwrap();
}

/// `transfers`: money moved between accounts, with the day in several types.
/// a -> b on day 3, b -> c on day 1 (too early) and day 5, c -> d and d -> e
/// on day 5 too, listed against the path, e -> f on day 4.
///
/// `lines`: trains with a departure and an arrival.
async fn session() -> SessionContext {
    let ctx = new_session();
    run(
        &ctx,
        "CREATE VIEW six AS SELECT value AS id FROM range(0, 6)",
    )
    .await;
    run(
        &ctx,
        "CREATE VIEW transfer_rows AS SELECT *, DATE '2024-01-01' + CAST(day - 1 AS INT) AS date, \
         arrow_cast(1700000000000000000 + day, 'Timestamp(Nanosecond, None)') AS ns, \
         arrow_cast(day * 0.5, 'Float32') AS half, CAST(day AS DECIMAL(9, 2)) AS dec, \
         CAST(day AS VARCHAR) AS text, CASE WHEN day <> 1 THEN day END AS gap \
         FROM (VALUES ('d', 'e', 5), ('c', 'd', 5), ('b', 'c', 5), ('b', 'c', 1), ('a', 'b', 3), \
         ('e', 'f', 4)) AS t(src, dst, day)",
    )
    .await;
    define(&ctx, "transfers", "transfer_rows", false);
    run(
        &ctx,
        "CREATE VIEW line_rows AS SELECT src, dst, \
         CAST('2024-01-01 ' || dep AS TIMESTAMP) AS dep, \
         CAST('2024-01-01 ' || arr AS TIMESTAMP) AS arr, \
         CAST(dep AS TIME) AS dep_time, CAST(arr AS TIME) AS arr_time FROM (VALUES \
         ('York', 'Leeds', '09:00:00', '09:25:00'), \
         ('York', 'Leeds', '09:10:00', '09:20:00'), \
         ('Leeds', 'Hull', '09:25:00', '10:30:00'), \
         ('Leeds', 'Hull', '09:40:00', '10:40:00'), \
         ('York', 'Hull', '09:30:00', '10:50:00')) AS t(src, dst, dep, arr)",
    )
    .await;
    define(&ctx, "lines", "line_rows", false);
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

/// The two halves of `start end` as arguments, each bound `-` left out and
/// the others written by `bound`.
fn window(text: &str, bound: impl Fn(&str) -> String) -> String {
    let (start, end) = text.split_once(' ').unwrap();
    [("start", start), ("end", end)]
        .into_iter()
        .filter(|(_, b)| *b != "-")
        .map(|(name, b)| format!(", {name} => {}", bound(b)))
        .collect()
}

/// A case's rows as a view `case_rows` and a graph `g` over the nodes 0 to 5.
async fn case(ctx: &SessionContext, edges: &str) {
    let values: Vec<String> = edges
        .split(' ')
        .map(|row| {
            let (ends, times) = row.split_once('@').unwrap();
            let (src, dst) = ends.split_once('>').unwrap();
            let (dep, arr) = times.split_once('-').unwrap_or((times, times));
            format!("({src}, {dst}, {dep}, {arr})")
        })
        .collect();
    run(
        ctx,
        &format!(
            "CREATE OR REPLACE VIEW case_rows AS SELECT * FROM (VALUES {}) AS t(src, dst, t, u)",
            values.join(", ")
        ),
    )
    .await;
    define(ctx, "g", "case_rows", true);
}

/// A time `x` in another type, and that type's value `x` as an integer again.
type Type = (&'static str, &'static str);

/// Integers, floats either side of 0, dates, timestamps a nanosecond apart
/// (which an `f64` would not tell apart), and times of day.
const TYPES: [Type; 5] = [
    ("CAST({x} AS BIGINT)", "{x}"),
    ("{x} * 0.5 - 2.0", "CAST(({x} + 2.0) * 2.0 AS BIGINT)"),
    (
        "CAST(CAST(19700 + {x} AS INT) AS DATE)",
        "arrow_cast({x}, 'Int32') - 19700",
    ),
    (
        "arrow_cast(1700000000000000000 + {x}, 'Timestamp(Nanosecond, None)')",
        "arrow_cast({x}, 'Int64') - 1700000000000000000",
    ),
    (
        "arrow_cast(arrow_cast({x}, 'Int64'), 'Time64(Microsecond)')",
        "arrow_cast({x}, 'Int64')",
    ),
];

#[tokio::test]
async fn reach_is_the_exhaustive_reference() {
    let ctx = session().await;
    for &(edges, seeds, direction, bounds, want) in REACH {
        case(&ctx, edges).await;
        let want: Vec<String> = want
            .split(' ')
            .map(|row| row.replace([':', '/'], " "))
            .collect();
        for (to, from) in TYPES {
            let time = to.replace("{x}", "t");
            let window = window(bounds, |b| to.replace("{x}", b));
            let back = from.replace("{x}", "arrival");
            let sql = format!(
                "SELECT id, {back}, hops, predecessor FROM temporal_reach(g, seeds => {seeds}, \
                 time => {time}, direction => '{direction}'{window})"
            );
            assert_eq!(rows(&ctx, &sql).await, want, "{edges}: {sql}");
        }
    }
}

#[tokio::test]
async fn earliest_arrival_is_the_exhaustive_reference() {
    let ctx = session().await;
    for &(edges, ends, direction, bounds, want) in PATHS {
        case(&ctx, edges).await;
        let ends: Vec<&str> = ends.split(' ').collect();
        let want: Vec<&str> = want.split_whitespace().collect();
        for (i, (to, from)) in TYPES.into_iter().enumerate() {
            let (departs, arrives) = (to.replace("{x}", "t"), to.replace("{x}", "u"));
            let window = window(bounds, |b| to.replace("{x}", b));
            let (departure, arrival) = (
                from.replace("{x}", "departure"),
                from.replace("{x}", "arrival"),
            );
            let wait = match (i, ends[2]) {
                (1, w) => format!("{w} * 0.5"),
                (2, w) => format!("INTERVAL '{w} days'"),
                (3, w) => format!("INTERVAL '{w} nanoseconds'"),
                (4, w) => format!("INTERVAL '{w} microseconds'"),
                (_, w) => w.to_string(),
            };
            let sql = format!(
                "SELECT src || '>' || dst || '#' || edge || '@' || ({departure}) || '-' || \
                 ({arrival}) FROM earliest_arrival(g, source => {}, target => {}, departs => \
                 {departs}, arrives => {arrives}, min_transfer => {wait}, direction => \
                 '{direction}'{window})",
                ends[0], ends[1]
            );
            assert_eq!(rows(&ctx, &sql).await, want, "{edges}: {sql}");
        }
    }
}

/// The edge at day 5 out of b, those after it at the same time, in an order
/// opposite to the table's; and none back to day 4.
#[tokio::test]
async fn equal_times_chain_whatever_the_order_of_the_rows() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM temporal_reach(transfers, seeds => 'a', time => day)"
        )
        .await,
        ["a - 0 -", "b 3 1 a", "c 5 2 b", "d 5 3 c", "e 5 4 d"]
    );
    let path = "SELECT * FROM earliest_arrival(transfers, source => 'a', target => 'e', \
                time => day";
    assert_eq!(
        rows(&ctx, &format!("{path})")).await,
        ["a b 4 0 3 3", "b c 2 1 5 5", "c d 1 2 5 5", "d e 0 3 5 5"]
    );
    // A wait between edges breaks the ties.
    let waiting = format!("{path}, min_transfer => 1)");
    assert_eq!(rows(&ctx, &waiting).await, [""; 0]);
    let waiting = waiting.replace("'e'", "'c'").replace("=> 1)", "=> 1.5)");
    assert_eq!(rows(&ctx, &waiting).await, ["a b 4 0 3 3", "b c 2 1 5 5"]);
}

#[tokio::test]
async fn an_arrival_is_of_the_type_of_the_times() {
    let ctx = session().await;
    for (time, want) in [
        ("day", "Int64 5"),
        ("arrow_cast(day, 'UInt8')", "UInt8 5"),
        ("arrow_cast(day, 'UInt64')", "UInt64 5"),
        ("half", "Float32 2.5"),
        ("dec", "Float64 5.0"),
        (
            "arrow_cast(TIME '00:00:05', 'Time32(Second)')",
            "Time64(µs) 00:00:05",
        ),
        ("-1.5 * day", "Float64 -6.0"),
        ("date", "Date32 2024-01-05"),
        ("ns", "Timestamp(ns) 2023-11-14T22:13:20.000000005"),
        (
            "arrow_cast(date, 'Timestamp(Second, Some(\"+01:00\"))')",
            "Timestamp(s, \"+01:00\") 2024-01-05T00:00:00+01:00",
        ),
    ] {
        let sql = format!(
            "SELECT arrow_typeof(arrival), arrival FROM temporal_reach(transfers, seeds => 'b', \
             time => {time}) ORDER BY arrival DESC NULLS LAST LIMIT 1"
        );
        assert_eq!(rows(&ctx, &sql).await, [want], "{time}");
    }
}

/// Both bounds are inclusive, a string is read as the times' type, and a
/// bound between two dates is the nearer one inside.
#[tokio::test]
async fn the_window_bounds_the_edges_used() {
    let ctx = session().await;
    let reached = |time: &str, bounds: &str| {
        format!(
            "SELECT string_agg(id, '' ORDER BY id) FROM temporal_reach(transfers, seeds => \
             ['a', 'b'], time => {time}, {bounds})"
        )
    };
    for (time, bounds, want) in [
        ("day", "start => 1, end => 1", "abc"),
        ("day", "start => 1.5, end => 4.9", "ab"),
        ("day", "start => 6", "ab"),
        ("day", "start => 4, end => 2", "ab"),
        ("day", "start => 2 + 3", "abcde"),
        ("day", "start => NULL, end => NULL", "abcde"),
        ("half", "end => 0.5", "abc"),
        ("date", "start => '2024-01-05'", "abcde"),
        (
            "date",
            "start => DATE '2024-01-05' + INTERVAL '1 day'",
            "ab",
        ),
        ("date", "start => TIMESTAMP '2024-01-05 09:00:00'", "ab"),
        ("date", "end => TIMESTAMP '2024-01-05 09:00:00'", "abcde"),
        ("CAST(date AS TIMESTAMP)", "end => '2024-01-05'", "abcde"),
        (
            "CAST(date AS TIMESTAMP)",
            "end => '2024-01-04 23:59:59'",
            "abc",
        ),
    ] {
        let sql = reached(time, bounds);
        assert_eq!(rows(&ctx, &sql).await, [want], "{sql}");
    }
    // A seed is reached at the start.
    let sql = "SELECT * FROM temporal_reach(transfers, seeds => 'f', time => date, \
               start => '2024-02-29')";
    assert_eq!(rows(&ctx, sql).await, ["f 2024-02-29 0 -"]);
}

/// The first train to reach Hull connects with a train that arrives as it
/// leaves; with ten minutes to change, the next; with half an hour, the
/// direct one.
#[tokio::test]
async fn edges_with_a_duration() {
    let ctx = session().await;
    let trip = |args: &str| {
        format!(
            "SELECT src, dst, edge, step, CAST(departure AS TIME), CAST(arrival AS TIME) FROM \
             earliest_arrival(lines, source => 'York', target => 'Hull'{args})"
        )
    };
    let at = ", departs => dep, arrives => arr";
    let first = [
        "York Leeds 1 0 09:10:00 09:20:00",
        "Leeds Hull 2 1 09:25:00 10:30:00",
    ];
    assert_eq!(rows(&ctx, &trip(at)).await, first);
    let change = |wait: &str| trip(&format!("{at}, min_transfer => INTERVAL '{wait}'"));
    assert_eq!(rows(&ctx, &change("5 minutes")).await, first);
    assert_eq!(
        rows(&ctx, &change("10 minutes")).await,
        [
            "York Leeds 1 0 09:10:00 09:20:00",
            "Leeds Hull 3 1 09:40:00 10:40:00"
        ]
    );
    let direct = ["York Hull 4 0 09:30:00 10:50:00"];
    assert_eq!(rows(&ctx, &change("30 minutes")).await, direct);
    let late = trip(&format!("{at}, start => TIMESTAMP '2024-01-01 09:15:00'"));
    assert_eq!(rows(&ctx, &late).await, direct);
    let early = trip(&format!("{at}, end => '2024-01-01 10:29:59'"));
    assert_eq!(rows(&ctx, &early).await, [""; 0]);
    // Times of day, and departures and arrivals of two types.
    assert_eq!(
        rows(&ctx, &trip(", departs => dep_time, arrives => arr_time")).await,
        first
    );
    let seconds = "arrow_cast(arr, 'Timestamp(Second, None)')";
    let mixed = trip(&format!(", departs => dep, arrives => {seconds}"));
    assert_eq!(rows(&ctx, &mixed).await, first);
}

#[tokio::test]
async fn exclusions_queries_and_directions() {
    let ctx = session().await;
    let ids = |args: &str| {
        format!(
            "SELECT string_agg(id, '' ORDER BY id) FROM temporal_reach(transfers, time => day, \
             {args})"
        )
    };
    for (args, want) in [
        ("seeds => 'a', exclude => ['d']", "abc"),
        ("seeds => ['a', 'd'], exclude => ['d']", "abc"),
        ("seeds => 'a', exclude_edges => (SELECT 'c', 'd')", "abc"),
        // Of the ids of a query, the nodes.
        (
            "seeds => (SELECT * FROM (VALUES ('c'), ('nobody')) AS t(id))",
            "cde",
        ),
        // Backwards along the edges, and times still never decrease.
        ("seeds => 'c', direction => 'in'", "abc"),
        ("seeds => 'e', direction => 'both', start => 5", "bcde"),
    ] {
        assert_eq!(rows(&ctx, &ids(args)).await, [want], "{args}");
    }
    // Backwards in time too: whose money e's may be.
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, -arrival, hops FROM temporal_reach(transfers, seeds => 'e', time => -day, \
             direction => 'in')"
        )
        .await,
        ["e - 0", "d 5 1", "c 5 2", "b 5 3", "a 3 4"]
    );
    for sql in [
        "SELECT * FROM earliest_arrival(transfers, source => 'a', target => 'a', time => day)",
        "SELECT * FROM earliest_arrival(transfers, source => 'a', target => 'f', time => day)",
        "SELECT * FROM earliest_arrival(transfers, source => (SELECT 'x'), target => 'a', time \
         => day)",
        "SELECT * FROM earliest_arrival(transfers, source => 'a', target => 'c', time => day, \
         exclude => ['b'])",
    ] {
        assert_eq!(rows(&ctx, sql).await, [""; 0], "{sql}");
    }
}

#[tokio::test]
async fn bad_arguments_are_explained() {
    let ctx = session().await;
    let reach = "temporal_reach(transfers, seeds => 'a'";
    let path = "earliest_arrival(transfers, source => 'a', target => 'b'";
    for (call, want) in [
        (
            format!("{reach})"),
            "temporal_reach() needs 'time': temporal_reach(<graph>, seeds => [<id>, ...], time => \
             <column>, start => NULL, end => NULL, direction => 'out')",
        ),
        (
            format!("{path})"),
            "earliest_arrival() needs the edges' times: 'time', or 'departs' and 'arrives' for \
             edges that take time to cross",
        ),
        (
            format!("{path}, departs => day)"),
            "earliest_arrival() needs the edges' times: 'time', or 'departs' and 'arrives' for \
             edges that take time to cross; got 'departs'",
        ),
        (
            format!("{path}, departs => day, arrives => date)"),
            "earliest_arrival(): 'departs' is of type Int64 and 'arrives' of type Date32, which \
             do not compare",
        ),
        (
            format!("{path}, departs => day, arrives => 4)"),
            "earliest_arrival(): an edge must not arrive before it departs, as row 0 of the edge \
             table (from 0) does",
        ),
        (
            format!("{path}, time => day, min_transfer => -1)"),
            "earliest_arrival(min_transfer => -1) must be at least 0",
        ),
        (
            format!("{path}, time => date, min_transfer => 2)"),
            "earliest_arrival(min_transfer => 2) must be an interval, such as INTERVAL '30 \
             minutes', as the edges' times are of type Date32; got a value of type Int64",
        ),
        (
            format!("{reach}, time => text)"),
            "temporal_reach(time => text): a time must be a number, a date, a timestamp or a time \
             of day; the expression is of type Utf8View (CAST it, such as CAST(text AS TIMESTAMP))",
        ),
        (
            format!("{reach}, time => gap)"),
            "time expression produced a null value; times must be non-null",
        ),
        (
            format!("{reach}, time => day, start => '2024-01-01')"),
            "temporal_reach(start => '2024-01-01') must be a number, as the edges' times are of \
             type Int64; got a value of type Utf8",
        ),
        (
            format!("{reach}, time => day, end => day)"),
            "temporal_reach(end => day) must be a constant: ",
        ),
        (
            format!("{reach}, time => date, start => now())"),
            "temporal_reach(start => now()) must be a constant",
        ),
        (
            format!("{reach}, time => day, until => 4)"),
            "temporal_reach() has no parameter 'until'; did you mean 'end'?",
        ),
    ] {
        let got = error(&ctx, &format!("SELECT * FROM {call}")).await;
        let starts = want.ends_with(": ") || want.ends_with('?');
        assert!(
            got == want || (starts && got.starts_with(want)),
            "{call}: {got}"
        );
    }
    let plan = rows(
        &ctx,
        "EXPLAIN SELECT * FROM earliest_arrival(transfers, source => 'a', target => 'b', time => \
         date, start => DATE '2024-01-02', direction => 'both')",
    )
    .await
    .join("\n");
    assert!(
        plan.contains(
            "earliest_arrival(source => 'a', target => 'b', time => date, start => DATE \
             '2024-01-02', direction => 'both')"
        ),
        "{plan}"
    );
}

/// The times are kept on the index and stored with it, as weights are, and
/// apart from the same column read as a weight.
#[tokio::test]
async fn times_are_stored_with_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("edges.csv");
    std::fs::write(
        &csv,
        "src,dst,t\n1,2,1700000000000000003\n2,3,1700000000000000004\n2,3,1\n",
    )
    .unwrap();
    let open = |path: &Path| {
        let (db, csv) = (path.join("t.ursa"), csv.clone());
        async move {
            let ctx = new_session();
            let db = Database::open(&db, &OpenOptions::default()).unwrap();
            database::slot(&ctx.state()).set(Arc::new(db)).unwrap();
            run(
                &ctx,
                &format!("CREATE VIEW edges AS SELECT * FROM '{}'", csv.display()),
            )
            .await;
            define(&ctx, "g", "edges", false);
            ctx
        }
    };
    let times = "SELECT id, arrival FROM temporal_reach(g, seeds => 1, time => t)";
    let weights = "SELECT id, distance FROM distances(g, source => 1, weight => t) ORDER BY id";
    let want = ["1 -", "2 1700000000000000003", "3 1700000000000000004"];
    let far = ["1 0.0", "2 1.7e18", "3 1.7e18"];
    for builds in [1, 0] {
        let ctx = open(dir.path()).await;
        assert_eq!(rows(&ctx, times).await, want);
        assert_eq!(rows(&ctx, weights).await, far);
        assert_eq!(rows(&ctx, times).await, want);
        assert_eq!(index_builds(&ctx), builds);
        database::flush(&ctx.state());
    }
}
