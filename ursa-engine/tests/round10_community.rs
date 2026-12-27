//! Options of the community functions in SQL (URSA-193):
//! `label_propagation`'s `labels`, `fixed` and `weight`, and `louvain`'s
//! `level` and `initial`.
//!
//! Label propagation is randomized, so its tests are cases with one answer
//! and properties every answer has. The references are python-igraph 1.0.0,
//! `community_label_propagation(initial=, fixed=)` run 300 times (what every
//! run agrees on), and NetworkX 3.7, `nx.community.modularity`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::{Array, AsArray};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::{DataType, Float64Type, Int64Type};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, sql: &str, vertices: Option<VertexTable>) {
    let table = format!("{graph}_edges");
    ctx.sql(&format!("CREATE VIEW {table} AS {sql}"))
        .await
        .unwrap();
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices,
    });
}

/// - `karate` and `lesmis` (weighted);
/// - `planted`: 4,000 edges over 1,000 nodes, three in four inside a group of
///   25, with parallel rows and self-loops;
/// - `cliques`: 0-3 and 4-7, all joined, and the edge 3-4;
/// - `towns`: string ids; A-B-C-D-E in a line, D-E a weak road and C-D a
///   strong one, a loop at D; X-Y apart; and Q, on no road, from the vertex
///   table.
async fn session() -> SessionContext {
    let ctx = new_session();
    for graph in ["karate", "lesmis"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(format!("{graph}_edges.csv"));
        let sql = format!("SELECT * FROM '{}'", path.display());
        define(&ctx, graph, &sql, None).await;
    }
    define(
        &ctx,
        "planted",
        "SELECT src, dst, 1 + (src * 7 + dst * 13) % 5 AS weight, i % 2 AS half FROM (SELECT i, \
         (i * 7919) % 1000 AS src, CASE WHEN i % 4 = 0 THEN (i * 104729 + 17) % 1000 \
         ELSE ((i * 7919) % 1000) / 25 * 25 + (i * 31 + i / 1000 * 11) % 25 END AS dst \
         FROM generate_series(0, 3999) AS t(i))",
        None,
    )
    .await;
    define(
        &ctx,
        "cliques",
        "SELECT * FROM (VALUES (0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3), (4, 5), (4, 6), \
         (4, 7), (5, 6), (5, 7), (6, 7), (3, 4)) AS t(src, dst)",
        None,
    )
    .await;
    ctx.sql(
        "CREATE VIEW places AS SELECT * FROM (VALUES ('A'), ('B'), ('C'), ('D'), ('E'), ('X'), \
         ('Y'), ('Q')) AS t(id)",
    )
    .await
    .unwrap();
    define(
        &ctx,
        "towns",
        "SELECT * FROM (VALUES ('A', 'B', 5.0), ('B', 'C', 1.0), ('C', 'D', 9.0), \
         ('D', 'E', 2.0), ('D', 'D', 0.5), ('X', 'Y', 1.0)) AS t(src, dst, km)",
        Some(VertexTable::new(TableReference::bare("places"), "id")),
    )
    .await;
    ctx
}

fn notices(ctx: &SessionContext) -> Arc<Mutex<Vec<String>>> {
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    said
}

fn taken(said: &Mutex<Vec<String>>) -> Vec<String> {
    std::mem::take(&mut *said.lock().unwrap())
}

async fn batches(ctx: &SessionContext, sql: &str) -> Vec<RecordBatch> {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

async fn table(ctx: &SessionContext, sql: &str) -> String {
    let rows = batches(ctx, sql).await;
    pretty_format_batches(&rows).unwrap().to_string()
}

/// The `(id, label)` rows of `sql`, ids integers and labels as text.
async fn labels(ctx: &SessionContext, sql: &str) -> BTreeMap<i64, Option<String>> {
    let rows = labels_by_id(ctx, sql).await.into_iter();
    rows.map(|(id, label)| (id.parse().unwrap(), label))
        .collect()
}

/// The `(id, label)` rows of `sql`, as text.
async fn labels_by_id(ctx: &SessionContext, sql: &str) -> BTreeMap<String, Option<String>> {
    let mut out = BTreeMap::new();
    for b in batches(ctx, sql).await {
        let ids = cast(b.column(0), &DataType::Utf8).unwrap();
        let labels = cast(b.column(1), &DataType::Utf8).unwrap();
        let labels = labels.as_string::<i32>();
        for (i, id) in ids.as_string::<i32>().iter().enumerate() {
            let (id, label) = (id.unwrap().to_string(), labels.is_valid(i));
            let label = label.then(|| labels.value(i).to_string());
            assert!(out.insert(id, label).is_none(), "{sql}: an id twice");
        }
    }
    out
}

async fn number(ctx: &SessionContext, sql: &str) -> f64 {
    let rows = batches(ctx, sql).await;
    let row = rows.iter().find(|b| b.num_rows() == 1).unwrap();
    cast(row.column(0), &DataType::Float64)
        .unwrap()
        .as_primitive::<Float64Type>()
        .value(0)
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

const TWO_KNOWN: &str = "labels => (SELECT * FROM (VALUES (0, 'good'), (7, 'bad')) AS t(id, l))";

/// Two cliques, one node known in each: each fills its own, for every seed.
/// (igraph gives a clique to the wrong label in some runs, when the bridge
/// is crossed before the clique is filled.)
#[tokio::test]
async fn known_labels_fill_their_own_side() {
    let ctx = session().await;
    for seed in 0..20 {
        for more in [
            "",
            ", fixed => false",
            ", parallel => true",
            ", weight => 2.0",
        ] {
            let sql = format!(
                "SELECT id, label_propagation FROM label_propagation(cliques, {TWO_KNOWN}, \
                 seed => {seed}{more})"
            );
            let got = labels(&ctx, &sql).await;
            for (id, label) in got {
                let want = if id < 4 { "good" } else { "bad" };
                assert_eq!(label.as_deref(), Some(want), "{sql}: {id}");
            }
        }
    }
}

/// A node no label reaches, on a component of its own or on no edge, is
/// NULL. The label's type is the column's.
#[tokio::test]
async fn labels_keep_their_type_and_stop_at_a_gap() {
    let ctx = session().await;
    let of = |label: &str| {
        format!(
            "SELECT id, label_propagation AS label, arrow_typeof(label_propagation) AS type \
             FROM label_propagation(towns, labels => (SELECT id, {label} AS l FROM places \
             WHERE id = 'B')) ORDER BY id"
        )
    };
    assert_eq!(
        table(&ctx, &of("DATE '2026-01-02'")).await,
        "\
+----+------------+--------+
| id | label      | type   |
+----+------------+--------+
| A  | 2026-01-02 | Date32 |
| B  | 2026-01-02 | Date32 |
| C  | 2026-01-02 | Date32 |
| D  | 2026-01-02 | Date32 |
| E  | 2026-01-02 | Date32 |
| Q  |            | Date32 |
| X  |            | Date32 |
| Y  |            | Date32 |
+----+------------+--------+"
    );
    // An integer past 2^53, which no float holds, and a boolean.
    for (label, shown) in [("9007199254740993", "9007199254740993"), ("true", "true")] {
        let got = table(&ctx, &of(label)).await;
        assert_eq!(got.matches(&format!("| {shown} ")).count(), 5, "{got}");
    }
    // An unsigned label is the label, not its place among them.
    let got = table(&ctx, &of("arrow_cast(77, 'UInt32')")).await;
    assert_eq!(got.matches("| 77 ").count(), 5, "{got}");
    // No label at all: a query of no rows, and a NULL one.
    for labels in [
        "SELECT id, 'x' FROM places WHERE id = 'none'",
        "SELECT id, CAST(NULL AS VARCHAR) FROM places",
    ] {
        let sql = format!(
            "SELECT count(*) AS n, count(label_propagation) AS labelled \
             FROM label_propagation(towns, labels => ({labels}))"
        );
        assert_eq!(
            table(&ctx, &sql).await,
            "\
+---+----------+
| n | labelled |
+---+----------+
| 8 | 0        |
+---+----------+"
        );
    }
}

/// Karate with only the two leaders known: the nodes every one of igraph's
/// 300 runs agrees on, and the fixed ones stay.
#[tokio::test]
async fn karates_leaders_draw_their_followers() {
    let ctx = session().await;
    for seed in 0..10 {
        let got = labels(
            &ctx,
            &format!(
                "SELECT id, label_propagation FROM label_propagation(karate, seed => {seed}, \
                 labels => (SELECT * FROM (VALUES (0, 'hi'), (33, 'officer')) AS t(id, l)))"
            ),
        )
        .await;
        for id in [0, 4, 5, 6, 10, 11, 16] {
            assert_eq!(got[&id].as_deref(), Some("hi"), "{seed}: {id}");
        }
        for id in [14, 33] {
            assert_eq!(got[&id].as_deref(), Some("officer"), "{seed}: {id}");
        }
        assert!(got.values().all(Option::is_some));
    }
}

/// On a larger graph: fixed labels stay, free ones can be outvoted, and no
/// node that may change has more votes for another label than for its own.
#[tokio::test]
async fn known_labels_settle_by_majority() {
    let ctx = session().await;
    let known: HashMap<i64, String> = (0..1000)
        .filter(|v| v % 9 == 0)
        .map(|v| (v, format!("group {}", (v / 25 + v % 2) % 40)))
        .collect();
    let values: Vec<String> = known.iter().map(|(v, l)| format!("({v}, '{l}')")).collect();
    let query = format!(
        "labels => (SELECT * FROM (VALUES {}) AS t(id, l))",
        values.join(", ")
    );
    for weight in [None, Some("weight")] {
        let edges = batches(
            &ctx,
            &format!(
                "SELECT src, dst, CAST({} AS BIGINT) FROM planted_edges",
                weight.unwrap_or("1")
            ),
        )
        .await;
        let given = weight.map_or(String::new(), |w| format!(", weight => {w}"));
        let mut moved = 0;
        for fixed in [true, false] {
            let sql = format!(
                "SELECT id, label_propagation FROM label_propagation(planted, {query}{given}, \
                 fixed => {fixed}, seed => 4)"
            );
            let got = labels(&ctx, &sql).await;
            let mut votes: HashMap<i64, HashMap<&str, i64>> = HashMap::new();
            for b in &edges {
                let ints = |c: usize| b.column(c).as_primitive::<Int64Type>().values();
                for ((&u, &v), &w) in ints(0).iter().zip(ints(1)).zip(ints(2)) {
                    for (a, b) in [(u, v), (v, u)] {
                        let label = got[&b].as_deref().unwrap();
                        *votes.entry(a).or_default().entry(label).or_default() += w;
                    }
                }
            }
            for (v, label) in &got {
                let label = label.as_deref().unwrap();
                match known.get(v) {
                    Some(k) if fixed => assert_eq!(label, k, "{v}"),
                    k => {
                        moved += usize::from(k.is_some_and(|k| k != label));
                        let most = votes[v].values().max().unwrap();
                        assert_eq!(votes[v].get(label), Some(most), "{sql}: {v}");
                    }
                }
            }
        }
        assert!(moved > 0, "a free label is outvoted");
    }
}

/// B and E known, on the line A-B-C-D-E. C is a step from B, and D from E, so
/// each starts, and unweighted stays, with the nearest. By weight the strong
/// road C-D joins those two in one label, whichever moves first.
#[tokio::test]
async fn a_vote_counts_its_edges_weight() {
    let ctx = session().await;
    let known = "labels => (SELECT * FROM (VALUES ('B', 'west'), ('E', 'east')) AS t(id, l))";
    let of = |more: &str| {
        format!(
            "SELECT string_agg(label_propagation, ' ' ORDER BY id) AS a_to_e \
             FROM label_propagation(towns, {known}{more}) WHERE id < 'F'"
        )
    };
    let unweighted = table(&ctx, &of("")).await;
    assert!(
        unweighted.contains("west west west east east"),
        "{unweighted}"
    );
    let weighted = labels_of_line(&ctx, &of(", weight => km, seed => 1")).await;
    assert!(
        ["west west west west east", "west west east east east"].contains(&weighted.as_str()),
        "{weighted}"
    );
    // Without the road D-E's weight, nothing goes along it.
    let cut = labels_of_line(
        &ctx,
        &of(", weight => CASE WHEN dst = 'E' THEN 0 ELSE km END"),
    )
    .await;
    assert_eq!(cut, "west west west west east");

    // Without labels: weights of 1 change nothing, and node 3, held to the
    // other clique by one heavy edge, goes with it.
    let own = "SELECT id, label_propagation FROM label_propagation(planted, seed => 2";
    let plain = labels(&ctx, &format!("{own})")).await;
    let ones = labels(&ctx, &format!("{own}, weight => 1)")).await;
    assert_eq!(plain, ones);
    let weighted = labels(&ctx, &format!("{own}, weight => weight)")).await;
    assert_ne!(plain, weighted);
    let heavy = labels(
        &ctx,
        "SELECT id, label_propagation FROM label_propagation(cliques, seed => 1, \
         weight => CASE WHEN src = 3 THEN 100 ELSE 1 END)",
    )
    .await;
    assert_eq!(heavy[&3], heavy[&4]);
}

async fn labels_of_line(ctx: &SessionContext, sql: &str) -> String {
    let rows = batches(ctx, sql).await;
    let column = cast(rows[0].column(0), &DataType::Utf8).unwrap();
    column.as_string::<i32>().value(0).to_string()
}

#[tokio::test]
async fn ids_not_in_the_graph_are_skipped_with_a_notice() {
    let ctx = session().await;
    let said = notices(&ctx);
    let rows = "(SELECT * FROM (VALUES (0, 1), (90, 1), (91, 2), (NULL, 3)) AS t(id, l))";
    for (call, notice) in [
        (
            format!("label_propagation(cliques, labels => {rows})"),
            "label_propagation(labels =>): skipped 2 ids from the query that are not nodes of \
             graph 'cliques'",
        ),
        (
            format!("louvain(cliques, initial => {rows})"),
            "louvain(initial =>): skipped 2 ids from the query that are not nodes of graph \
             'cliques'",
        ),
    ] {
        batches(&ctx, &format!("SELECT * FROM {call}")).await;
        assert_eq!(taken(&said), [notice]);
    }
}

/// The levels nest, score no lower from each to the next, and end at the
/// result of the call without a level, which a level past the last gives
/// too, saying how many there are.
#[tokio::test]
async fn louvain_levels_lead_to_the_result() {
    let ctx = session().await;
    let said = notices(&ctx);
    for (graph, args, levels) in [
        ("karate", "", 2),
        ("lesmis", ", weight => weight", 2),
        ("planted", "", 4),
        ("planted", ", weight => weight, resolution => 0.5", 4),
    ] {
        let at = |level: &str| {
            format!("SELECT id, louvain FROM louvain({graph}{args}, seed => 3, level => {level})")
        };
        let result = labels_by_id(
            &ctx,
            &format!("SELECT id, louvain FROM louvain({graph}{args}, seed => 3)"),
        )
        .await;
        assert_eq!(labels_by_id(&ctx, &at("NULL")).await, result);
        assert_eq!(taken(&said), Vec::<String>::new());
        assert_eq!(labels_by_id(&ctx, &at("99")).await, result);
        assert_eq!(
            taken(&said),
            [format!(
                "louvain(level => 99): there are {levels} levels, 0 to {}, so this is the last",
                levels - 1
            )]
        );
        let mut finer: Option<(BTreeMap<_, _>, f64)> = None;
        for level in 0..levels {
            let sql = at(&level.to_string());
            let these = labels_by_id(&ctx, &sql).await;
            let resolution = match args.contains("resolution") {
                true => args.to_string(),
                false => format!("{args}, resolution => 1.0"),
            };
            let q = number(
                &ctx,
                &format!(
                    "SELECT modularity FROM modularity({graph}{resolution}, communities => ({sql}))"
                ),
            )
            .await;
            if let Some((finer, before)) = finer {
                assert!(q >= before, "{sql}: {before} to {q}");
                let mut inside = HashMap::new();
                for (id, f) in &finer {
                    assert_eq!(inside.entry(f).or_insert(&these[id]), &&these[id], "{sql}");
                }
                assert!(finer != these, "{sql}");
            }
            finer = Some((these, q));
        }
        assert_eq!(finer.unwrap().0, result);
    }
    taken(&said);
    // In algorithms(), one column a level; and a graph in which nothing
    // merges has one.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(DISTINCT fine) > count(DISTINCT coarse) AS merged FROM \
             algorithms(karate, fine => louvain(level => 0), coarse => louvain(level => 1))"
        )
        .await,
        "\
+--------+
| merged |
+--------+
| true   |
+--------+"
    );
    batches(
        &ctx,
        "SELECT * FROM louvain(towns, level => 5, exclude => (SELECT id FROM places WHERE id < 'Y'))",
    )
    .await;
    assert_eq!(
        taken(&said),
        ["louvain(level => 5): there is 1 level, 0, so this is the last"]
    );
}

/// The partitions Louvain starts from, scored by NetworkX, and its result,
/// which scores no lower.
#[tokio::test]
async fn louvain_refines_a_partition() {
    let ctx = session().await;
    let score = |graph: &str, sql: &str| {
        format!("SELECT modularity FROM modularity({graph}, communities => ({sql}))")
    };
    for (given, networkx) in [
        (
            "SELECT id, id % 2 AS c FROM degree(karate)",
            -8.218277449054123e-05,
        ),
        (
            "SELECT id, CASE WHEN id IN (0, 1, 2, 3, 7, 12, 13, 17, 19, 21) THEN 5 \
             WHEN id IN (4, 5, 6, 10, 16) THEN 9 ELSE 7 END AS c FROM degree(karate)",
            0.3845332018408941,
        ),
    ] {
        let start = number(&ctx, &score("karate", given)).await;
        assert!((start - networkx).abs() < 1e-12, "{start}");
        for more in ["", ", level => 0", ", parallel => true"] {
            for seed in 0..5 {
                let sql = format!(
                    "SELECT id, louvain FROM louvain(karate, seed => {seed}, \
                     initial => ({given}){more})"
                );
                let end = number(&ctx, &score("karate", &sql)).await;
                assert!(end >= start - 1e-12, "{sql}: {start} to {end}");
            }
        }
    }
    // From the best partition known (igraph's, 0.41979), nothing moves, and
    // the communities keep their numbers.
    let best = "SELECT id, 10 * leiden + 3 AS c FROM leiden(karate, seed => 1)";
    let from = format!("SELECT id, louvain FROM louvain(karate, initial => ({best}))");
    assert_eq!(labels(&ctx, &from).await, labels(&ctx, best).await);
    // Louvain's own result, with weights, scores no lower the second time.
    let own = "SELECT id, louvain FROM louvain(lesmis, weight => weight, seed => 1)";
    let again =
        format!("SELECT id, louvain FROM louvain(lesmis, weight => weight, initial => ({own}))");
    let once = number(&ctx, &score("lesmis, weight => weight", own)).await;
    let twice = number(&ctx, &score("lesmis, weight => weight", &again)).await;
    assert!(once > 0.55 && twice >= once - 1e-12, "{once} to {twice}");
}

/// Yesterday's communities on today's graph: a new node joins one, and both
/// keep their numbers; without `initial` they are numbered afresh.
#[tokio::test]
async fn communities_keep_their_numbers_between_snapshots() {
    let ctx = session().await;
    define(
        &ctx,
        "today",
        "SELECT src, dst FROM cliques_edges UNION ALL SELECT * FROM \
         (VALUES (6, 8), (7, 8), (9, 10)) AS t(src, dst)",
        None,
    )
    .await;
    let sql = "SELECT louvain, array_agg(id ORDER BY id) AS nodes FROM louvain(today, \
               initial => (SELECT id, CASE WHEN id < 4 THEN 12 ELSE 4 END FROM degree(cliques))) \
               GROUP BY louvain ORDER BY min(id)";
    assert_eq!(
        table(&ctx, sql).await,
        "\
+---------+-----------------+
| louvain | nodes           |
+---------+-----------------+
| 12      | [0, 1, 2, 3]    |
| 4       | [4, 5, 6, 7, 8] |
| 13      | [9, 10]         |
+---------+-----------------+"
    );
}

/// With nodes left out the labels are still the caller's, and with
/// `partition` each value's run starts from them; `NULL` is no labels.
#[tokio::test]
async fn the_options_compose() {
    let ctx = session().await;
    let excluded = labels(
        &ctx,
        &format!(
            "SELECT id, label_propagation FROM label_propagation(cliques, {TWO_KNOWN}, \
             exclude => [0, 3])"
        ),
    )
    .await;
    let want = |l: Option<&str>| l.map(String::from);
    assert_eq!(excluded.len(), 6);
    assert_eq!(
        (excluded[&1].clone(), excluded[&5].clone()),
        (None, want(Some("bad")))
    );
    let excluded = labels(
        &ctx,
        "SELECT id, louvain FROM louvain(cliques, exclude => [0], \
         initial => (SELECT id, 50 + id / 4 FROM degree(cliques)))",
    )
    .await;
    assert_eq!(excluded[&1], want(Some("50")));
    assert_eq!(excluded[&7], want(Some("51")));

    // Every label in each half's run is one given, and a fixed one stays.
    for (f, param) in [("label_propagation", "labels"), ("louvain", "initial")] {
        let sql = format!(
            "SELECT count(*) > 1500 AND count(DISTINCT half) = 2 AS runs FROM {f}(planted, \
             partition => half, {param} => (SELECT id, id / 25 FROM degree(planted)))"
        );
        assert!(table(&ctx, &sql).await.contains("| true "), "{sql}");
    }
    for (with, without) in [
        (
            "label_propagation(planted, labels => NULL, weight => NULL, fixed => false)",
            "label_propagation(planted)",
        ),
        (
            "louvain(planted, initial => NULL, level => NULL)",
            "louvain(planted)",
        ),
        (
            "algorithms(planted, louvain(initial => NULL))",
            "louvain(planted)",
        ),
    ] {
        assert_eq!(
            labels(&ctx, &format!("SELECT * FROM {with}")).await,
            labels(&ctx, &format!("SELECT * FROM {without}")).await
        );
    }
}

#[tokio::test]
async fn bad_arguments_are_explained() {
    let ctx = session().await;
    for (call, message) in [
        (
            "label_propagation(cliques, labels => [0, 1])",
            "label_propagation(labels =>) must be a query of two columns, node ids then labels, \
             as labels => (SELECT id, label FROM ...); got [0, 1]",
        ),
        (
            "label_propagation(cliques, labels => (SELECT id FROM degree(cliques)))",
            "label_propagation(labels =>) must be a query of two columns, node ids then labels; \
             it returns 1 columns",
        ),
        (
            "label_propagation(cliques, labels => (SELECT id, [id] FROM degree(cliques)))",
            "label_propagation(labels =>): the labels must be strings, numbers, booleans, dates \
             or times; got a column of type List(Int64)",
        ),
        (
            "label_propagation(cliques, labels => (SELECT 1, 'a' UNION ALL SELECT 1, 'b'))",
            "label_propagation(labels =>) gives node 1 more than one label; give each node one \
             row",
        ),
        (
            "label_propagation(cliques, labels => (SELECT 'a', 'b'))",
            "label_propagation(labels =>): the first column must be node ids of graph 'cliques', \
             which are integers; got 'a'",
        ),
        (
            "louvain(cliques, initial => (SELECT 1, 'a'))",
            "louvain(initial =>): the labels must be integers from 0, as louvain numbers \
             communities; got a column of type Utf8",
        ),
        (
            "louvain(cliques, initial => (SELECT 1, -4))",
            "louvain(initial =>): the labels must be integers from 0, below 2^32; got -4",
        ),
        (
            "louvain(cliques, level => -1)",
            "louvain(level =>) must be a non-negative integer below 2^32, or NULL; got -1",
        ),
        (
            "algorithms(cliques, louvain(initial => (SELECT 1, 1)))",
            "algorithms(): louvain() given node values runs on its own: SELECT * FROM \
             louvain(<graph>, weight => NULL, resolution => 1.0, seed => NULL, parallel => NULL, \
             level => NULL, initial => NULL); join its result on id",
        ),
        (
            "label_propagation(cliques, attribute => club)",
            "label_propagation() has no parameter 'attribute'. Its parameters are: max_iter, \
             weight, seed, parallel, fixed, synchronous, labels, exclude, exclude_edges, partition",
        ),
    ] {
        assert_eq!(error(&ctx, &format!("SELECT * FROM {call}")).await, message);
    }
}
