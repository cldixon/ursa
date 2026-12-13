//! The locality relabel round-trips through SQL (#172): an index of 65,536
//! edges or more numbers its nodes by in-degree, and every result, read by
//! user id, is the one an index in first-seen order gives (the Python
//! library's build, `ursa_io::build_topology_batches`): the same component
//! labels, counts and reached sets, and PageRank to within its last bits.
//! Per-node rows come out in first-seen order, as before. The seeded
//! community kernels follow the numbering, so their communities may differ:
//! they are checked to be the same on every run and of the same modularity.

use std::collections::HashMap;
use std::sync::Arc;

use datafusion::arrow::array::{
    Array, ArrayRef, Float64Array, Int64Array, UInt32Array, UInt64Array,
};
use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_core::algo::{
    connected_components_strong, connected_components_weak, label_propagation, louvain, pagerank,
    triangle_count, PageRankParams,
};
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::new_session;

/// 100,000 skewed edges over about 6,000 nodes with gappy ids, the low ones
/// drawn most, so the in-degree order is far from the first-seen one.
fn edges() -> (Vec<i64>, Vec<i64>) {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    (0..100_000)
        .map(|_| {
            let a = next(6_000).min(next(6_000));
            let b = next(6_000).min(next(6_000)).min(next(6_000));
            (a as i64 * 7 + 3, b as i64 * 7 + 3)
        })
        .unzip()
}

/// Each row's `id` and column `column`, from `sql`.
async fn by_id<T: Copy>(
    ctx: &SessionContext,
    sql: &str,
    column: &str,
    value: impl Fn(&ArrayRef, usize) -> T,
) -> Vec<(i64, T)> {
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut rows = Vec::new();
    for b in &batches {
        let ids = b.column_by_name("id").unwrap();
        let ids = ids.as_any().downcast_ref::<Int64Array>().unwrap();
        let values = b.column_by_name(column).unwrap();
        for i in 0..b.num_rows() {
            rows.push((ids.value(i), value(values, i)));
        }
    }
    rows
}

fn label(a: &ArrayRef, i: usize) -> u32 {
    // Triangle counts are 64-bit (URSA-68); the ones here fit 32.
    match a.as_any().downcast_ref::<UInt64Array>() {
        Some(wide) => u32::try_from(wide.value(i)).unwrap(),
        None => a.as_any().downcast_ref::<UInt32Array>().unwrap().value(i),
    }
}

#[tokio::test]
async fn results_by_user_id_are_those_of_an_unrelabelled_index() {
    let (src, dst) = edges();
    let (src, dst): (ArrayRef, ArrayRef) = (
        Arc::new(Int64Array::from(src)),
        Arc::new(Int64Array::from(dst)),
    );
    let ctx = new_session();
    let schema = Arc::new(Schema::new(vec![
        Field::new("src", DataType::Int64, false),
        Field::new("dst", DataType::Int64, false),
    ]));
    let batch = RecordBatch::try_new(schema, vec![src.clone(), dst.clone()]).unwrap();
    ctx.register_batch("e", batch).unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "g".into(),
        edges: EdgeTable::new(TableReference::bare("e"), "src", "dst"),
        vertices: None,
    });

    // The reference: the first-seen build, and its kernels.
    let (plain, ids) = ursa_io::build_topology_batches(&[(src.as_ref(), dst.as_ref())]).unwrap();
    assert!(plain.n_edges() >= 1 << 16);
    let user = ids.user_id_array();
    let user = user.as_any().downcast_ref::<Int64Array>().unwrap();
    let keyed = |values: Vec<u32>| -> Vec<(i64, u32)> {
        (0..values.len())
            .map(|v| (user.value(v), values[v]))
            .collect()
    };

    // Per-node rows in first-seen order, and the same labels by user id.
    for (sql, column, expected) in [
        (
            "SELECT * FROM connected_components(g)",
            "connected_components",
            keyed(connected_components_weak(&plain, None)),
        ),
        (
            "SELECT * FROM connected_components(g, mode => 'strong')",
            "connected_components",
            keyed(connected_components_strong(&plain, None)),
        ),
        (
            "SELECT * FROM triangle_count(g)",
            "triangle_count",
            keyed(
                triangle_count(&plain, None)
                    .into_iter()
                    .map(|c| u32::try_from(c).unwrap())
                    .collect(),
            ),
        ),
    ] {
        assert_eq!(by_id(&ctx, sql, column, label).await, expected, "{sql}");
    }
    // Communities: the same on a second run, a row per node in first-seen
    // order, and a modularity within 0.02 of the first-seen build's.
    let modularity = |labels: &[u32]| {
        let out = plain.out();
        let (mut intra, mut sums) = (0.0f64, HashMap::new());
        for u in 0..plain.n_nodes() as u32 {
            for &v in out.neighbors(u) {
                let (a, b) = (labels[u as usize], labels[v as usize]);
                *sums.entry(a).or_insert(0.0f64) += 1.0;
                *sums.entry(b).or_insert(0.0f64) += 1.0;
                intra += if a == b { 2.0 } else { 0.0 };
            }
        }
        let m2 = 2.0 * plain.n_edges() as f64;
        intra / m2 - sums.values().map(|s| (s / m2) * (s / m2)).sum::<f64>()
    };
    for (sql, column, reference) in [
        (
            "SELECT * FROM louvain(g, seed => 1)",
            "louvain",
            louvain(&plain, None, 1.0, Some(1), false),
        ),
        (
            "SELECT * FROM louvain(g, seed => 1, parallel => true)",
            "louvain",
            louvain(&plain, None, 1.0, Some(1), true),
        ),
        (
            "SELECT * FROM label_propagation(g, seed => 1)",
            "label_propagation",
            label_propagation(&plain, None, 20, Some(1), false).labels,
        ),
        (
            "SELECT * FROM label_propagation(g, seed => 1, parallel => true)",
            "label_propagation",
            label_propagation(&plain, None, 20, Some(1), true).labels,
        ),
    ] {
        let got = by_id(&ctx, sql, column, label).await;
        assert_eq!(got, by_id(&ctx, sql, column, label).await, "{sql}: twice");
        let ids: Vec<i64> = got.iter().map(|r| r.0).collect();
        assert_eq!(
            ids,
            (0..user.len()).map(|v| user.value(v)).collect::<Vec<_>>()
        );
        let labels: Vec<u32> = got.iter().map(|r| r.1).collect();
        let (q, q_plain) = (modularity(&labels), modularity(&reference));
        assert!(
            (q - q_plain).abs() <= 0.02,
            "{sql}: modularity {q} vs {q_plain}"
        );
    }
    // The ranks, to within their last bits.
    let ranks = pagerank(&plain, None, PageRankParams::default()).scores;
    let got = by_id(&ctx, "SELECT * FROM pagerank(g)", "pagerank", |a, i| {
        a.as_any().downcast_ref::<Float64Array>().unwrap().value(i)
    })
    .await;
    assert_eq!(got.len(), ranks.len());
    for (v, (id, x)) in got.into_iter().enumerate() {
        assert_eq!(id, user.value(v));
        assert!(
            (x - ranks[v]).abs() <= 1e-12 * ranks[v],
            "{id}: {x} vs {}",
            ranks[v]
        );
    }
    // A traversal reaches the same nodes, at the same distances.
    let hub = user.value(0);
    let sql = format!("SELECT id, distance FROM hop(g, seeds => [{hub}], steps => 2)");
    let batches = ctx.sql(&sql).await.unwrap().collect().await.unwrap();
    let mut got = HashMap::new();
    for b in &batches {
        let ids = b.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        let d = b.column(1).as_any().downcast_ref::<Int64Array>().unwrap();
        for i in 0..b.num_rows() {
            assert!(got.insert(ids.value(i), d.value(i)).is_none());
        }
    }
    let (_, reached, distance) =
        ursa_core::algo::k_hop_distances_masked(&plain, None, &[0], 2, ursa_core::Direction::Out);
    let expected: HashMap<i64, i64> = reached
        .iter()
        .zip(&distance)
        .map(|(&r, &d)| (user.value(r as usize), i64::from(d)))
        .collect();
    assert_eq!(got, expected);
}

/// The `id` column of a relabelled index (URSA-76): every per-node result
/// has the rows, in the order, of an index that was not relabelled, string
/// ids and several columns included; and each result gathers its own id
/// column into that order (the index keeps no second copy of the ids).
#[tokio::test]
async fn a_relabelled_index_gives_each_result_its_ids_in_original_order() {
    use datafusion::arrow::array::StringArray;
    use datafusion::arrow::compute::concat_batches;

    let (src, dst) = edges();
    let named = |ids: Vec<i64>| -> ArrayRef {
        Arc::new(StringArray::from_iter_values(
            ids.iter().map(|id| format!("n{id}")),
        ))
    };
    let schema = Arc::new(Schema::new(vec![
        Field::new("src", DataType::Utf8, false),
        Field::new("dst", DataType::Utf8, false),
    ]));
    let batch = RecordBatch::try_new(schema, vec![named(src), named(dst)]).unwrap();
    let ctx = new_session();
    ctx.register_batch("rows", batch).unwrap();
    // The edges are a Parquet file, not a table in memory: an index over a
    // file is kept for the session, one over a table in memory is not.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edges.parquet");
    for sql in [
        format!("COPY rows TO '{}' STORED AS PARQUET", path.display()),
        format!("CREATE VIEW e AS SELECT * FROM '{}'", path.display()),
    ] {
        ctx.sql(&sql).await.unwrap().collect().await.unwrap();
    }
    registry_of(&ctx).put(GraphDef {
        name: "g".into(),
        edges: EdgeTable::new(TableReference::bare("e"), "src", "dst"),
        vertices: None,
    });
    let run = |sql: &'static str| {
        let ctx = ctx.clone();
        async move {
            let frame = ctx.sql(sql).await.unwrap();
            let schema = Arc::new(frame.schema().as_arrow().clone());
            concat_batches(&schema, &frame.collect().await.unwrap()).unwrap()
        }
    };
    let queries = [
        "SELECT * FROM degree(g, direction => 'both')",
        "SELECT * FROM connected_components(g)",
        "SELECT * FROM triangle_count(g)",
        "SELECT * FROM algorithms(g, degree(direction => 'in'), triangle_count(), \
         connected_components(mode => 'strong'))",
        // Strings with nulls (a node with no neighbour).
        "SELECT * FROM neighbors_agg(g, values => (SELECT DISTINCT src, src AS name FROM e), \
         agg => 'max')",
    ];
    let mut relabelled = Vec::new();
    for sql in queries {
        relabelled.push(run(sql).await);
    }
    let builds = ursa_engine::graph::index_builds(&ctx);
    let relabel = |value: &str| {
        let state = ctx.state_ref();
        let mut state = state.write();
        let options = state.config_mut().options_mut();
        options.set("ursa.relabel", value).unwrap();
    };
    relabel("false");
    for (sql, relabelled) in queries.into_iter().zip(&relabelled) {
        let plain = run(sql).await;
        assert!(plain.num_rows() > 5_000, "{sql}");
        assert_eq!(&plain, relabelled, "{sql}");
    }
    assert!(ursa_engine::graph::index_builds(&ctx) > builds);

    // The index keeps no id column in original order: each result gathers
    // its own (equal ids, at another address), so nothing holds a second copy
    // of every id once the results are gone.
    relabel("true");
    let bytes = |batch: &RecordBatch| batch.column(0).to_data().buffers()[1].as_ptr();
    let again = run(queries[0]).await;
    assert_eq!(again, relabelled[0]);
    assert_ne!(bytes(&again), bytes(&relabelled[0]));
    assert_ne!(bytes(&again), bytes(&relabelled[1]));

    // A query that reads some of the columns (URSA-76) has them as the whole
    // result does, in its order.
    let several = &relabelled[3];
    let some = run(
        "SELECT triangle_count, degree FROM algorithms(g, degree(direction => 'in'), \
         triangle_count(), connected_components(mode => 'strong'))",
    )
    .await;
    assert_eq!(some.column(0), several.column(2));
    assert_eq!(some.column(1), several.column(1));
    let ids = run("SELECT id FROM triangle_count(g)").await;
    assert_eq!(ids.column(0), several.column(0));
    let count = run("SELECT count(*) FROM connected_components(g)").await;
    let count = count
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(count.value(0) as usize, several.num_rows());
}
