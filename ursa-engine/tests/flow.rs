//! Maximum flow, its flow per edge and minimum cut in SQL (URSA-130),
//! against NetworkX.
//!
//! Every expected value is a literal produced by NetworkX 3.7 on the same
//! rows, as its comment says: `nx.maximum_flow_value` and `nx.minimum_cut`
//! over `G = nx.DiGraph(rows)` or `U = nx.Graph(rows)`, with `capacity` 1 on
//! every edge where the call gives none. The cut rows are the edges from
//! `minimum_cut`'s first set to its second.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// A graph `name` over the rows `edges` (a `VALUES` list of `(src, dst)`),
/// with the vertex table `nodes` (a `VALUES` list of ids) if given.
async fn graph(ctx: &SessionContext, name: &str, edges: &str, nodes: Option<&str>) {
    let view = format!("{name}_edges");
    ctx.sql(&format!(
        "CREATE VIEW {view} AS SELECT * FROM (VALUES {edges}) AS t(src, dst)"
    ))
    .await
    .unwrap();
    let vertices = match nodes {
        Some(nodes) => {
            let table = format!("{name}_nodes");
            ctx.sql(&format!(
                "CREATE VIEW {table} AS SELECT * FROM (VALUES {nodes}) AS t(id)"
            ))
            .await
            .unwrap();
            Some(VertexTable::new(TableReference::bare(table), "id"))
        }
        None => None,
    };
    registry_of(ctx).put(GraphDef {
        name: name.into(),
        edges: EdgeTable::new(TableReference::bare(view), "src", "dst"),
        vertices,
    });
}

async fn karate() -> SessionContext {
    let ctx = new_session();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    ctx.sql(&format!(
        "CREATE VIEW ties AS SELECT * FROM '{}'",
        path.display()
    ))
    .await
    .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "karate".into(),
        edges: EdgeTable::new(TableReference::bare("ties"), "src", "dst"),
        vertices: None,
    });
    ctx
}

/// Airports with string ids: the triangle JFK-LHR-CDG (rows both ways but
/// one), DUB off LHR (a row each way) and SNN off DUB (one row), NCE off
/// CDG by two rows the same way (two airlines) and a self-loop, a second
/// component SYD-MEL-ADL, and XYZ, on no edge, from the vertex table.
const AIRPORTS: &str = "('JFK', 'LHR'), ('LHR', 'JFK'), ('LHR', 'CDG'), ('CDG', 'LHR'), \
     ('CDG', 'JFK'), ('LHR', 'DUB'), ('DUB', 'LHR'), ('DUB', 'SNN'), ('CDG', 'NCE'), \
     ('CDG', 'NCE'), ('NCE', 'NCE'), ('SYD', 'MEL'), ('MEL', 'SYD'), ('MEL', 'ADL')";
const AIRPORT_IDS: &str = "('JFK'), ('LHR'), ('CDG'), ('DUB'), ('SNN'), ('NCE'), ('SYD'), \
     ('MEL'), ('ADL'), ('XYZ')";

async fn airports() -> SessionContext {
    let ctx = new_session();
    graph(&ctx, "air", AIRPORTS, Some(AIRPORT_IDS)).await;
    ctx
}

async fn table(ctx: &SessionContext, sql: &str) -> String {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    pretty_format_batches(&batches).unwrap().to_string()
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

#[tokio::test]
async fn karate_matches_networkx() {
    let ctx = karate().await;
    // nx.maximum_flow_value(U, 0, 33) == 10 with capacity 1 per edge: ten
    // paths with no edge in common.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM max_flow(karate, source => 0, target => 33, direction => 'both')"
        )
        .await,
        "\
+----------+
| max_flow |
+----------+
| 10.0     |
+----------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge FROM min_cut(karate, source => 0, target => 33, \
             direction => 'both')"
        )
        .await,
        "\
+-----+-----+------+
| src | dst | edge |
+-----+-----+------+
| 0   | 8   | 7    |
| 0   | 31  | 15   |
| 1   | 30  | 23   |
| 2   | 8   | 26   |
| 2   | 27  | 29   |
| 2   | 28  | 30   |
| 2   | 32  | 31   |
| 9   | 33  | 44   |
| 13  | 33  | 45   |
| 19  | 33  | 52   |
+-----+-----+------+"
    );
    // Along the stored rows only, nx.maximum_flow_value(G, 0, 33) == 6.
    assert_eq!(
        table(
            &ctx,
            "SELECT m.max_flow, c.n, c.total FROM max_flow(karate, source => 0, target => 33) m, \
             (SELECT count(*) AS n, sum(capacity) AS total \
              FROM min_cut(karate, source => 0, target => 33)) c"
        )
        .await,
        "\
+----------+---+-------+
| max_flow | n | total |
+----------+---+-------+
| 6.0      | 6 | 6.0   |
+----------+---+-------+"
    );
    // nx.minimum_cut(G, 0, 33): rows 0, 1, 7, 15, 45 and 52 cross it.
    assert_eq!(
        table(
            &ctx,
            "SELECT string_agg(CAST(edge AS VARCHAR), ', ' ORDER BY edge) AS edges \
             FROM min_cut(karate, source => 0, target => 33)"
        )
        .await,
        "\
+---------------------+
| edges               |
+---------------------+
| 0, 1, 7, 15, 45, 52 |
+---------------------+"
    );
}

/// CLRS figure 26.1: s=0, t=5, max flow 23, cut {0, 1, 2, 4} | {3, 5}.
async fn clrs() -> SessionContext {
    let ctx = new_session();
    ctx.sql(
        "CREATE VIEW net AS SELECT * FROM (VALUES (0, 1, 16), (0, 2, 13), (1, 3, 12), \
         (2, 1, 4), (2, 4, 14), (3, 2, 9), (3, 5, 20), (4, 3, 7), (4, 5, 4)) AS t(src, dst, seats)",
    )
    .await
    .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "net".into(),
        edges: EdgeTable::new(TableReference::bare("net"), "src", "dst"),
        vertices: None,
    });
    ctx
}

#[tokio::test]
async fn capacities_from_an_expression() {
    let ctx = clrs().await;
    // nx.minimum_cut(G, 0, 5, capacity='seats') == (23, ({0, 1, 2, 4}, {3, 5})).
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM max_flow(net, source => 0, target => 5, capacity => seats)"
        )
        .await,
        "\
+----------+
| max_flow |
+----------+
| 23.0     |
+----------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM min_cut(net, source => 0, target => 5, capacity => seats)"
        )
        .await,
        "\
+-----+-----+------+----------+
| src | dst | edge | capacity |
+-----+-----+------+----------+
| 1   | 3   | 2    | 12.0     |
| 4   | 3   | 7    | 7.0      |
| 4   | 5   | 8    | 4.0      |
+-----+-----+------+----------+"
    );
    // Halving every capacity halves the flow; 'in' sends it back from 5 to 0.
    assert_eq!(
        table(
            &ctx,
            "SELECT a.max_flow AS half, b.max_flow AS back \
             FROM max_flow(net, source => 0, target => 5, capacity => seats / 2.0) a, \
             max_flow(net, source => 5, target => 0, capacity => seats, direction => 'in') b"
        )
        .await,
        "\
+------+------+
| half | back |
+------+------+
| 11.5 | 23.0 |
+------+------+"
    );
}

#[tokio::test]
async fn unit_capacities_parallel_rows_and_missing_ids() {
    let ctx = airports().await;
    // Two CDG -> NCE rows are two paths; LHR has one row to CDG.
    assert_eq!(
        table(
            &ctx,
            "SELECT a.max_flow AS cdg_nce, b.max_flow AS lhr_nce, c.max_flow AS syd_jfk \
             FROM max_flow(air, source => 'CDG', target => 'NCE') a, \
             max_flow(air, source => 'LHR', target => 'NCE') b, \
             max_flow(air, source => 'SYD', target => 'JFK') c"
        )
        .await,
        "\
+---------+---------+---------+
| cdg_nce | lhr_nce | syd_jfk |
+---------+---------+---------+
| 2.0     | 1.0     | 0.0     |
+---------+---------+---------+"
    );
    // An id from a query that is not a node: no row.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS n FROM max_flow(air, source => (SELECT 'ZZZ'), target => 'NCE')"
        )
        .await,
        "\
+---+
| n |
+---+
| 0 |
+---+"
    );
}

#[tokio::test]
async fn errors_say_what_is_wrong() {
    let ctx = airports().await;
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow(air, source => 'JFK', target => 'JFK')"
        )
        .await,
        "max_flow(): the source and the target are the same node"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM min_cut(air, source => 'JFK')").await,
        "min_cut() needs 'target': min_cut(<graph>, source => <id>, target => <id>, \
         capacity => NULL, direction => 'out', max_steps => NULL)"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow(air, source => ['JFK', 'LHR'], target => ['LHR', 'CDG'])"
        )
        .await,
        "max_flow(): a node is both a source and a target"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow(air, source => 'JFK', target => 'CDG', max_steps => 4)"
        )
        .await,
        "max_flow(max_steps => 4) is not supported yet: 1 (direct edges), 2 (paths through \
         one other node) and 3 (through two) are, and NULL allows paths of any length"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM min_cut(air, source => 'JFK', target => 'CDG', max_steps => 0)"
        )
        .await,
        "min_cut(max_steps =>) must be at least 1; got 0"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow(air, source => 'JFK', target => 'XXX')"
        )
        .await,
        "max_flow(target =>): 'XXX' is not a node of graph 'air'"
    );
}

/// `max_flow_edges`' rows checked against what any maximum flow must be,
/// returning the flow out of the source. Every flow is above 0 and within its
/// capacity; src -> dst is a stored row (`out`), one reversed (`in`), or
/// either (`both`); the flow into each node other than source and target
/// equals the flow out (the capacities are integers, so exactly); nothing
/// enters the source or leaves the target; and the flow out of the source,
/// the flow into the target, max_flow and min_cut's total are one number.
/// `args` are the call's arguments after the graph, `source` and `target` its
/// ends as SQL literals, `edges` the edge view.
async fn check_flows(
    ctx: &SessionContext,
    graph: &str,
    edges: &str,
    args: &str,
    (source, target): (&str, &str),
    direction: &str,
) -> String {
    let flows = format!("max_flow_edges({graph}, {args})");
    let stored = match direction {
        "out" => "(e.src = f.src AND e.dst = f.dst)",
        "in" => "(e.src = f.dst AND e.dst = f.src)",
        _ => "((e.src = f.src AND e.dst = f.dst) OR (e.src = f.dst AND e.dst = f.src))",
    };
    let checks = [
        format!("SELECT count(*) AS n FROM {flows} WHERE NOT (flow > 0 AND flow <= capacity)"),
        format!(
            "SELECT count(*) AS n FROM {flows} f WHERE NOT EXISTS \
             (SELECT 1 FROM {edges} e WHERE {stored})"
        ),
        format!(
            "SELECT count(*) AS n FROM (SELECT node, sum(d) AS net FROM \
             (SELECT src AS node, -flow AS d FROM {flows} UNION ALL \
              SELECT dst AS node, flow AS d FROM {flows}) GROUP BY node) \
             WHERE node <> {source} AND node <> {target} AND net <> 0"
        ),
        format!("SELECT count(*) AS n FROM {flows} WHERE dst = {source} OR src = {target}"),
    ];
    for sql in &checks {
        assert_eq!(
            table(ctx, sql).await,
            "+---+\n| n |\n+---+\n| 0 |\n+---+",
            "{sql}"
        );
    }
    let totals = table(
        ctx,
        &format!(
            "SELECT o.total = m.max_flow AND i.total = m.max_flow AND c.total = m.max_flow \
             AS same, m.max_flow FROM \
             (SELECT coalesce(sum(flow), 0.0) AS total FROM {flows} WHERE src = {source}) o, \
             (SELECT coalesce(sum(flow), 0.0) AS total FROM {flows} WHERE dst = {target}) i, \
             (SELECT coalesce(sum(capacity), 0.0) AS total FROM min_cut({graph}, {args})) c, \
             max_flow({graph}, {args}) m"
        ),
    )
    .await;
    let lines: Vec<&str> = totals.lines().collect();
    assert!(lines[3].contains("| true "), "{totals}");
    lines[3].split('|').nth(2).unwrap().trim().to_string()
}

#[tokio::test]
async fn edge_flows_on_karate() {
    let ctx = karate().await;
    // nx.maximum_flow(U, 0, 33)[0] == 10 and nx.maximum_flow(G, 0, 33)[0] == 6
    // with capacity 1 per edge; 'in' from 33 to 0 runs G backwards.
    for (args, ends, direction, want) in [
        (
            "source => 0, target => 33, direction => 'both'",
            ("0", "33"),
            "both",
            "10.0",
        ),
        ("source => 0, target => 33", ("0", "33"), "out", "6.0"),
        (
            "source => 33, target => 0, direction => 'in'",
            ("33", "0"),
            "in",
            "6.0",
        ),
    ] {
        assert_eq!(
            check_flows(&ctx, "karate", "ties", args, ends, direction).await,
            want,
            "{args}"
        );
    }
    // With unit capacities every flow is 1: ten edges leave 0, each its own
    // path, and every row is 0's or on a route to 33.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS out_of_0, min(f.flow) AS lo, max(f.flow) AS hi \
             FROM max_flow_edges(karate, source => 0, target => 33, direction => 'both') f \
             WHERE f.src = 0"
        )
        .await,
        "\
+----------+-----+-----+
| out_of_0 | lo  | hi  |
+----------+-----+-----+
| 10       | 1.0 | 1.0 |
+----------+-----+-----+"
    );
}

#[tokio::test]
async fn edge_flows_with_capacities() {
    let ctx = clrs().await;
    // nx.maximum_flow(G, 0, 5, capacity='seats'): 23 (24 on U = nx.Graph of
    // the same rows; 'in' from 5 to 0 is G backwards), and these rows' flows
    // are the same in every maximum flow: the cut rows 1->3, 4->3 and 4->5
    // are full, 3->5 carries the rest into 5, and 2->4 all that leaves 4.
    for (args, ends, direction) in [
        (
            "source => 0, target => 5, capacity => seats",
            ("0", "5"),
            "out",
        ),
        (
            "source => 5, target => 0, capacity => seats, direction => 'in'",
            ("5", "0"),
            "in",
        ),
        (
            "source => 0, target => 5, capacity => seats, direction => 'both'",
            ("0", "5"),
            "both",
        ),
    ] {
        let want = if direction == "both" { "24.0" } else { "23.0" };
        assert_eq!(
            check_flows(&ctx, "net", "net", args, ends, direction).await,
            want,
            "{args}"
        );
    }
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge, capacity, flow \
             FROM max_flow_edges(net, source => 0, target => 5, capacity => seats) \
             WHERE edge IN (2, 4, 6, 7, 8)"
        )
        .await,
        "\
+-----+-----+------+----------+------+
| src | dst | edge | capacity | flow |
+-----+-----+------+----------+------+
| 1   | 3   | 2    | 12.0     | 12.0 |
| 2   | 4   | 4    | 14.0     | 11.0 |
| 3   | 5   | 6    | 20.0     | 19.0 |
| 4   | 3   | 7    | 7.0      | 7.0  |
| 4   | 5   | 8    | 4.0      | 4.0  |
+-----+-----+------+----------+------+"
    );
    // 'in' from 5 to 0: the same rows, src and dst the way the flow runs.
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge, flow FROM max_flow_edges(net, source => 5, target => 0, \
             capacity => seats, direction => 'in') WHERE edge IN (2, 6, 8)"
        )
        .await,
        "\
+-----+-----+------+------+
| src | dst | edge | flow |
+-----+-----+------+------+
| 3   | 1   | 2    | 12.0 |
| 5   | 3   | 6    | 19.0 |
| 5   | 4   | 8    | 4.0  |
+-----+-----+------+------+"
    );
}

#[tokio::test]
async fn edge_flows_on_parallel_rows_and_both_ways() {
    let ctx = airports().await;
    // The two CDG -> NCE rows carry 1 each (NetworkX, which merges them, has
    // capacity 1 on its one edge: nx.maximum_flow_value(G, 'CDG', 'NCE') ==
    // 1 there, 2 here as max_flow counts rows). The self-loop carries none.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM max_flow_edges(air, source => 'CDG', target => 'NCE')"
        )
        .await,
        "\
+-----+-----+------+----------+------+
| src | dst | edge | capacity | flow |
+-----+-----+------+----------+------+
| CDG | NCE | 8    | 1.0      | 1.0  |
| CDG | NCE | 9    | 1.0      | 1.0  |
+-----+-----+------+----------+------+"
    );
    // Undirected, with a row each way counted twice: NetworkX on
    // U = nx.Graph with capacity the number of rows between two airports
    // gives JFK -> NCE 2, JFK -> SNN 1 and NCE -> JFK 2.
    for (args, ends, want) in [
        (
            "source => 'JFK', target => 'NCE', direction => 'both'",
            ("'JFK'", "'NCE'"),
            "2.0",
        ),
        (
            "source => 'JFK', target => 'SNN', direction => 'both'",
            ("'JFK'", "'SNN'"),
            "1.0",
        ),
        (
            "source => 'NCE', target => 'JFK', direction => 'both'",
            ("'NCE'", "'JFK'"),
            "2.0",
        ),
        (
            "source => 'LHR', target => 'JFK'",
            ("'LHR'", "'JFK'"),
            "2.0",
        ),
    ] {
        let direction = if args.contains("'both'") {
            "both"
        } else {
            "out"
        };
        assert_eq!(
            check_flows(&ctx, "air", "air_edges", args, ends, direction).await,
            want,
            "{args}"
        );
    }
    // Into SNN the one route ends with DUB -> SNN, as stored, and from NCE
    // the two CDG -> NCE rows run against their storage.
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge, flow FROM max_flow_edges(air, source => 'JFK', \
             target => 'SNN', direction => 'both') WHERE dst = 'SNN' UNION ALL \
             SELECT src, dst, edge, flow FROM max_flow_edges(air, source => 'NCE', \
             target => 'JFK', direction => 'both') WHERE src = 'NCE' ORDER BY edge"
        )
        .await,
        "\
+-----+-----+------+------+
| src | dst | edge | flow |
+-----+-----+------+------+
| DUB | SNN | 7    | 1.0  |
| NCE | CDG | 8    | 1.0  |
| NCE | CDG | 9    | 1.0  |
+-----+-----+------+------+"
    );
    // No row for an id not in the graph or for a target out of reach.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS n FROM (SELECT * FROM max_flow_edges(air, \
             source => (SELECT 'ZZZ'), target => 'NCE') UNION ALL SELECT * FROM \
             max_flow_edges(air, source => 'SYD', target => 'JFK'))"
        )
        .await,
        "+---+\n| n |\n+---+\n| 0 |\n+---+"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow_edges(air, source => 'JFK', target => 'JFK')"
        )
        .await,
        "max_flow_edges(): the source and the target are the same node"
    );
}

/// Several sources and targets (URSA-164): the flow from a super source
/// joined to each source to a super sink joined to each target, by edges of
/// unlimited capacity, as NetworkX computes it with those two nodes added.
#[tokio::test]
async fn several_sources_and_targets() {
    let ctx = karate().await;
    // H = U.to_directed() plus S -> 0, S -> 1, 32 -> T, 33 -> T with no
    // capacity (unlimited); nx.maximum_flow_value(H, 'S', 'T') is 10.
    assert_eq!(
        table(
            &ctx,
            "SELECT (SELECT max_flow FROM max_flow(karate, source => [0, 1], target => [32, 33], \
             direction => 'both')) AS flow, \
             (SELECT sum(capacity) FROM min_cut(karate, source => [0, 1], target => [32, 33], \
             direction => 'both')) AS cut, \
             (SELECT sum(flow) FROM max_flow_edges(karate, source => (SELECT * FROM (VALUES \
             (0), (1)) t(id)), target => [32, 33], direction => 'both') \
             WHERE dst IN (32, 33) AND src NOT IN (32, 33)) AS arrives"
        )
        .await,
        "\
+------+------+---------+
| flow | cut  | arrives |
+------+------+---------+
| 10.0 | 10.0 | 10.0    |
+------+------+---------+"
    );
    // One id in a list is that id.
    assert_eq!(
        table(
            &ctx,
            "SELECT (SELECT max_flow FROM max_flow(karate, source => [0], target => [33], \
             direction => 'both')) = (SELECT max_flow FROM max_flow(karate, source => 0, \
             target => 33, direction => 'both')) AS same"
        )
        .await,
        "\
+------+
| same |
+------+
| true |
+------+"
    );
}

/// Flow along paths of at most `max_steps` edges (URSA-164): checked against
/// the path linear program, maximize the flow over every simple path of at
/// most that many edges from a source to a target, within each edge's
/// capacity (scipy.optimize.linprog over nx.all_simple_paths(U, s, t,
/// cutoff=k), U = nx.Graph(rows), capacity 1).
#[tokio::test]
async fn hop_limited_flow() {
    let ctx = karate().await;
    // 0 and 33 share no edge: nothing nonstop. Through one other node, 4
    // (their four common neighbours); between {0, 1} and {32, 33}, 6.
    assert_eq!(
        table(
            &ctx,
            "SELECT (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, \
             direction => 'both', max_steps => 1)) AS nonstop, \
             (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, \
             direction => 'both', max_steps => 2)) AS one_stop, \
             (SELECT max_flow FROM max_flow(karate, source => [0, 1], target => [32, 33], \
             direction => 'both', max_steps => 2)) AS sets, \
             (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, \
             direction => 'both')) AS any_length"
        )
        .await,
        "\
+---------+----------+------+------------+
| nonstop | one_stop | sets | any_length |
+---------+----------+------+------------+
| 0.0     | 4.0      | 6.0  | 10.0       |
+---------+----------+------+------------+"
    );
    // The cut holds the flow, and the flows are two-edge paths: each node
    // in between takes in what it sends on.
    assert_eq!(
        table(
            &ctx,
            "SELECT (SELECT sum(capacity) FROM min_cut(karate, source => [0, 1], \
             target => [32, 33], direction => 'both', max_steps => 2)) AS cut, \
             (SELECT count(*) FROM max_flow_edges(karate, source => [0, 1], \
             target => [32, 33], direction => 'both', max_steps => 2)) AS edges, \
             (SELECT count(*) FROM (SELECT v, sum(f) AS net FROM ( \
               SELECT dst AS v, flow AS f FROM max_flow_edges(karate, source => [0, 1], \
               target => [32, 33], direction => 'both', max_steps => 2) \
               UNION ALL SELECT src, -flow FROM max_flow_edges(karate, source => [0, 1], \
               target => [32, 33], direction => 'both', max_steps => 2)) \
              WHERE v NOT IN (0, 1, 32, 33) GROUP BY v) WHERE net <> 0) AS unbalanced"
        )
        .await,
        "\
+-----+-------+------------+
| cut | edges | unbalanced |
+-----+-------+------------+
| 6.0 | 12    | 0          |
+-----+-------+------------+"
    );
}
