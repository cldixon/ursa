//! Algorithms round 7 in SQL: `max_steps => 3` on the flows (two-stop
//! capacity), `personalized_pagerank` and `eccentricity`.
//!
//! Expected values are literals from NetworkX 3.7 (and scipy's HiGHS for
//! the hop-limited flow) on the same rows: `G = nx.DiGraph(rows)`,
//! `U = nx.Graph(rows)`, with `weight` attributes for the weighted graph.
//! The flow within three edges is the path linear program: maximise the
//! flow over every simple path of at most three edges from a source to a
//! target that passes through no other source or target, within each
//! edge's capacity (`nx.all_simple_paths(U, s, t, cutoff=3)`, capacity 1).

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

fn data(file: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../datasets")
        .join(file)
        .display()
        .to_string()
}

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

async fn session() -> SessionContext {
    let ctx = new_session();
    define(
        &ctx,
        "karate",
        "ties",
        &format!("SELECT * FROM '{}'", data("karate_edges.csv")),
    )
    .await;
    // A weighted directed graph with string ids: A, B and C strongly
    // connected, and D pointing into A only.
    define(
        &ctx,
        "flows",
        "flows",
        "SELECT * FROM (VALUES ('A', 'B', 3.0), ('B', 'C', 1.0), ('C', 'A', 2.0), \
         ('A', 'C', 1.0), ('C', 'B', 4.0), ('B', 'A', 1.0), ('D', 'A', 2.0)) AS t(src, dst, w)",
    )
    .await;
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

/// Every row of a query as strings, numbers in full.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<Vec<String>> {
    use datafusion::arrow::array::AsArray;
    use datafusion::arrow::datatypes::DataType;
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut out = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| datafusion::arrow::compute::cast(c, &DataType::Utf8).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            out.push(
                columns
                    .iter()
                    .map(|c| c.as_string::<i32>().value(i).to_string())
                    .collect(),
            );
        }
    }
    out
}

/// `(id, value)` pairs of a one-value query.
async fn values(ctx: &SessionContext, sql: &str) -> Vec<(String, f64)> {
    rows(ctx, sql)
        .await
        .into_iter()
        .map(|r| (r[0].clone(), r[1].parse().unwrap()))
        .collect()
}

fn assert_close(got: &[(String, f64)], want: &[(&str, f64)], eps: f64) {
    assert_eq!(got.len(), want.len(), "{got:?}");
    for ((id, g), (wid, w)) in got.iter().zip(want) {
        assert_eq!(id, wid);
        assert!((g - w).abs() <= eps, "{id}: {g} vs {w}");
    }
}

async fn one(ctx: &SessionContext, sql: &str) -> f64 {
    rows(ctx, sql).await[0][0].parse().unwrap()
}

#[tokio::test]
async fn two_stop_flow_is_the_path_linear_program() {
    let ctx = session().await;
    // 0 to 33 on karate: 0 nonstop, 4 with one stop, 6 with two (the path
    // linear program), 10 with any number.
    let flow = |source: &str, target: &str, k: &str| {
        format!(
            "SELECT max_flow FROM max_flow(karate, source => {source}, target => {target}, \
             direction => 'both', max_steps => {k})"
        )
    };
    for (source, target, k, want) in [
        ("0", "33", "1", 0.0),
        ("0", "33", "2", 4.0),
        ("0", "33", "3", 6.0),
        ("0", "33", "NULL", 10.0),
        ("[0, 1]", "[32, 33]", "3", 8.0),
    ] {
        assert_eq!(
            one(&ctx, &flow(source, target, k)).await,
            want,
            "{source} -> {target} within {k}"
        );
    }
    // The cut holds the flow, and the flows balance at every node in
    // between.
    let args = "karate, source => [0, 1], target => [32, 33], direction => 'both', \
                max_steps => 3";
    assert_eq!(
        table(
            &ctx,
            &format!(
                "SELECT (SELECT sum(capacity) FROM min_cut({args})) AS cut, \
                 (SELECT sum(flow) FROM max_flow_edges({args}) WHERE src IN (0, 1)) AS out_of, \
                 (SELECT count(*) FROM (SELECT v, sum(f) AS net FROM ( \
                   SELECT dst AS v, flow AS f FROM max_flow_edges({args}) \
                   UNION ALL SELECT src, -flow FROM max_flow_edges({args})) \
                  WHERE v NOT IN (0, 1, 32, 33) GROUP BY v) WHERE net <> 0) AS unbalanced"
            )
        )
        .await,
        "\
+-----+--------+------------+
| cut | out_of | unbalanced |
+-----+--------+------------+
| 8.0 | 8.0    | 0          |
+-----+--------+------------+"
    );
    // Four edges or more takes a linear program, not a maximum flow.
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow(karate, source => 0, target => 33, max_steps => 4)"
        )
        .await,
        "max_flow(max_steps => 4) is not supported yet: 1 (direct edges), 2 (paths through \
         one other node) and 3 (through two) are, and NULL allows paths of any length"
    );
}

#[tokio::test]
async fn personalized_pagerank_matches_networkx() {
    let ctx = session().await;
    // nx.pagerank(U, personalization={0: 1}, tol=1e-15).
    let top = |seeds: &str| {
        format!(
            "SELECT id, personalized_pagerank FROM personalized_pagerank(karate, \
             seeds => {seeds}, direction => 'both', tol => 1e-15, max_iter => 10000) \
             ORDER BY personalized_pagerank DESC LIMIT 4"
        )
    };
    assert_close(
        &values(&ctx, &top("0")).await,
        &[
            ("0", 0.2663736031484216),
            ("1", 0.06488790798684252),
            ("2", 0.05494775351279118),
            ("33", 0.0511999892031852),
        ],
        1e-12,
    );
    // Two seeds weigh the same: personalization={0: 1, 33: 1}.
    assert_close(
        &values(&ctx, &top("[0, 33]")).await,
        &[
            ("33", 0.15941894753521102),
            ("0", 0.1572809141404255),
            ("32", 0.061712671816212566),
            ("2", 0.05097069366956035),
        ],
        1e-12,
    );
    // Following the rows as stored: nx.pagerank(G, personalization={5: 1}).
    assert_close(
        &values(
            &ctx,
            "SELECT id, personalized_pagerank FROM personalized_pagerank(karate, seeds => 5, \
             tol => 1e-15, max_iter => 10000) ORDER BY personalized_pagerank DESC, id LIMIT 4",
        )
        .await,
        &[
            ("5", 0.47827819848545366),
            ("16", 0.2506974890394601),
            ("6", 0.135512156237543),
            ("10", 0.135512156237543),
        ],
        1e-12,
    );
    // Weighted, from a query: nx.pagerank(F, personalization={'D': 1},
    // weight='w').
    assert_close(
        &values(
            &ctx,
            "SELECT id, personalized_pagerank FROM personalized_pagerank(flows, \
             seeds => (SELECT 'D'), weight => w, tol => 1e-15, max_iter => 10000) ORDER BY id",
        )
        .await,
        &[
            ("A", 0.3225618328560273),
            ("B", 0.3220307211663624),
            ("C", 0.20540744597761024),
            ("D", 0.15000000000000002),
        ],
        1e-12,
    );
    // Every node has a row, and the scores sum to 1.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS nodes, round(sum(personalized_pagerank), 12) AS total \
             FROM personalized_pagerank(karate, seeds => [0, 33])"
        )
        .await,
        "\
+-------+-------+
| nodes | total |
+-------+-------+
| 34    | 1.0   |
+-------+-------+"
    );
    // Leaving a node out of the call leaves it out of the rows.
    assert_eq!(
        one(
            &ctx,
            "SELECT count(*) FROM personalized_pagerank(karate, seeds => 0, exclude => [33])"
        )
        .await,
        33.0
    );
}

#[tokio::test]
async fn personalized_pagerank_checks_its_arguments() {
    let ctx = session().await;
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM personalized_pagerank(karate, seeds => 99)"
        )
        .await,
        "personalized_pagerank(seeds =>): 99 is not a node of graph 'karate'"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM personalized_pagerank(karate, seeds => 0, damping => 1.5)"
        )
        .await,
        "personalized_pagerank(damping =>) must be between 0 and 1; got 1.5"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM personalized_pagerank(karate, seeds => 0, max_iter => 0)"
        )
        .await,
        "personalized_pagerank(max_iter =>) must be at least 1; got 0"
    );
    assert!(error(&ctx, "SELECT * FROM personalized_pagerank(karate)")
        .await
        .starts_with("personalized_pagerank() needs 'seeds'"));
}

#[tokio::test]
async fn eccentricity_matches_networkx() {
    let ctx = session().await;
    // nx.eccentricity(U): radius 3, diameter 5.
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, eccentricity FROM eccentricity(karate, direction => 'both') \
             ORDER BY id LIMIT 6"
        )
        .await,
        [(0, 3), (1, 3), (2, 3), (3, 3), (4, 4), (5, 4)]
            .iter()
            .map(|(a, b)| vec![a.to_string(), b.to_string()])
            .collect::<Vec<_>>()
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT min(eccentricity) AS radius, max(eccentricity) AS diameter, \
             (SELECT string_agg(CAST(id AS VARCHAR), ',' ORDER BY id) \
              FROM eccentricity(karate, direction => 'both') WHERE eccentricity = 3) AS centre \
             FROM eccentricity(karate, direction => 'both')"
        )
        .await,
        "\
+--------+----------+--------------------+
| radius | diameter | centre             |
+--------+----------+--------------------+
| 3      | 5        | 0,1,2,3,8,13,19,31 |
+--------+----------+--------------------+"
    );
    // Directed, a node counts only what it reaches (igraph's
    // eccentricity): D reaches A, B and C in two steps out and is reached
    // by nothing.
    assert_eq!(
        rows(
            &ctx,
            "SELECT o.id, o.eccentricity, i.eccentricity FROM eccentricity(flows) o \
             JOIN eccentricity(flows, direction => 'in') i ON i.id = o.id ORDER BY o.id"
        )
        .await,
        [("A", 1, 1), ("B", 1, 2), ("C", 1, 2), ("D", 2, 0)]
            .iter()
            .map(|(a, b, c)| vec![a.to_string(), b.to_string(), c.to_string()])
            .collect::<Vec<_>>()
    );
}

/// A run that stops at `max_iter` still answers, and says so in a notice.
#[tokio::test]
async fn personalized_pagerank_says_when_it_stops_at_max_iter() {
    use std::sync::{Arc, Mutex};
    let ctx = session().await;
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM personalized_pagerank(karate, seeds => 0, max_iter => 2)"
        )
        .await,
        [["34"]]
    );
    let notices: Vec<String> = said
        .lock()
        .unwrap()
        .drain(..)
        .filter(|l| l.contains("personalized_pagerank"))
        .collect();
    assert_eq!(
        notices,
        [
            "personalized_pagerank() did not converge in 2 iterations (max_iter => 2), so its \
          scores are approximate; pass a larger max_iter, such as max_iter => 20"
        ]
    );
    rows(
        &ctx,
        "SELECT count(*) FROM personalized_pagerank(karate, seeds => 0)",
    )
    .await;
    assert!(said
        .lock()
        .unwrap()
        .iter()
        .all(|l| !l.contains("did not converge")));
}
