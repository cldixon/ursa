//! Node ids as views or dictionary keys over the id store
//! (`ursa.id_output`, URSA-78 spike): every query gives the rows, in the
//! order, that it gives with copied strings; only the id columns' type
//! changes, and only for string ids. On graphs relabelled for locality and
//! not, for a per-node algorithm and a GRAPH_TABLE path search.

use std::path::Path;

use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::display::array_value_to_string;
use datafusion::prelude::SessionContext;
use ursa_engine::new_session;

async fn collect(ctx: &SessionContext, sql: &str) -> Vec<RecordBatch> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql).unwrap() {
        batches = ursa_sql::execute(ctx, statement)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
            .collect()
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    batches
}

/// The result of `sql`: its column names, then each row's values as text,
/// a line each (a table's layout would take long over many rows in a debug
/// build).
async fn text(ctx: &SessionContext, sql: &str) -> String {
    let batches = collect(ctx, sql).await;
    let mut lines = Vec::new();
    if let Some(b) = batches.first() {
        let names: Vec<_> = b
            .schema()
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect();
        lines.push(names.join("|"));
    }
    for b in &batches {
        for row in 0..b.num_rows() {
            let values: Vec<String> = b
                .columns()
                .iter()
                .map(|c| array_value_to_string(c, row).unwrap())
                .collect();
            lines.push(values.join("|"));
        }
    }
    lines.join("\n")
}

/// A node table of `nodes` ids and an edge table of `n` edges between them
/// in `dir`, defined as property graph `g` in `ctx`; string ids, some short
/// enough to sit in a view and some not, if `strings`.
async fn graph(ctx: &SessionContext, dir: &Path, n: u64, nodes: u64, strings: bool) {
    let id = |e: &str| match strings {
        true => format!(
            "CASE WHEN {e} % 2 = 0 THEN 'n' || CAST({e} AS VARCHAR) \
             ELSE 'did:plc:' || lpad(CAST({e} AS VARCHAR), 24, 'x') END"
        ),
        false => e.to_string(),
    };
    let plain = new_session();
    let v = dir.join("v.parquet").display().to_string();
    let e = dir.join("e.parquet").display().to_string();
    collect(
        &plain,
        &format!(
            "COPY (SELECT {} AS id, value AS attr FROM generate_series(0, {}) ORDER BY value) \
             TO '{v}'",
            id("value"),
            nodes - 1
        ),
    )
    .await;
    collect(
        &plain,
        &format!(
            "COPY (SELECT {} AS s, {} AS d FROM generate_series(0, {}) ORDER BY value) TO '{e}'",
            id(&format!("((value * 7919) % {nodes})")),
            id(&format!("((value * 104729 + 13) % {nodes})")),
            n - 1
        ),
    )
    .await;
    for sql in [
        format!("CREATE VIEW v AS SELECT * FROM '{v}'"),
        format!("CREATE VIEW e AS SELECT * FROM '{e}'"),
        "CREATE PROPERTY GRAPH g VERTEX TABLES (v KEY (id)) EDGE TABLES (e SOURCE KEY (s) \
         REFERENCES v (id) DESTINATION KEY (d) REFERENCES v (id))"
            .into(),
    ] {
        collect(ctx, &sql).await;
    }
}

/// Queries that read the id column every way an operator can: whole, sorted
/// on it and on a value, limited, filtered, grouped, joined, and a path
/// search's keys and lists.
fn queries(start: &str) -> Vec<String> {
    vec![
        "SELECT * FROM pagerank(g)".into(),
        "SELECT count(*) FROM pagerank(g)".into(),
        "SELECT * FROM pagerank(g) ORDER BY pagerank DESC, id LIMIT 10".into(),
        "SELECT * FROM degree(g) ORDER BY degree DESC LIMIT 10".into(),
        "SELECT * FROM degree(g) ORDER BY id".into(),
        "SELECT id FROM degree(g) WHERE degree > 8 ORDER BY id DESC".into(),
        "SELECT count(*), count(DISTINCT id), min(id), max(id) FROM degree(g)".into(),
        "SELECT substr(CAST(id AS VARCHAR), 1, 3) AS p, count(*) FROM degree(g) GROUP BY p \
         ORDER BY p".into(),
        "SELECT d.id, d.degree, v.attr FROM degree(g) d JOIN v ON d.id = v.id ORDER BY v.attr"
            .into(),
        "SELECT * FROM degree(g) WHERE id IN (SELECT id FROM v WHERE attr < 50) ORDER BY id"
            .into(),
        "SELECT CAST(id AS VARCHAR) || '!' AS x FROM degree(g) ORDER BY x LIMIT 5".into(),
        // Excluded nodes (URSA-131): the compacted graph's ids, cast.
        "SELECT * FROM degree(g, exclude => (SELECT id FROM v WHERE attr < 10)) ORDER BY id"
            .into(),
        format!(
            "SELECT * FROM GRAPH_TABLE (g MATCH p = ANY SHORTEST (a WHERE a.id = {start})-[e]->*(b) \
             COLUMNS (a.id AS a, b.id AS b, vertices(p) AS vs, path_length(p) AS n)) ORDER BY b"
        ),
        format!(
            "SELECT count(*) FROM GRAPH_TABLE (g MATCH p = ANY SHORTEST (a WHERE a.id = {start})\
             -[e]->{{1,3}}(b) COLUMNS (vertices(p) AS vs))"
        ),
    ]
}

/// Every query gives the same text under each of `modes` as under
/// `'utf8'`.
async fn same_under(modes: &[&str], strings: bool, relabel: bool, edges: u64) {
    let ctx = new_session();
    let dir = tempfile::tempdir().unwrap();
    collect(&ctx, &format!("SET ursa.relabel = {relabel}")).await;
    graph(&ctx, dir.path(), edges, edges / 4, strings).await;
    let start = if strings { "'n0'" } else { "0" };
    for sql in queries(start) {
        collect(&ctx, "SET ursa.id_output = 'utf8'").await;
        let expected = text(&ctx, &sql).await;
        for mode in modes {
            collect(&ctx, &format!("SET ursa.id_output = '{mode}'")).await;
            assert_eq!(text(&ctx, &sql).await, expected, "{mode}: {sql}");
        }
    }
}

#[tokio::test]
async fn string_ids_are_the_same_as_views_or_dictionary_keys() {
    // Relabelled (65,536 edges or more) and not. A dictionary on the small
    // graph only: DataFusion's sort and hash of a dictionary column work
    // through the whole dictionary per batch, too slow for a debug build.
    same_under(&["view"], true, true, 80_000).await;
    same_under(&["view", "dictionary"], true, false, 2_000).await;
}

#[tokio::test]
async fn integer_ids_are_unchanged() {
    same_under(&["view", "dictionary"], false, true, 80_000).await;
}

/// The id columns' types: `Utf8` by default, the setting's type for string
/// ids, and a path search's keys never a dictionary.
#[tokio::test]
async fn the_setting_changes_only_the_id_type() {
    let ctx = new_session();
    let dir = tempfile::tempdir().unwrap();
    graph(&ctx, dir.path(), 2_000, 500, true).await;
    let id_type = |batches: &[RecordBatch], column: &str| {
        let schema = batches[0].schema();
        schema.field_with_name(column).unwrap().data_type().clone()
    };
    let path = "SELECT * FROM GRAPH_TABLE (g MATCH p = ANY SHORTEST (a WHERE a.id = 'n0')\
                -[e]->*(b) COLUMNS (vertices(p) AS vs))";
    let list = |t: DataType| {
        DataType::List(std::sync::Arc::new(
            datafusion::arrow::datatypes::Field::new_list_field(t, false),
        ))
    };
    let dictionary = DataType::Dictionary(Box::new(DataType::UInt32), Box::new(DataType::Utf8));
    for (mode, id, vs) in [
        ("utf8", DataType::Utf8, list(DataType::Utf8)),
        ("view", DataType::Utf8View, list(DataType::Utf8View)),
        ("dictionary", dictionary, list(DataType::Utf8)),
    ] {
        collect(&ctx, &format!("SET ursa.id_output = '{mode}'")).await;
        let batches = collect(&ctx, "SELECT * FROM pagerank(g)").await;
        assert_eq!(id_type(&batches, "id"), id, "{mode}");
        assert_eq!(id_type(&batches, "pagerank"), DataType::Float64);
        assert_eq!(id_type(&collect(&ctx, path).await, "vs"), vs, "{mode}");
    }
    let refused = match ursa_sql::parse_sql_for(&ctx, "SET ursa.id_output = 'large'") {
        Ok(statements) => {
            let mut message = String::new();
            for statement in statements {
                if let Err(e) = ursa_sql::execute(&ctx, statement).await {
                    message = e.to_string();
                }
            }
            message
        }
        Err(e) => e.to_string(),
    };
    assert!(refused.contains("not an id output"), "{refused}");
}

/// What the writers see: a CSV file of the same bytes under every output,
/// and a Parquet file that reads back as the same rows, its id column of
/// the type it was written with.
#[tokio::test]
async fn writers_write_the_same_ids() {
    let ctx = new_session();
    let dir = tempfile::tempdir().unwrap();
    graph(&ctx, dir.path(), 80_000, 20_000, true).await;
    let mut csv = None;
    let mut parquet = None;
    for (mode, read_back) in [
        ("utf8", "Utf8View"),
        ("view", "Utf8View"),
        ("dictionary", "Dictionary(UInt32, Utf8)"),
    ] {
        collect(&ctx, &format!("SET ursa.id_output = '{mode}'")).await;
        let out = dir.path().join(format!("{mode}.csv"));
        collect(
            &ctx,
            &format!("COPY (SELECT * FROM degree(g)) TO '{}'", out.display()),
        )
        .await;
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(csv.get_or_insert_with(|| bytes.clone()), &bytes, "{mode}");
        let out = dir.path().join(format!("{mode}.parquet"));
        collect(
            &ctx,
            &format!("COPY (SELECT * FROM degree(g)) TO '{}'", out.display()),
        )
        .await;
        let rows = text(
            &ctx,
            &format!("SELECT * FROM '{}' ORDER BY id", out.display()),
        )
        .await;
        assert_eq!(parquet.get_or_insert_with(|| rows.clone()), &rows, "{mode}");
        let ty = text(
            &ctx,
            &format!("SELECT DISTINCT arrow_typeof(id) FROM '{}'", out.display()),
        )
        .await;
        assert!(ty.contains(read_back), "{mode}: {ty}");
    }
}
