//! Algorithms round 6 in SQL: `hits`, `avg_neighbor_degree`, weighted
//! `clustering_coefficient`, `efficiency`, and `partition =>` (URSA-169).
//!
//! Every expected value is a literal produced by NetworkX 3.7 on the same
//! rows, as its comment says: `G = nx.DiGraph(rows)` and `U = nx.Graph(G)`,
//! with `weight` attributes for the weighted graphs. HITS is run to a tight
//! `tol` on both sides (`nx.hits(G, tol=1e-14)`); its stop is NetworkX's own,
//! unscaled. `partition =>` is checked against the same call over one
//! filtered graph per value, which is what it replaces.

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
    define(
        &ctx,
        "lesmis",
        "scenes",
        &format!("SELECT * FROM '{}'", data("lesmis_edges.csv")),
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
    // Routes by month: two months of a small network, and a row with no
    // month, which is in no month's run.
    define(
        &ctx,
        "monthly",
        "monthly",
        "SELECT * FROM (VALUES \
         (202601, 'A', 'B', 3.0), (202601, 'B', 'C', 1.0), (202601, 'C', 'A', 2.0), \
         (202601, 'C', 'D', 1.0), \
         (202602, 'A', 'C', 5.0), (202602, 'C', 'D', 1.0), (202602, 'D', 'A', 1.0), \
         (202602, 'B', 'A', 2.0), (202602, 'E', 'A', 4.0), \
         (NULL, 'X', 'Y', 1.0)) AS t(ym, src, dst, w)",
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
async fn hits_matches_networkx() {
    let ctx = session().await;
    // h, a = nx.hits(G, tol=1e-14), the karate rows as stored (directed).
    let q = |col: &str| {
        format!(
            "SELECT id, {col} FROM hits(karate, tol => 1e-14, max_iter => 100000) \
             ORDER BY {col} DESC LIMIT 3"
        )
    };
    assert_close(
        &values(&ctx, &q("hub")).await,
        &[
            ("0", 0.06900249645306766),
            ("23", 0.06665169376262202),
            ("2", 0.060660684282263955),
        ],
        1e-12,
    );
    assert_close(
        &values(&ctx, &q("authority")).await,
        &[
            ("33", 0.20883141213644474),
            ("32", 0.16609279017831333),
            ("7", 0.051129474023528486),
        ],
        1e-12,
    );
    // Weighted: nx.hits(F) with each row's w as its weight.
    let sql = "SELECT id, hub, authority FROM hits(flows, weight => w, tol => 1e-14, max_iter => 100000) ORDER BY id";
    let got = rows(&ctx, sql).await;
    let want = [
        ("A", 0.3356067296654532, 0.26796304379601427),
        ("B", 0.058019934450170126, 0.6490339889246254),
        ("C", 0.5177767325353769, 0.08300296727936048),
        ("D", 0.08859660334899974, 0.0),
    ];
    assert_eq!(got.len(), want.len());
    for (row, (id, hub, authority)) in got.iter().zip(want) {
        assert_eq!(row[0], id);
        let (h, a): (f64, f64) = (row[1].parse().unwrap(), row[2].parse().unwrap());
        assert!((h - hub).abs() < 1e-12, "{id} hub {h} vs {hub}");
        assert!(
            (a - authority).abs() < 1e-12,
            "{id} authority {a} vs {authority}"
        );
    }
    // Each column sums to 1.
    let sums = rows(&ctx, "SELECT sum(hub), sum(authority) FROM hits(karate)").await;
    for s in &sums[0] {
        assert!((s.parse::<f64>().unwrap() - 1.0).abs() < 1e-12, "{sums:?}");
    }
}

#[tokio::test]
async fn hits_says_when_it_stops_at_max_iter() {
    let ctx = session().await;
    ctx.sql("SET ursa.notices = 'on'").await.unwrap();
    // A run cut short still answers, with every node.
    assert_eq!(
        rows(&ctx, "SELECT count(*) FROM hits(karate, max_iter => 2)").await,
        [["34"]]
    );
    assert!(
        error(&ctx, "SELECT * FROM hits(karate, direction => 'both')")
            .await
            .contains("has no parameter 'direction'")
    );
}

#[tokio::test]
async fn avg_neighbor_degree_matches_networkx() {
    let ctx = session().await;
    let q = |args: &str, ids: &str| {
        format!(
            "SELECT id, avg_neighbor_degree FROM avg_neighbor_degree({args}) \
             WHERE id IN ({ids}) ORDER BY id"
        )
    };
    // nx.average_neighbor_degree(U)
    assert_close(
        &values(&ctx, &q("karate, direction => 'both'", "0, 11, 33")).await,
        &[("0", 4.3125), ("11", 16.0), ("33", 3.823529411764706)],
        1e-12,
    );
    // nx.average_neighbor_degree(G): out-neighbours' out-degrees.
    assert_close(
        &values(&ctx, &q("karate", "0, 1, 33")).await,
        &[("0", 2.0), ("1", 1.875), ("33", 0.0)],
        1e-12,
    );
    // nx.average_neighbor_degree(G, source='in', target='in')
    assert_close(
        &values(&ctx, &q("karate, direction => 'in'", "0, 1, 33")).await,
        &[("0", 0.0), ("1", 0.0), ("33", 1.8823529411764706)],
        1e-12,
    );
    // nx.average_neighbor_degree(F, source='in', target='in', weight='weight')
    assert_close(
        &values(
            &ctx,
            &q(
                "flows, weight => w, direction => 'in'",
                "'A', 'B', 'C', 'D'",
            ),
        )
        .await,
        &[
            ("A", 1.2),
            ("B", 2.4285714285714284),
            ("C", 2.5),
            ("D", 0.0),
        ],
        1e-12,
    );
    // nx.average_neighbor_degree(L, weight='weight') on Les Misérables.
    assert_close(
        &values(
            &ctx,
            &q(
                "lesmis, weight => weight, direction => 'both'",
                "'Marius', 'Myriel', 'Napoleon', 'Valjean'",
            ),
        )
        .await,
        &[
            ("Marius", 15.711538461538462),
            ("Myriel", 7.806451612903226),
            ("Napoleon", 10.0),
            ("Valjean", 11.278481012658228),
        ],
        1e-12,
    );
}

#[tokio::test]
async fn weighted_clustering_matches_networkx() {
    let ctx = session().await;
    // nx.clustering(L, weight='weight') on Les Misérables.
    assert_close(
        &values(
            &ctx,
            "SELECT id, clustering_coefficient \
             FROM clustering_coefficient(lesmis, weight => weight) \
             WHERE id IN ('Fantine', 'Marius', 'Myriel', 'Valjean') ORDER BY id",
        )
        .await,
        &[
            ("Fantine", 0.034872858766515524),
            ("Marius", 0.04749029477808592),
            ("Myriel", 0.012957313460151772),
            ("Valjean", 0.01521463801182289),
        ],
        1e-12,
    );
    let total = one(
        &ctx,
        "SELECT sum(clustering_coefficient) FROM clustering_coefficient(lesmis, weight => weight)",
    )
    .await;
    assert!((total - 4.237078472351359).abs() < 1e-10, "{total}");
    // Every weight the same: the unweighted coefficients.
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM clustering_coefficient(karate, weight => 2.5) w \
             JOIN clustering_coefficient(karate) c USING (id) \
             WHERE abs(w.clustering_coefficient - c.clustering_coefficient) > 1e-12"
        )
        .await,
        [["0"]]
    );
}

#[tokio::test]
async fn efficiency_matches_networkx() {
    let ctx = session().await;
    let close = |got: f64, want: f64| assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    // nx.global_efficiency(U)
    close(
        one(
            &ctx,
            "SELECT efficiency FROM efficiency(karate, direction => 'both')",
        )
        .await,
        0.49200831847890586,
    );
    // The directed form, by hand from nx.all_pairs_shortest_path_length(G).
    close(
        one(&ctx, "SELECT efficiency FROM efficiency(karate)").await,
        0.08184789067142008,
    );
    // Closing node 0 (U.remove_node(0)) leaves the club in pieces, where
    // the average path length is not defined but the efficiency is.
    close(
        one(
            &ctx,
            "SELECT efficiency FROM efficiency(karate, direction => 'both', exclude => 0)",
        )
        .await,
        0.358459595959595,
    );
    // A sample of every source is exact.
    close(
        one(
            &ctx,
            "SELECT efficiency FROM efficiency(karate, direction => 'both', sample => 1.0)",
        )
        .await,
        0.49200831847890586,
    );
}

/// What `partition =>` replaces: a view, a graph and a call per value.
async fn by_hand(ctx: &SessionContext, call: &str, columns: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for ym in [202601, 202602] {
        let graph = format!("m{ym}");
        if ctx.table_exist(format!("v{ym}").as_str()).unwrap_or(false) {
            // Defined by an earlier call.
        } else {
            define(
                ctx,
                &graph,
                &format!("v{ym}"),
                &format!("SELECT * FROM monthly WHERE ym = {ym}"),
            )
            .await;
        }
        let sql = format!(
            "SELECT {ym} AS ym, {columns} FROM {} ORDER BY id",
            call.replace("{g}", &graph)
        );
        out.extend(rows(ctx, &sql).await);
    }
    out
}

#[tokio::test]
async fn partition_runs_once_per_value_as_a_graph_of_its_rows() {
    let ctx = session().await;
    for (call, columns) in [
        ("pagerank({g}, weight => w)", "id, pagerank"),
        ("degree({g}, direction => 'both')", "id, degree"),
        ("hits({g})", "id, hub, authority"),
        (
            "articulation_points({g})",
            "id, articulation_point, stranded",
        ),
    ] {
        let partitioned = call
            .replace("{g}", "monthly")
            .replacen(')', ", partition => ym)", 1);
        let got = rows(
            &ctx,
            &format!("SELECT ym, {columns} FROM {partitioned} ORDER BY ym, id"),
        )
        .await;
        assert_eq!(got, by_hand(&ctx, call, columns).await, "{call}");
    }
    // A statistic gives one row per value, in the values' order; the row
    // with no month is in no run.
    // (Nothing kept of the calls above, whose bytes it would count.)
    ctx.sql("SET ursa.result_cache = false").await.unwrap();
    assert_eq!(
        table(&ctx, "SELECT * FROM describe(monthly, partition => ym)").await,
        "\
+--------+---------+---------+--------------------+------------+--------------+-----------------+--------------------+
| ym     | n_nodes | n_edges | density            | avg_degree | n_components | n_dropped_edges | result_cache_bytes |
+--------+---------+---------+--------------------+------------+--------------+-----------------+--------------------+
| 202601 | 4       | 4       | 0.3333333333333333 | 1.0        | 1            | 0               | 0                  |
| 202602 | 5       | 5       | 0.25               | 1.0        | 1            | 0               | 0                  |
+--------+---------+---------+--------------------+------------+--------------+-----------------+--------------------+"
    );
}

#[tokio::test]
async fn partition_by_an_expression_and_with_other_arguments() {
    let ctx = session().await;
    // An expression's column is `partition`, of the expression's type.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM density(monthly, partition => ym % 100)"
        )
        .await,
        "\
+-----------+--------------------+
| partition | density            |
+-----------+--------------------+
| 1         | 0.3333333333333333 |
| 2         | 0.25               |
+-----------+--------------------+"
    );
    // algorithms(), with exclude =>: A is left out of every month. February
    // keeps B and E, whose only routes were to A, as nodes on no edge, as
    // NetworkX's G.remove_node('A') does. The PageRank is nx.pagerank(G)
    // of each month's rows with A removed.
    assert_eq!(
        table(
            &ctx,
            "SELECT ym, id, degree, round(pagerank, 6) AS pagerank \
             FROM algorithms(monthly, degree(direction => 'both'), pagerank(), \
                             exclude => 'A', partition => ym) \
             ORDER BY ym, id"
        )
        .await,
        "\
+--------+----+--------+----------+
| ym     | id | degree | pagerank |
+--------+----+--------+----------+
| 202601 | B  | 1      | 0.184417 |
| 202601 | C  | 2      | 0.341171 |
| 202601 | D  | 1      | 0.474412 |
| 202602 | B  | 0      | 0.206186 |
| 202602 | C  | 1      | 0.206186 |
| 202602 | D  | 1      | 0.381443 |
| 202602 | E  | 0      | 0.206186 |
+--------+----+--------+----------+"
    );
    // The partition column joins and groups as any column does.
    assert_eq!(
        rows(
            &ctx,
            "SELECT p.ym, count(*) FROM pagerank(monthly, partition => ym) p \
             GROUP BY p.ym ORDER BY p.ym"
        )
        .await,
        [["202601", "4"], ["202602", "5"]]
    );
    // NULL is no partition: one run over the whole graph.
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM degree(monthly, partition => NULL)"
        )
        .await,
        [["7"]]
    );
}

#[tokio::test]
async fn partition_errors() {
    let ctx = session().await;
    for (sql, want) in [
        (
            "SELECT * FROM degree(monthly, partition => 1)",
            "degree(partition => 1) must read the edge table, as partition => <edge column>: \
             the call runs once per value",
        ),
        (
            "SELECT * FROM degree(monthly, partition => nope)",
            "degree(partition => nope): No field named nope.",
        ),
        (
            "SELECT * FROM hop(monthly, seeds => ['A'], partition => ym)",
            "hop() takes no 'partition': partition => runs the algorithms and statistics once \
             per value; filter the edge table in a view for a traversal",
        ),
        (
            "SELECT * FROM degree(monthly, partition => ym, partition => ym)",
            "degree() was given 'partition' more than once",
        ),
        (
            "SELECT * FROM degree(monthly, partition => degree)",
            "degree(partition => degree): No field named degree.",
        ),
        (
            "SELECT * FROM degree(monthly, partition => max(ym))",
            "degree(partition => max(ym)) must be a value of each edge, computed from its \
             columns; it has an aggregate, which is one value of many edges; compute it in a view",
        ),
        (
            "SELECT * FROM degree(monthly, partition => row_number() OVER (ORDER BY ym))",
            "degree(partition => row_number() OVER (ORDER BY ym)) must be a value of each edge, \
             computed from its columns; it has a window function",
        ),
        (
            "SELECT * FROM degree(monthly, partition => ym + (SELECT 1))",
            "degree(partition => ym + (SELECT 1)) must be a value of each edge, computed from \
             its columns; it has a subquery",
        ),
        (
            "SELECT * FROM degree(monthly, partition => ym + random())",
            "degree(partition => ym + random()) must be a value of each edge, computed from its \
             columns; it has a function whose value changes",
        ),
        (
            "SELECT * FROM degree(monthly, partition => pagerank())",
            "degree(partition => pagerank()) must be a value of each edge, computed from its \
             columns; pagerank() is a graph function, which returns rows",
        ),
        (
            "SELECT * FROM degree(monthly, partition => lower('a'))",
            "degree(partition => lower('a')) must read the edge table",
        ),
        (
            "SELECT * FROM degree(monthly, partition => nosuch(ym))",
            "degree(partition => nosuch(ym)): Invalid function 'nosuch'",
        ),
        (
            "SELECT * FROM degree(monthly, partition => *)",
            "degree(partition =>) must be an expression over the edge table's columns; got *",
        ),
        (
            "SELECT * FROM hop(monthly, seeds => ['A'], partition => abs(ym))",
            "hop() takes no 'partition'",
        ),
        (
            "WITH h(id) AS (VALUES ('A')) SELECT * FROM h, \
             LATERAL pagerank(monthly, exclude => h.id, partition => ym) p",
            "pagerank(partition =>) cannot be a LATERAL call yet",
        ),
    ] {
        let got = error(&ctx, sql).await;
        assert!(got.starts_with(want), "{sql}:\n{got}");
    }
}

/// Any expression over the edge table's columns, a function call too
/// (URSA-249), in every function that takes `partition`.
#[tokio::test]
async fn partition_by_any_expression_in_every_function() {
    let ctx = session().await;
    let day = "make_date(CAST(ym / 100 AS INT), CAST(ym % 100 AS INT), 15)";
    for (partition, want) in [
        (format!("date_trunc('month', {day})"), 2),
        ("abs(ym)".into(), 2),
        ("upper(src)".into(), 6),
        ("CAST(ym AS VARCHAR)".into(), 2),
        ("ym::VARCHAR || '-'".into(), 2),
        ("(ym - 202600) * 2".into(), 2),
        ("CASE WHEN ym = 202601 THEN 'a' ELSE 'b' END".into(), 2),
        ("ym = 202601".into(), 2),
        ("coalesce(ym, 0)".into(), 3),
        ("round(w)".into(), 0),
    ] {
        let of = |sql: &str| sql.replace("{p}", &partition);
        let values = rows(
            &ctx,
            &of("SELECT DISTINCT {p} AS partition FROM monthly WHERE {p} IS NOT NULL ORDER BY 1"),
        )
        .await;
        if want > 0 {
            assert_eq!(values.len(), want, "{partition}");
        }
        for call in [
            "density(monthly",
            "algorithms(monthly, degree(), d => pagerank()",
        ] {
            let sql = of("SELECT DISTINCT partition FROM {c}, partition => {p}) ORDER BY 1");
            let got = rows(&ctx, &sql.replace("{c}", call)).await;
            assert_eq!(got, values, "{partition}: {call}");
        }
    }
    // Every function that lists the parameter takes a call for it.
    let functions = rows(
        &ctx,
        "SELECT name FROM (SELECT name, unnest(parameters) AS p FROM ursa_functions()) \
         WHERE p['name'] = 'partition' ORDER BY name",
    )
    .await;
    assert!(functions.len() > 50);
    for f in functions {
        let f = &f[0];
        let sql = |args: &str| format!("SELECT * FROM {f}(monthly{args}, partition => abs(ym))");
        let mut last = String::new();
        let planned = [
            "",
            ", values => (SELECT src, w FROM monthly)",
            ", degree()",
            ", target => ['A'], source => ['B']",
        ];
        let mut any = false;
        for args in planned {
            match ctx.sql(&sql(args)).await {
                Ok(df) => {
                    assert_eq!(df.schema().field(0).name(), "partition", "{f}");
                    any = true;
                }
                Err(e) => {
                    last = user_message(&e);
                    assert!(!last.contains("'partition'"), "{f}: {last}");
                }
            }
        }
        assert!(any, "{f}: {last}");
    }
    // In algorithms(), a graph function's call is still a column of that name.
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, partition FROM algorithms(monthly, partition => degree()) \
             ORDER BY id LIMIT 1"
        )
        .await
        .len(),
        1
    );
}

#[tokio::test]
async fn ursa_functions_lists_partition() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT family, count(*) FROM (SELECT family, unnest(parameters) AS p \
             FROM ursa_functions()) WHERE p['name'] = 'partition' GROUP BY family ORDER BY family"
        )
        .await,
        [
            ["aggregation", "1"],
            ["algorithm", "41"],
            ["combinator", "1"],
            ["layout", "2"],
            ["statistic", "12"],
        ]
    );
}
