//! `fastrp` in SQL (URSA-196): node embeddings.
//!
//! No library shares Ursa's random stream (Neo4j GDS's `gds.fastRP` has its
//! own), so the reference is the algorithm written again in numpy 2.5.3, the
//! random matrix included. On the karate club, `A` the matrix of its rows
//! and `W` with row `(u, v)` weighing `1 + (u + v) % 3`; undirected,
//! `U = A + A.T`:
//!
//! ```python
//! M = 2**64 - 1
//! def step(s):                                   # splitmix64: (state, draw)
//!     s = (s + 0x9E3779B97F4A7C15) & M
//!     z = (s ^ (s >> 30)) * 0xBF58476D1CE4E5B9 & M
//!     z = (z ^ (z >> 27)) * 0x94D049BB133111EB & M
//!     return s, z ^ (z >> 31)
//! def random_row(seed, v, d):
//!     s = step(step(seed ^ 0xA0761D6478BD642F)[1] ^ v)[1]
//!     row = []
//!     for _ in range(d):
//!         s, x = step(s)
//!         row.append({0: 3**0.5, 1: -(3**0.5)}.get(x % 6, 0.0))
//!     return row
//! def fastrp(A, count, d, iteration_weights, beta, seed):
//!     n = len(A)
//!     deg = np.maximum(count.sum(1), 1)
//!     N = np.array([random_row(seed, v, d) for v in range(n)]) * deg[:, None] ** beta
//!     total = A.sum(1, keepdims=True)
//!     P = np.divide(A, total, out=np.zeros_like(A), where=total > 0)
//!     out = np.zeros((n, d))
//!     for w in iteration_weights:
//!         N = P @ N
//!         norm = np.linalg.norm(N, axis=1, keepdims=True)
//!         out += w * np.divide(N, norm, out=np.zeros_like(N), where=norm > 1e-12)
//!     return out
//! ```
//!
//! The kernel's own tests (`ursa-core/src/algo/fastrp.rs`) hold it to the
//! definition on other graphs, masks and weights, and to the same bits on 1
//! and 4 threads and in every layout of the index.

// The reference as numpy printed it: 0.707107 is no rounded constant.
#![allow(clippy::approx_constant, clippy::excessive_precision)]

use std::path::Path;

use datafusion::arrow::array::{AsArray, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Float32Type, Int64Type};
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// `fastrp(U, U, 4, [0, 1, 1], 0, 42)`.
const UNDIRECTED: [[f32; 4]; 34] = [
    [0.909271, 1.049757, 0.711488, -0.565773],
    [0.872677, 1.110782, 1.250150, 0.260726],
    [1.318443, 0.386038, 1.359224, -0.301282],
    [1.054171, 0.889580, 1.388323, 0.063821],
    [0.392710, 1.080241, -0.414609, -1.426061],
    [0.250327, 1.040965, -0.723014, -1.458845],
    [0.227758, 0.911110, -0.814571, -1.273492],
    [0.898958, 0.950205, 1.357461, 0.258059],
    [1.042522, 0.002515, -0.141237, -0.454011],
    [1.491760, -0.403612, 0.886476, -0.682510],
    [0.334921, 0.768465, -0.715387, -1.056888],
    [0.672262, 0.787906, 0.255494, 0.030038],
    [0.708362, 1.028067, 1.155203, 0.208016],
    [1.118607, 0.787512, 1.314656, 0.086584],
    [0.656770, -0.912384, -0.446230, -0.950325],
    [0.656770, -0.912384, -0.446230, -0.950325],
    [0.105838, 0.819973, -1.063715, -1.436814],
    [0.867891, 1.020116, 0.839616, 0.359535],
    [0.656770, -0.912384, -0.446230, -0.950325],
    [1.190624, 0.646479, 0.727293, -0.033580],
    [0.656770, -0.912384, -0.446230, -0.950325],
    [0.867891, 1.020116, 0.839616, 0.359535],
    [0.656770, -0.912384, -0.446230, -0.950325],
    [1.209664, -0.904322, -0.661119, -0.718985],
    [1.402660, -0.858514, -0.576135, -0.798637],
    [1.280601, -0.975792, -0.497306, -0.667713],
    [1.074199, -1.157265, -0.963734, -0.666509],
    [1.586581, -0.817086, -0.147698, -0.679620],
    [1.375954, -0.845329, 0.186542, -0.896231],
    [0.984178, -1.002257, -1.094312, -0.765082],
    [1.172834, -0.625847, 0.872853, -0.831837],
    [1.385985, -0.708010, -0.396744, -0.741582],
    [0.806543, -1.036038, -0.409999, -0.791428],
    [1.050655, -1.108725, -0.228819, -0.788222],
];

/// `fastrp(W, A, 4, [1, 0.5, 0.25, 2], -0.5, 7)`.
const WEIGHTED: [[f32; 4]; 34] = [
    [-2.610242, 0.447538, 0.567811, 1.834967],
    [-2.237885, 0.612631, 0.144399, 1.661019],
    [-1.955422, 0.760644, -0.125396, 2.638543],
    [-0.669781, 0.632456, -0.316228, -0.278902],
    [0.0, 0.0, 1.000000, 0.0],
    [0.0, 0.0, 1.000000, 0.0],
    [0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.0],
    [-0.582447, 0.0, 0.0, 1.617395],
    [-0.707107, 0.0, 0.0, 0.707107],
    [0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.0],
    [-0.707107, 0.0, 0.0, 0.707107],
    [-0.669781, 0.0, 0.0, 1.302237],
    [0.540874, 0.0, 0.0, 0.800767],
    [0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.0],
    [0.540874, 0.0, 0.0, 0.800767],
    [-0.707107, 0.0, 0.0, 0.707107],
    [-0.669781, 0.0, 0.0, 1.302237],
    [0.0, 0.0, 0.0, 0.0],
    [-0.800767, 0.0, 0.0, 1.247981],
    [-2.230811, 0.416713, 0.138904, 2.822502],
    [-1.843508, 0.408248, 0.816497, 2.437341],
    [-0.400383, 0.0, 0.0, 0.623990],
    [-1.161962, 0.0, 0.0, 1.213215],
    [-0.707107, 0.0, 0.0, 0.707107],
    [-1.107490, 0.0, 0.0, 1.331097],
    [-0.669781, 0.0, 0.0, 1.302237],
    [0.540874, 0.0, 0.0, 0.800767],
    [-0.800767, 0.0, 0.0, 1.247981],
    [-0.707107, 0.0, 0.0, 0.707107],
    [0.0, 0.0, 0.0, 0.0],
];

/// - `karate`: 34 nodes, each friendship one row, `w` its weight.
/// - `cliques`: nodes 0 to 19 all joined, and 20 to 39; 40 with no edge.
/// - `team`: string ids, a-b in two months.
async fn session() -> SessionContext {
    let ctx = new_session();
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    for (view, sql) in [
        (
            "ties",
            format!(
                "SELECT src, dst, 1 + (src + dst) % 3 AS w FROM '{}'",
                file("karate_edges.csv")
            ),
        ),
        (
            "members",
            format!("SELECT id, club FROM '{}'", file("karate_nodes.csv")),
        ),
        (
            "joined",
            "SELECT a.value AS src, b.value AS dst FROM generate_series(0, 39) a \
             JOIN generate_series(0, 39) b ON a.value < b.value AND a.value / 20 = b.value / 20"
                .to_string(),
        ),
        (
            "points",
            "SELECT value AS id FROM generate_series(0, 40)".to_string(),
        ),
        (
            "calls",
            "SELECT * FROM (VALUES ('a', 'b', 1), ('b', 'c', 1), ('a', 'b', 2), ('c', 'd', 2)) \
             AS t(src, dst, month)"
                .to_string(),
        ),
        (
            "people",
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d')) AS t(id)".to_string(),
        ),
    ] {
        ctx.sql(&format!("CREATE VIEW {view} AS {sql}"))
            .await
            .unwrap();
    }
    for (graph, edges, vertices) in [
        ("karate", "ties", "members"),
        ("cliques", "joined", "points"),
        ("team", "calls", "people"),
    ] {
        let def = GraphDef {
            name: graph.into(),
            edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
            vertices: Some(VertexTable::new(TableReference::bare(vertices), "id")),
        };
        create_graph(&ctx, def, false, false).await.unwrap();
    }
    ctx
}

async fn batches(ctx: &SessionContext, sql: &str) -> Vec<RecordBatch> {
    match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)))
}

/// The rows `sql` returns, each its values as text with a space between.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    for b in batches(ctx, sql).await {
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

/// The embeddings `call` returns, by integer id.
async fn embeddings(ctx: &SessionContext, call: &str) -> Vec<(i64, Vec<f32>)> {
    let mut out = Vec::new();
    for b in batches(
        ctx,
        &format!("SELECT id, embedding FROM {call} ORDER BY id"),
    )
    .await
    {
        let vectors = b.column(1).as_fixed_size_list();
        for (row, &id) in b
            .column(0)
            .as_primitive::<Int64Type>()
            .values()
            .iter()
            .enumerate()
        {
            let vector = vectors.value(row);
            out.push((id, vector.as_primitive::<Float32Type>().values().to_vec()));
        }
    }
    out
}

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let dot = |a: &[f32], b: &[f32]| -> f64 {
        a.iter()
            .zip(b)
            .map(|(x, y)| f64::from(*x) * f64::from(*y))
            .sum()
    };
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

fn assert_close(got: &[(i64, Vec<f32>)], want: &[[f32; 4]]) {
    assert_eq!(got.len(), want.len());
    for ((id, got), want) in got.iter().zip(want) {
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 1e-5, "node {id}: {got:?} vs {want:?}");
        }
    }
}

#[tokio::test]
async fn embeddings_match_numpy() {
    let ctx = session().await;
    assert_close(
        &embeddings(&ctx, "fastrp(karate, dimensions => 4, seed => 42)").await,
        &UNDIRECTED,
    );
    // Every parameter; the integers in the list are read as numbers.
    assert_close(
        &embeddings(
            &ctx,
            "fastrp(karate, dimensions => 4, iteration_weights => [1, 0.5, +0.25, 2], \
             normalization_strength => -0.5, weight => w, direction => 'out', seed => 7)",
        )
        .await,
        &WEIGHTED,
    );
}

/// One row per node, `dimensions` floats each, none NULL or NaN; a node
/// without a neighbour has zeros, and no cosine.
#[tokio::test]
async fn shape_and_type() {
    let ctx = session().await;
    for (call, d) in [
        ("fastrp(cliques)", 128),
        ("fastrp(cliques, dimensions => 5)", 5),
    ] {
        let got = batches(&ctx, &format!("SELECT * FROM {call}")).await;
        let field = got[0].schema().field(1).clone();
        assert_eq!(field.name(), "embedding");
        assert_eq!(
            field.data_type(),
            &DataType::new_fixed_size_list(DataType::Float32, d, true)
        );
        assert!(!field.is_nullable());
        let got = embeddings(&ctx, call).await;
        assert_eq!(got.len(), 41);
        for (id, vector) in &got {
            assert_eq!(vector.len(), d as usize);
            assert!(vector.iter().all(|x| x.is_finite()));
            assert_eq!(vector.iter().all(|&x| x == 0.0), *id == 40, "node {id}");
        }
    }
    // Followed one way, a node nothing leaves (19) has no neighbour either;
    // and 18's one way ends there after a step, which weighs 0 by default.
    let out = embeddings(&ctx, "fastrp(cliques, direction => 'out')").await;
    let zeros: Vec<i64> = out
        .iter()
        .filter(|(_, v)| v.iter().all(|&x| x == 0.0))
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(zeros, [18, 19, 38, 39, 40]);
}

#[tokio::test]
async fn the_seed_decides() {
    let ctx = session().await;
    let of = |args: &str| format!("fastrp(karate, {args})");
    let one = embeddings(&ctx, &of("seed => 1")).await;
    assert_eq!(embeddings(&ctx, &of("seed => 1")).await, one);
    assert_eq!(embeddings(&session().await, &of("seed => 1")).await, one);
    assert_ne!(embeddings(&ctx, &of("seed => 2")).await, one);
    let unsaid = embeddings(&ctx, "fastrp(karate)").await;
    assert_eq!(embeddings(&ctx, &of("seed => NULL")).await, unsaid);
    assert_ne!(unsaid, one);
}

/// The same bits on 1 thread and 4: the graph built and the query run in
/// each.
#[test]
fn the_thread_count_does_not_matter() {
    let on = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        pool.build().unwrap().install(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let ctx = session().await;
                embeddings(&ctx, "fastrp(karate, weight => w, seed => 3)").await
            })
        })
    };
    assert_eq!(on(1), on(4));
}

/// Members of one club are closer than members of the two; nodes of one
/// clique nearly alike, and of two unrelated.
#[tokio::test]
async fn near_nodes_have_near_embeddings() {
    let ctx = session().await;
    let clubs =
        "SELECT x.club = y.club AS same, avg(1 - cosine_distance(a.embedding, b.embedding)) \
         FROM e a JOIN e b ON a.id < b.id JOIN members x ON x.id = a.id \
         JOIN members y ON y.id = b.id GROUP BY same ORDER BY same";
    let got = rows(
        &ctx,
        &format!("WITH e AS (SELECT * FROM fastrp(karate, seed => 42)) {clubs}"),
    )
    .await;
    let average = |row: &str| row.split(' ').nth(1).unwrap().parse::<f64>().unwrap();
    let (across, within) = (average(&got[0]), average(&got[1]));
    assert!(got[0].starts_with("false") && got[1].starts_with("true"));
    assert!(within > across + 0.2, "{within} within, {across} across");

    let got = embeddings(&ctx, "fastrp(cliques, seed => 42)").await;
    for (a, x) in &got[..40] {
        for (b, y) in &got[..40] {
            let c = cosine(x, y);
            match a / 20 == b / 20 {
                true => assert!(c > 0.95, "{a} and {b}: {c}"),
                false => assert!(c.abs() < 0.3, "{a} and {b}: {c}"),
            }
        }
    }
}

#[tokio::test]
async fn weights_and_directions() {
    let ctx = session().await;
    let of = |args: &str| format!("fastrp(karate, seed => 5{args})");
    let plain = embeddings(&ctx, &of("")).await;
    // Only the proportions of the weights count.
    assert_eq!(embeddings(&ctx, &of(", weight => 1")).await, plain);
    let weighted = embeddings(&ctx, &of(", weight => w")).await;
    assert_eq!(embeddings(&ctx, &of(", weight => w * 4")).await, weighted);
    assert_ne!(weighted, plain);
    // 'both' is the default; 'in' is 'out' of the graph reversed.
    assert_eq!(embeddings(&ctx, &of(", direction => 'both'")).await, plain);
    let inward = embeddings(&ctx, &of(", direction => 'in', weight => w")).await;
    let def = GraphDef {
        name: "reversed".into(),
        edges: EdgeTable::new(TableReference::bare("ties"), "dst", "src"),
        vertices: Some(VertexTable::new(TableReference::bare("members"), "id")),
    };
    create_graph(&ctx, def, false, false).await.unwrap();
    let reversed = "fastrp(reversed, seed => 5, direction => 'out', weight => w)";
    assert_eq!(embeddings(&ctx, reversed).await, inward);
}

/// `exclude =>`, `exclude_edges =>`, `partition =>` and `algorithms()`, as
/// every per-node function has them.
#[tokio::test]
async fn composes_as_a_per_node_function() {
    let ctx = session().await;
    // Without 20 to 39, the first clique is alone in the graph.
    let got = embeddings(
        &ctx,
        "fastrp(cliques, dimensions => 16, exclude => (SELECT id FROM points WHERE id >= 20))",
    )
    .await;
    assert_eq!(got.len(), 20);
    assert!(cosine(&got[0].1, &got[19].1) > 0.9);
    let cut = "exclude_edges => (SELECT src, dst FROM joined WHERE src = 0)";
    let got = embeddings(&ctx, &format!("fastrp(cliques, {cut})")).await;
    assert_eq!(got.len(), 41);
    assert!(got[0].1.iter().all(|&x| x == 0.0));
    // One run per month, over the nodes of its edges.
    let got = rows(
        &ctx,
        "SELECT month, id, array_length(embedding) FROM fastrp(team, dimensions => 3, partition \
         => month) ORDER BY month, id",
    )
    .await;
    assert_eq!(
        got,
        ["1 a 3", "1 b 3", "1 c 3", "2 a 3", "2 b 3", "2 c 3", "2 d 3"]
    );
    let got = batches(
        &ctx,
        "SELECT * FROM algorithms(karate, degree(direction => 'both'), short => fastrp(dimensions \
         => 4, seed => 42), fastrp())",
    )
    .await;
    let schema = got[0].schema();
    let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
    assert_eq!(names, ["id", "degree", "short", "embedding"]);
}

/// The column in SQL: elements, length, distance, `unnest`, a sort with a
/// limit, a table, and Parquet.
#[tokio::test]
async fn the_embedding_is_a_list_in_sql() {
    let ctx = session().await;
    let call = "fastrp(karate, dimensions => 4, seed => 42)";
    assert_eq!(
        rows(
            &ctx,
            &format!(
                "SELECT round(embedding[1], 4), round(embedding[-1], 4), array_length(embedding), \
                 cardinality(embedding) FROM {call} WHERE id = 0"
            )
        )
        .await,
        ["0.9093 -0.5658 4 4"]
    );
    assert_eq!(
        rows(
            &ctx,
            &format!(
                "SELECT count(*), round(sum(x), 3) FROM (SELECT id, unnest(embedding) AS x FROM \
                 {call} WHERE id < 2)"
            )
        )
        .await,
        ["8 5.599"]
    );
    // The nearest to member 0, from numpy at 128 dimensions.
    let nearest = "WITH e AS (SELECT * FROM fastrp(karate, seed => 42)) \
         SELECT b.id, round(1 - cosine_distance(a.embedding, b.embedding), 3) AS similarity \
         FROM e a JOIN e b ON a.id = 0 AND b.id <> 0 ORDER BY similarity DESC, b.id LIMIT 4";
    assert_eq!(
        rows(&ctx, nearest).await,
        ["11 0.959", "17 0.949", "21 0.949", "1 0.938"]
    );
    // Zeros have no direction.
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM fastrp(cliques) a JOIN fastrp(cliques) b ON a.id = 40 \
             WHERE cosine_distance(a.embedding, b.embedding) < 2"
        )
        .await,
        ["0"]
    );
    // Written to Parquet and read back: the same type and floats.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("embeddings.parquet").display().to_string();
    batches(&ctx, &format!("COPY (SELECT * FROM {call}) TO '{path}'")).await;
    let got = embeddings(&ctx, &format!("'{path}'")).await;
    assert_eq!(got, embeddings(&ctx, call).await);
}

#[tokio::test]
async fn refuses_what_it_cannot_run() {
    let ctx = session().await;
    let list = "fastrp(iteration_weights =>) must be a list of 1 to 16 numbers, such as [0.0, \
                1.0, 1.0]; got ";
    for (args, want) in [
        ("iteration_weights => 3", format!("{list}3")),
        ("iteration_weights => []", format!("{list}[]")),
        ("iteration_weights => [1, 'a']", format!("{list}[1, 'a']")),
        ("iteration_weights => [1, NULL]", format!("{list}[1, NULL]")),
        ("iteration_weights => NULL", format!("{list}NULL")),
        (
            "dimensions => 0",
            "fastrp(dimensions =>) must be between 1 and 4096; got 0".to_string(),
        ),
        (
            "normalization_strength => 9",
            "fastrp(normalization_strength =>) must be between -5 and 5; got 9".to_string(),
        ),
        (
            "embedding_dimension => 64",
            "fastrp() has no parameter 'embedding_dimension'; did you mean 'dimensions'? Its \
             parameters are: dimensions, iteration_weights, normalization_strength, weight, \
             direction, seed, exclude, exclude_edges, partition"
                .to_string(),
        ),
    ] {
        let got = error(&ctx, &format!("SELECT * FROM fastrp(karate, {args})")).await;
        assert!(got.starts_with(&want), "{args}:\n{got}");
    }
    // Another function's parameters take no list.
    let got = error(&ctx, "SELECT * FROM pagerank(karate, damping => [1])").await;
    assert!(got.contains("must be a literal"), "{got}");
}

#[tokio::test]
async fn is_listed_and_explained() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT p['name'], p['type'], p['default'] FROM (SELECT unnest(parameters) AS p \
             FROM ursa_functions() WHERE name = 'fastrp') LIMIT 6"
        )
        .await,
        [
            "dimensions integer 128",
            "iteration_weights list of numbers [0.0, 1.0, 1.0]",
            "normalization_strength number 0.0",
            "weight expression NULL",
            "direction string 'both'",
            "seed integer or NULL NULL",
        ]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT o['name'], o['type'], networkx FROM (SELECT unnest(outputs) AS o, networkx \
             FROM ursa_functions() WHERE name = 'fastrp')"
        )
        .await,
        ["embedding FixedSizeList(dimensions x Float32) NULL"]
    );
    let plan = rows(
        &ctx,
        "EXPLAIN SELECT * FROM fastrp(karate, iteration_weights => [1, 0.5])",
    )
    .await
    .join("\n");
    assert!(
        plan.contains(
            "fastrp(dimensions => 128, iteration_weights => [1.0, 0.5], normalization_strength \
             => 0.0, direction => 'both', seed => NULL)"
        ),
        "{plan}"
    );
}
