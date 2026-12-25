//! `algebraic_connectivity` and `fiedler` in SQL (URSA-201), against NetworkX.
//!
//! Expected values are literals from NetworkX 3.7 (with SciPy 1.18.1), the
//! vectors rounded to 9 places: `nx.algebraic_connectivity(M, weight=w,
//! tol=1e-12)` and `nx.fiedler_vector(M, weight=w, tol=1e-12)` over `M`, the
//! `nx.MultiGraph` of the edge rows, whose Laplacian adds up the rows between
//! two nodes and ignores self-loops. Each vector has the sign Ursa gives it:
//! its first entry above a thousandth of the largest is positive.

use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

type Said = Arc<Mutex<Vec<String>>>;

/// - `karate`: 34 nodes, each friendship one row, with a weight made up from
///   its ends.
/// - `team`: a -> b twice and b -> a; a self-loop on c; i with no edge.
/// - `path7`, `cycle40`, `complete40`, `star40` and `grid30`, of whole numbers.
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
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    let numbers = |n: u32| format!("(SELECT unnest(range(0, {n})) AS v)");
    for (view, sql) in [
        (
            "ties",
            format!(
                "SELECT src, dst, 1 + (7 * src + 3 * dst) % 5 AS w FROM '{}'",
                file("karate_edges.csv")
            ),
        ),
        (
            "members",
            format!("SELECT id, club FROM '{}'", file("karate_nodes.csv")),
        ),
        (
            "calls",
            "SELECT * FROM (VALUES ('a', 'b', 2.0, 1), ('b', 'a', 1.0, 1), ('a', 'b', 0.5, 1), \
             ('b', 'c', 3.0, 1), ('c', 'a', 1.5, 1), ('c', 'c', 4.0, 1), ('d', 'c', 1.0, 1), \
             ('d', 'e', 2.5, 2), ('e', 'f', 1.0, 2), ('f', 'g', 2.0, 2), ('g', 'd', 0.5, 2), \
             ('h', 'a', 2.0, 2), ('b', 'h', 0.5, 2), ('d', 'b', 1.0, 2)) AS t(src, dst, w, month)"
                .to_string(),
        ),
        (
            "people",
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h'), \
             ('i')) AS t(id)"
                .to_string(),
        ),
        (
            "path7_edges",
            format!("SELECT v AS src, v + 1 AS dst FROM {}", numbers(6)),
        ),
        (
            "cycle40_edges",
            format!("SELECT v AS src, (v + 1) % 40 AS dst FROM {}", numbers(40)),
        ),
        (
            "complete40_edges",
            format!(
                "SELECT a.v AS src, b.v AS dst FROM {0} a, {0} b WHERE a.v < b.v",
                numbers(40)
            ),
        ),
        (
            "star40_edges",
            format!("SELECT 0 AS src, v + 1 AS dst FROM {}", numbers(40)),
        ),
        (
            "grid30_edges",
            format!(
                "SELECT v AS src, v + 1 AS dst FROM {0} WHERE v % 30 < 29 UNION ALL \
                 SELECT v, v + 30 FROM {0} WHERE v < 870",
                numbers(900)
            ),
        ),
    ] {
        ctx.sql(&format!("CREATE VIEW {view} AS {sql}"))
            .await
            .unwrap();
    }
    for (graph, edges, vertices) in [
        ("karate", "ties", Some("members")),
        ("team", "calls", Some("people")),
        ("path7", "path7_edges", None),
        ("cycle40", "cycle40_edges", None),
        ("complete40", "complete40_edges", None),
        ("star40", "star40_edges", None),
        ("grid30", "grid30_edges", None),
    ] {
        let def = GraphDef {
            name: graph.into(),
            edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
            vertices: vertices.map(|v| VertexTable::new(TableReference::bare(v), "id")),
        };
        create_graph(&ctx, def, false, false).await.unwrap();
    }
    (ctx, said)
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

/// Checks the one column `sql` returns against the numbers in `want`, to
/// `eps`.
async fn close(ctx: &SessionContext, sql: &str, want: &str, eps: f64) {
    let got = rows(ctx, sql).await;
    let want: Vec<&str> = want.split_whitespace().collect();
    assert_eq!(got.len(), want.len(), "{sql}");
    for (i, (got, want)) in got.iter().zip(want).enumerate() {
        let near = match (got.parse::<f64>(), want.parse::<f64>()) {
            (Ok(x), Ok(y)) => (x - y).abs() < eps,
            _ => got == want,
        };
        assert!(near, "{sql}: row {i}: {got} is not {want}");
    }
}

async fn value(ctx: &SessionContext, args: &str, want: f64) {
    let sql = format!("SELECT algebraic_connectivity FROM algebraic_connectivity({args})");
    close(ctx, &sql, &want.to_string(), 1e-9).await;
}

async fn vector(ctx: &SessionContext, args: &str, want: &str) {
    let sql = format!("SELECT fiedler FROM fiedler({args}) ORDER BY id");
    close(ctx, &sql, want, 1e-5).await;
}

/// What was said since the last call.
fn notices(said: &Said) -> Vec<String> {
    std::mem::take(&mut *said.lock().unwrap())
}

/// `nx.fiedler_vector` of karate.
const KARATE: &str = "0.112137432 0.041287888 -0.023218956 0.055499781 0.284604525 0.323727218 \
         0.323727218 0.052586004 -0.051601276 -0.092800888 0.284604525 \
         0.210992954 0.109461296 0.014741974 -0.162750785 -0.162750785 \
         0.422765329 0.100181422 -0.162750785 0.013637133 -0.162750785 \
         0.100181422 -0.162750785 -0.155694567 -0.153025581 -0.160962921 \
         -0.187109563 -0.127664049 -0.095152300 -0.167650313 -0.073499636 \
         -0.098753427 -0.130345458 -0.118903263";

#[tokio::test]
async fn karate_is_networkxs() {
    let (ctx, said) = session().await;
    value(&ctx, "karate", 0.46852522670139135).await;
    value(&ctx, "karate, weight => w", 1.1438534597534713).await;
    vector(&ctx, "karate", KARATE).await;
    vector(
        &ctx,
        "karate, weight => w",
        "0.074325361 0.020644207 -0.010274507 0.043475724 0.263497425 0.398146707 \
         0.294877115 0.039676423 -0.023219002 -0.099020825 0.314336019 \
         0.104091803 0.072372222 0.024870052 -0.144437200 -0.145786446 \
         0.489468936 0.047615439 -0.174299747 -0.003560487 -0.145786446 \
         0.082451651 -0.157545438 -0.152716987 -0.141831199 -0.134612540 \
         -0.174264272 -0.139952824 -0.063319297 -0.155931450 -0.077214522 \
         -0.079847402 -0.125798563 -0.120429933",
    )
    .await;
    // Another start, the same answer.
    vector(&ctx, "karate, seed => 7", KARATE).await;
    value(&ctx, "karate, seed => 7", 0.46852522670139135).await;
    // The same start, the same bits.
    let sql = "SELECT id, fiedler FROM fiedler(karate, seed => 7) ORDER BY id";
    assert_eq!(rows(&ctx, sql).await, rows(&ctx, sql).await);
    // Of unit length, its mean 0, and beside another function.
    let sums = "SELECT round(sum(fiedler * fiedler), 9), abs(sum(fiedler)) < 1e-9, sum(degree) \
                FROM algorithms(karate, fiedler(), degree(direction => 'both'))";
    assert_eq!(rows(&ctx, sums).await, ["1.0 true 156"]);
    assert_eq!(notices(&said), [""; 0]);
}

/// The sign splits karate as the club split, but for two of Mr. Hi's
/// members, 2 and 8; `nx.spectral_bisection` gives the same two sets.
#[tokio::test]
async fn the_sign_finds_the_two_clubs() {
    let (ctx, _) = session().await;
    let split = "SELECT fiedler > 0 AS side, club, count(*) FROM fiedler(karate) \
                 JOIN members USING (id) GROUP BY ALL ORDER BY side, club";
    assert_eq!(
        rows(&ctx, split).await,
        ["false Mr. Hi 2", "false Officer 17", "true Mr. Hi 15"]
    );
    let moved = "SELECT id FROM fiedler(karate) JOIN members USING (id) \
                 WHERE (fiedler > 0) <> (club = 'Mr. Hi') ORDER BY id";
    assert_eq!(rows(&ctx, moved).await, ["2", "8"]);
    let cut = "WITH side AS (SELECT id, fiedler > 0 AS s FROM fiedler(karate)) \
               SELECT count(*) FROM ties JOIN side a ON a.id = src JOIN side b ON b.id = dst \
               WHERE a.s <> b.s";
    assert_eq!(rows(&ctx, cut).await, ["10"]);
}

/// Closed forms, and `nx.spectral_ordering` of a path: the path.
#[tokio::test]
async fn known_graphs() {
    let (ctx, said) = session().await;
    let pi = std::f64::consts::PI;
    value(&ctx, "path7", 2.0 - 2.0 * (pi / 7.0).cos()).await;
    value(&ctx, "cycle40", 2.0 - 2.0 * (pi / 20.0).cos()).await;
    value(&ctx, "complete40", 40.0).await;
    value(&ctx, "star40", 1.0).await;
    value(&ctx, "grid30", 2.0 - 2.0 * (pi / 30.0).cos()).await;
    vector(
        &ctx,
        "path7",
        "0.521120889 0.417906506 0.231920614 0.000000000 -0.231920614 \
         -0.417906506 -0.521120889",
    )
    .await;
    assert_eq!(
        rows(&ctx, "SELECT id FROM fiedler(path7) ORDER BY fiedler DESC").await,
        ["0", "1", "2", "3", "4", "5", "6"]
    );
    // A repeated eigenvalue still gives a unit vector of it: x^T L x is it.
    let quotient = "WITH f AS (SELECT * FROM fiedler(grid30)) \
                    SELECT sum(pow(a.fiedler - b.fiedler, 2)) FROM grid30_edges \
                    JOIN f a ON a.id = src JOIN f b ON b.id = dst";
    let want = (2.0 - 2.0 * (pi / 30.0).cos()).to_string();
    close(&ctx, quotient, &want, 1e-9).await;
    assert_eq!(notices(&said), [""; 0]);
}

#[tokio::test]
async fn a_graph_in_pieces() {
    let (ctx, said) = session().await;
    // i has no edge.
    let sql = "SELECT algebraic_connectivity FROM algebraic_connectivity(team)";
    assert_eq!(rows(&ctx, sql).await, ["0.0"]);
    assert_eq!(notices(&said), [""; 0]);
    let team = "0.349829277 0.301333510 0.235603495 -0.062345363 -0.377547575 \
         -0.503669425 -0.377547575 0.434343654";
    vector(&ctx, "team", &format!("{team} NULL")).await;
    assert_eq!(
        notices(&said),
        [
            "fiedler(): the graph is in 2 connected components (1 a node alone, which has NULL), \
             so each has a vector of its own, and the signs split each in two, not the graph; \
             connected_components() says which node is in which"
        ]
    );
    // Without node 0, karate is in three: two have a vector, node 11 none.
    assert_eq!(
        rows(
            &ctx,
            "SELECT connected_components, count(*), round(sum(fiedler * fiedler), 9) \
             FROM algorithms(karate, fiedler(), connected_components(), exclude => 0) \
             GROUP BY 1 ORDER BY 2"
        )
        .await,
        ["11 1 NULL", "4 5 1.0", "1 27 1.0"]
    );
    assert_eq!(notices(&said).len(), 1);
}

#[tokio::test]
async fn exclusions_and_partitions() {
    let (ctx, said) = session().await;
    value(&ctx, "team, exclude => 'i'", 0.5008120160336383).await;
    value(&ctx, "team, weight => w, exclude => 'i'", 0.507443726262714).await;
    vector(
        &ctx,
        "team, weight => w, exclude => 'i'",
        "0.338645395 0.282111436 0.259920398 -0.056635184 -0.215004896 \
         -0.501826291 -0.517912687 0.410701830",
    )
    .await;
    value(&ctx, "karate, exclude => 1", 0.4155888903397142).await;
    vector(
        &ctx,
        "karate, exclude => 1",
        "0.125771331 -0.030837911 0.061704406 0.266773169 0.296907042 0.296907042 \
         0.060608711 -0.063675848 -0.097939504 0.266773169 0.215210370 \
         0.118325185 0.009011047 -0.164830600 -0.164830600 0.374785358 \
         0.215210370 -0.164830600 0.000904313 -0.164830600 0.215210370 \
         -0.164830600 -0.154309404 -0.144611238 -0.152317592 -0.184038463 \
         -0.126686663 -0.096697879 -0.167254057 -0.125690252 -0.094730635 \
         -0.136820907 -0.124338527",
    )
    .await;
    // The only friendship of 11, so the graph is cut; and a weight of 0 is
    // no edge.
    let cut = "karate, exclude_edges => (SELECT 0, 11)";
    value(&ctx, cut, 0.0).await;
    value(
        &ctx,
        "karate, weight => CASE dst WHEN 11 THEN 0 ELSE 1 END",
        0.0,
    )
    .await;
    assert_eq!(notices(&said), [""; 0]);
    // By month: only the nodes with an edge that month, in the order the
    // edges name them, so February's first is d.
    let sql = "SELECT algebraic_connectivity FROM algebraic_connectivity(team, weight => w, \
               partition => month)";
    close(&ctx, sql, "1.1857188537381251 0.2164429121018625", 1e-9).await;
    let sql = "SELECT fiedler FROM fiedler(team, weight => w, partition => month) \
               ORDER BY month, id";
    close(
        &ctx,
        sql,
        "0.365855935 0.330628359 0.158852093 -0.855336387 \
         -0.597191854 -0.043508072 0.210436347 0.265889544 \
         0.346972629 0.349964288 -0.532562882",
        1e-5,
    )
    .await;
    assert_eq!(notices(&said), [""; 0]);
}

#[tokio::test]
async fn too_few_iterations_say_so() {
    let (ctx, said) = session().await;
    let sql = "SELECT algebraic_connectivity > 0.4685252267 AND algebraic_connectivity < 2 \
               FROM algebraic_connectivity(karate, max_iter => 2)";
    assert_eq!(rows(&ctx, sql).await, ["true"]);
    assert_eq!(
        notices(&said),
        [
            "algebraic_connectivity() did not converge in 2 iterations (max_iter => 2), so its \
             value is too large; pass a larger max_iter, such as max_iter => 20"
        ]
    );
    rows(&ctx, "SELECT * FROM fiedler(karate, max_iter => 1)").await;
    assert_eq!(
        notices(&said),
        [
            "fiedler() did not converge in 1 iteration (max_iter => 1), so its scores are \
             approximate; pass a larger max_iter, such as max_iter => 10"
        ]
    );
}

#[tokio::test]
async fn bad_arguments_and_the_listing() {
    let (ctx, _) = session().await;
    for (sql, want) in [
        (
            "SELECT * FROM fiedler(karate, direction => 'both')",
            "fiedler() has no parameter 'direction'",
        ),
        (
            "SELECT * FROM algebraic_connectivity(karate, max_iter => 0)",
            "algebraic_connectivity(max_iter =>) must be",
        ),
        (
            "SELECT * FROM algebraic_connectivity(karate, tol => -1)",
            "algebraic_connectivity(tol =>) must be",
        ),
        (
            "SELECT * FROM fiedler(karate, weight => -w)",
            "weights must be non-negative",
        ),
    ] {
        let got = error(&ctx, sql).await;
        assert!(got.contains(want), "{sql}: {got}");
    }
    let listed = rows(
        &ctx,
        "SELECT name, networkx FROM ursa_functions() \
         WHERE name IN ('fiedler', 'algebraic_connectivity') ORDER BY name",
    )
    .await
    .join(" ");
    for name in [
        "nx.algebraic_connectivity",
        "nx.fiedler_vector",
        "nx.spectral_bisection",
        "nx.spectral_ordering",
    ] {
        assert!(listed.contains(name), "{listed}");
    }
}
