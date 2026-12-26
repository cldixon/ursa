//! Graphs whose string ids take more bytes than `i32` offsets reach
//! (URSA-45), at limits low enough to test: `limits::lower` puts the 2 GiB of
//! the id store, and of a column of ids that is given out, at a few KB. They
//! are the whole process's, which is why these tests have a binary of their
//! own, and each holds them.
//!
//! Every query must give the rows, in the order, that it gives within the
//! limits. And each graph operator's own batches are read, one operator at a
//! time, since the operators above it may join batches again (up to
//! DataFusion's own limit, which is not lowered): none may hold more string
//! bytes in a column than the limit.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{Array, AsArray, RecordBatch, StringArray};
use datafusion::arrow::datatypes::{DataType, Float64Type};
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::basic::Compression;
use datafusion::parquet::file::properties::WriterProperties;
use datafusion::physical_plan::{collect_partitioned, ExecutionPlan, ExecutionPlanProperties};
use datafusion::prelude::SessionContext;
use ursa_core::id_map::limits;
use ursa_engine::database::index_file::{read_file, VERSION, VERSION_8};
use ursa_engine::database::index_store::{read_manifest, Entry};
use ursa_engine::database::OpenOptions;
use ursa_engine::graph::{index_builds, index_loads};
use ursa_sql::{execute_with_text, open_session, parse_sql_with_text_for};

/// The id store's limit, and a batch's. A batch holds about 40 ids.
const STORE: usize = 8 << 10;
const BATCH: usize = 2 << 10;

type Result<T> = datafusion::error::Result<T>;

/// The graph operators that give node ids.
const OPERATORS: &[&str] = &[
    "GraphAlgorithmExec",
    "GraphTraversalExec",
    "PathSearchExec",
    "PatternExpandExec",
    "WalkCountExec",
    "TriangleExec",
    "GraphApplyExec",
    "GraphIdsExec",
];

/// The bytes of the strings of `array`, as far as `i32` offsets reach them.
fn string_bytes(array: &dyn Array) -> usize {
    match array.data_type() {
        DataType::Utf8 => {
            let offsets = array.as_string::<i32>().value_offsets();
            (offsets[array.len()] - offsets[0]) as usize
        }
        DataType::List(_) => {
            let list = array.as_list::<i32>();
            (0..list.len())
                .map(|r| string_bytes(list.value(r).as_ref()))
                .sum()
        }
        _ => 0,
    }
}

fn text(batches: &[RecordBatch]) -> Vec<String> {
    let options = FormatOptions::default().with_null("NULL");
    let mut lines = Vec::new();
    for batch in batches {
        let columns: Vec<_> = batch
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
            .collect();
        for row in 0..batch.num_rows() {
            let cells: Vec<_> = columns.iter().map(|c| c.value(row).to_string()).collect();
            lines.push(cells.join("|"));
        }
    }
    lines
}

/// What a query gives: its rows or its error; and the graph operators of its
/// plan that gave a result in several batches because of the limit.
struct Given {
    rows: std::result::Result<Vec<String>, String>,
    types: Vec<DataType>,
    cut: BTreeSet<String>,
}

async fn operators(
    plan: &Arc<dyn ExecutionPlan>,
    ctx: &SessionContext,
    sql: &str,
    cut: &mut BTreeSet<String>,
) {
    let mut left = vec![Arc::clone(plan)];
    while let Some(plan) = left.pop() {
        left.extend(plan.children().into_iter().cloned());
        if !OPERATORS.contains(&plan.name()) {
            continue;
        }
        let name = plan.name().to_string();
        let plan = datafusion::physical_plan::execution_plan::reset_plan_states(plan).unwrap();
        let Ok(partitions) = collect_partitioned(plan, ctx.task_ctx()).await else {
            continue;
        };
        for batches in partitions {
            let given: Vec<&RecordBatch> = batches.iter().filter(|b| b.num_rows() > 0).collect();
            let mut held = 0;
            for batch in &given {
                let most = batch.columns().iter().map(|c| string_bytes(c)).max();
                let most = most.unwrap_or(0);
                held += most;
                assert!(
                    most <= limits::batch() || batch.num_rows() == 1,
                    "{name} gives a batch of {} rows with {most} bytes of ids: {sql}",
                    batch.num_rows()
                );
            }
            if given.len() > 1 && held > limits::batch() {
                cut.insert(name.clone());
            }
        }
    }
}

async fn give(ctx: &SessionContext, sql: &str) -> Given {
    let mut given = Given {
        rows: Ok(Vec::new()),
        types: Vec::new(),
        cut: BTreeSet::new(),
    };
    let result: Result<()> = async {
        for (statement, text_of) in parse_sql_with_text_for(ctx, sql)? {
            let frame = execute_with_text(ctx, statement, &text_of).await?;
            let types = frame.schema().fields().iter();
            given.types = types.map(|f| f.data_type().clone()).collect();
            let explained = frame.clone().create_physical_plan().await?;
            let batches = frame.collect().await?;
            operators(&explained, ctx, sql, &mut given.cut).await;
            let mut rows = text(&batches);
            if !ordered(&explained) {
                rows.sort();
            }
            given.rows = Ok(rows);
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        given.rows = Err(ursa_engine::user_message(&e).to_string());
    }
    given
}

async fn ok(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let given = give(ctx, sql).await;
    given.rows.unwrap_or_else(|e| panic!("{sql}: {e}"))
}

/// The id of the node numbered by the SQL expression `e`: 30 to 60 bytes, and
/// a few that are short, empty or not ASCII.
fn id(e: &str) -> String {
    format!(
        "CASE WHEN {e} = 5 THEN '' WHEN {e} % 11 = 3 THEN 'né' || CAST({e} AS VARCHAR) \
         ELSE 'did:plc:' || lpad(CAST({e} AS VARCHAR), 22 + CAST({e} % 31 AS INT), 'x') END"
    )
}

/// Parquet files in `dir`: `v` (the nodes, with some on no edge), `e` (edges
/// of every kind), `dag` (each edge to a node of a higher number), `bip` (from
/// even to odd ones), `tree`.
async fn files(dir: &Path, nodes: u64, edges: u64) {
    let ctx = ursa_engine::new_session();
    let (s, d) = (
        format!("(value * 7919 % {nodes}) * (value % 7 + 1) / 7"),
        format!("(value * 104729 + value / 5) % {nodes}"),
    );
    let rows = format!("generate_series(0, {}) ORDER BY value", edges - 1);
    let copy = |name: &str, select: String| {
        format!(
            "COPY ({select}) TO '{}'",
            dir.join(format!("{name}.parquet")).display()
        )
    };
    let more = "value % 9 + 1 AS w, value % 50 AS t, value AS n";
    let last = nodes + 20;
    for sql in [
        copy(
            "v",
            format!(
                "SELECT {} AS id, value AS attr, 'label ' || {} AS label \
                 FROM generate_series(0, {last}) ORDER BY value",
                id("value"),
                id("(value % 40)")
            ),
        ),
        copy(
            "e",
            format!(
                "SELECT {} AS s, {} AS d, {more} FROM {rows}",
                id(&s),
                id(&d)
            ),
        ),
        copy(
            "dag",
            format!(
                "SELECT {} AS s, {} AS d, {more} FROM {rows}",
                id(&format!("(value % {nodes})")),
                id(&format!("(value % {nodes} + 1 + value % 13)"))
            ),
        ),
        copy(
            "bip",
            format!(
                "SELECT {} AS s, {} AS d, {more} FROM {rows}",
                id(&format!("(({s}) / 2 * 2)")),
                id(&format!("(({d}) / 2 * 2 + 1)"))
            ),
        ),
        copy(
            "tree",
            format!(
                "SELECT {} AS s, {} AS d FROM generate_series(1, {last}) ORDER BY value",
                id("(value / 2)"),
                id("value")
            ),
        ),
    ] {
        ok(&ctx, &sql).await;
    }
}

/// The files of `dir` as graphs: `g` with a vertex table, `h` of the same
/// edges alone, and one of each other file.
async fn define(ctx: &SessionContext, dir: &Path) {
    let mut sql = String::new();
    for name in ["v", "e", "dag", "bip", "tree"] {
        sql += &format!(
            "CREATE VIEW {name} AS SELECT * FROM '{}';",
            dir.join(format!("{name}.parquet")).display()
        );
    }
    sql += "CREATE PROPERTY GRAPH g VERTEX TABLES (v KEY (id)) EDGE TABLES (e SOURCE KEY (s) \
              REFERENCES v (id) DESTINATION KEY (d) REFERENCES v (id));
            CREATE PROPERTY GRAPH h EDGE TABLES (e SOURCE KEY (s) DESTINATION KEY (d));
            CREATE PROPERTY GRAPH dg EDGE TABLES (dag SOURCE KEY (s) DESTINATION KEY (d));
            CREATE PROPERTY GRAPH bg EDGE TABLES (bip SOURCE KEY (s) DESTINATION KEY (d));
            CREATE PROPERTY GRAPH tg EDGE TABLES (tree SOURCE KEY (s) DESTINATION KEY (d));";
    ok(ctx, &sql).await;
}

fn name(i: u64) -> String {
    match i {
        5 => "''".into(),
        _ if i % 11 == 3 => format!("'né{i}'"),
        _ => format!("'did:plc:{:x>1$}'", i, 22 + (i % 31) as usize),
    }
}

/// Every place a node id is given out.
fn queries() -> Vec<String> {
    let (a, b, c) = (name(0), name(30), name(77));
    let mut out: Vec<String> = Vec::new();
    // Functions over every node or every edge.
    for call in [
        "degree(g)",
        "degree(g, direction => 'both')",
        "pagerank(g)",
        "pagerank(g, weight => w)",
        "pagerank(g, exclude => (SELECT id FROM v WHERE attr < 9))",
        "connected_components(g)",
        "connected_components(g, exclude_edges => (SELECT s, d FROM e WHERE n < 50))",
        "louvain(g, seed => 1)",
        "label_propagation(g, seed => 1)",
        "label_propagation(g, labels => (SELECT id, label FROM v WHERE attr % 3 = 0), seed => 1)",
        "neighbors_agg(g, values => (SELECT id, label FROM v), agg => 'min')",
        "neighbors_agg(g, values => (SELECT id, label FROM v), agg => 'max', direction => 'both')",
        "edge_betweenness(g)",
        "bridges(tg)",
        "articulation_points(tg)",
        "biconnected_components(g)",
        "spanning_tree(g, weight => w)",
        "edge_support(g)",
        "truss_number(g)",
        "local_bridges(g)",
        "hits(g)",
        "core_number(g)",
        "fastrp(g, dimensions => 4, seed => 1)",
        "algorithms(g, pagerank(), degree())",
        "pagerank(g, partition => t % 3)",
        // Traversals and the other functions with parameters.
        "topological_sort(dg)",
        "find_cycle(g)",
        "longest_path(dg)",
        "bipartite_sets(bg)",
        "bipartite_projection(bg)",
        "max_matching(bg)",
        "maximal_cliques(g)",
        "rewire(g, seed => 1)",
        "voterank(g, k => 100)",
        "closeness_top_k(g, k => 90)",
        "harmonic_top_k(g, k => 90)",
        "influence_maximization(g, k => 60, probability => 0.05, runs => 10, seed => 1)",
        "global_min_cut(g)",
        "community_stats(g, communities => (SELECT id, label FROM v))",
        "mixing_matrix(g, values => (SELECT id, label FROM v))",
        "induced_edges(g, nodes => (SELECT id FROM v WHERE attr < 200))",
        "random_walk(g, seeds => (SELECT id FROM v WHERE attr < 50), steps => 6, \
         walks_per_node => 2, random_seed => 7)",
        "node_similarity(g, top_k => 3)",
        "hop(g, seeds => (SELECT id FROM v WHERE attr < 30), steps => 2)",
        "hop(g, seeds => (SELECT id FROM v WHERE attr < 30), steps => 3, per_seed => false)",
    ] {
        out.push(format!("SELECT * FROM {call}"));
    }
    for call in [
        "hop(g, seeds => [$a, $b], steps => 3, direction => 'both')",
        "distances(g, source => $a)",
        "distances(g, source => [$a, $b], direction => 'both')",
        "shortest_path(g, source => $a, target => $b)",
        "all_shortest_paths(g, source => $a, target => $b)",
        "k_shortest_paths(g, source => $a, target => $b, k => 40)",
        "personalized_pagerank(g, seeds => $a)",
        "max_flow(g, source => $a, target => $b)",
        "max_flow_edges(g, source => $a, target => $b)",
        "min_cut(g, source => $a, target => $b)",
        "min_node_cut(g, source => $a, target => $b)",
        "betweenness_subset(g, source => [$a, $b], target => [$b, $c])",
        "edge_betweenness_subset(g, source => [$a, $b], target => [$b, $c])",
        "temporal_reach(g, seeds => $a, time => t)",
        "earliest_arrival(g, source => $a, target => $b, time => t)",
        "cascade(g, seeds => $a, probability => 0.9, seed => 1)",
        "sir(g, seeds => $a, beta => 0.5, gamma => 0.3, steps => 5, seed => 1)",
        // The operator above a function: the ids read last (URSA-78), and a
        // call for each row of a table.
        "degree(g) ORDER BY degree DESC LIMIT 200",
        "pagerank(h) LIMIT 150",
        "(SELECT id AS seed FROM v WHERE attr < 12) s, LATERAL hop(g, seeds => s.seed, steps => 2)",
        "(SELECT id AS seed FROM v WHERE attr < 4) s, LATERAL degree(g, exclude => s.seed)",
        "(SELECT id AS seed FROM v WHERE attr < 8) s \
         LEFT JOIN LATERAL shortest_path(g, source => s.seed, target => $c) ON TRUE",
    ] {
        let call = call.replace("$a", &a).replace("$b", &b).replace("$c", &c);
        out.push(format!("SELECT * FROM {call}"));
    }
    // GRAPH_TABLE: chains, path searches with their lists, counts of walks,
    // triangles; with and without a vertex table.
    for (matched, columns) in [
        ("(a)-[e]->(b)", "a.id AS a, b.id AS b"),
        (
            "(a WHERE a.id = $a)-[e]->(b)-[f]->(c)",
            "a.id AS a, b.id AS b, c.id AS c",
        ),
        (
            "(a WHERE a.id = $a)-[e]->(b)-[f]->(c)-[k]->(d)",
            "c.id AS c, d.id AS d",
        ),
        (
            "p = ANY SHORTEST (a WHERE a.id = $a)-[e]->*(b)",
            "a.id AS a, b.id AS b, path_length(p) AS n, vertices(p) AS vs, edges(p) AS es",
        ),
        (
            "p = ALL SHORTEST (a WHERE a.id = $a)-[e]->{1,4}(b)",
            "b.id AS b, vertices(p) AS vs",
        ),
        (
            "p = (a WHERE a.id = $a)-[e]->{0,3}(b)",
            "a.id AS a, vertices(p) AS vs",
        ),
        ("p = ANY SHORTEST (a)-[e]->{1,2}(b)", "a.id AS a, b.id AS b"),
        (
            "(a)-[]->(b)-[]->(c)-[]->(a)",
            "a.id AS a, b.id AS b, c.id AS c",
        ),
    ] {
        let matched = matched.replace("$a", &a);
        for graph in ["g", "h"] {
            out.push(format!(
                "SELECT * FROM GRAPH_TABLE ({graph} MATCH {matched} COLUMNS ({columns}))"
            ));
        }
    }
    for (matched, columns) in [
        (
            "(a WHERE a.attr < 3)-[e]->(b)-[f]->(c)",
            "a.label AS l, b.id AS b, c.label AS m, c.attr AS x",
        ),
        (
            "(a WHERE a.attr < 3)-[e]->(b)-[f]->(c WHERE c.label > 'label did')",
            "c.id AS c",
        ),
        ("(a)-[]->(b)-[]->(c)-[]->(a)", "a.label AS a, b.id AS b"),
    ] {
        out.push(format!(
            "SELECT * FROM GRAPH_TABLE (g MATCH {matched} COLUMNS ({columns}))"
        ));
    }
    for by in ["a", "b", "a, b, n"] {
        out.push(format!(
            "SELECT {by}, count(*) AS c FROM GRAPH_TABLE (g MATCH p = (a)-[]->{{1,3}}(b) \
             COLUMNS (a.id AS a, b.id AS b, path_length(p) AS n)) GROUP BY {by}"
        ));
    }
    out.push(
        "SELECT p.id, v.label FROM pagerank(g) p JOIN v ON p.id = v.id ORDER BY pagerank DESC, p.id"
            .into(),
    );
    out
}

/// Whether the rows of `plan` come in an order of the query's: not from
/// DataFusion's joins and aggregations, or from an operator's own partitions,
/// over several threads.
fn ordered(plan: &Arc<dyn ExecutionPlan>) -> bool {
    !["RepartitionExec", "CoalescePartitionsExec", "HashJoinExec"].contains(&plan.name())
        && plan.output_partitioning().partition_count() == 1
        && plan.children().into_iter().all(ordered)
}

/// The answer of each of `queries` on `ctx`.
async fn answers(ctx: &SessionContext, queries: &[String]) -> Vec<Given> {
    let mut out = Vec::new();
    for sql in queries {
        out.push(give(ctx, sql).await);
    }
    out
}

fn same(queries: &[String], expected: &[Given], given: &[Given], what: &str) {
    for ((sql, expected), given) in queries.iter().zip(expected).zip(given) {
        assert_eq!(expected.types, given.types, "{what}: {sql}");
        match (&expected.rows, &given.rows) {
            (Ok(expected), Ok(given)) => {
                assert_eq!(expected.len(), given.len(), "{what}: {sql}");
                for (row, (e, g)) in expected.iter().zip(given).enumerate() {
                    assert_eq!(e, g, "{what}: row {row} of {sql}");
                }
            }
            (Err(expected), Err(given)) => assert_eq!(expected, given, "{what}: {sql}"),
            (Err(e), Ok(_)) => panic!("{what}: {sql}: only within the limits: {e}"),
            (Ok(_), Err(e)) => panic!("{what}: {sql}: {e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_operator_gives_the_same_rows_in_batches_that_fit() {
    let limits = limits::lower(limits::MAX, limits::MAX);
    let dir = tempfile::tempdir().unwrap();
    files(dir.path(), 300, 1_500).await;
    let queries = queries();
    for layout in ["plain", "compressed"] {
        for output in ["utf8", "view", "dictionary"] {
            // The layout is the edges': one output is enough of the second.
            if layout == "compressed" && output != "utf8" {
                continue;
            }
            let set =
                format!("SET ursa.id_output = '{output}'; SET ursa.index_layout = '{layout}'");
            let what = format!("{layout}, {output}");
            limits.set(limits::MAX, limits::MAX);
            let ctx = ursa_engine::new_session();
            ok(&ctx, &set).await;
            define(&ctx, dir.path()).await;
            let expected = answers(&ctx, &queries).await;
            if output == "utf8" && layout == "plain" {
                let mut idle = Vec::new();
                for (sql, given) in queries.iter().zip(&expected) {
                    match &given.rows {
                        Ok(rows) if rows.is_empty() => idle.push(format!("no rows: {sql}")),
                        Ok(_) => {}
                        Err(e) => idle.push(format!("{e}: {sql}")),
                    }
                }
                assert!(idle.is_empty(), "{}", idle.join("\n"));
            }
            // Narrow store, small batches; wide store, large batches; both.
            for (store, batch) in [(limits::MAX, BATCH), (STORE, limits::MAX), (STORE, BATCH)] {
                limits.set(store, batch);
                let ctx = ursa_engine::new_session();
                ok(&ctx, &set).await;
                define(&ctx, dir.path()).await;
                let given = answers(&ctx, &queries).await;
                same(
                    &queries,
                    &expected,
                    &given,
                    &format!("{what}, {store}, {batch}"),
                );
                if output == "utf8" && batch == BATCH {
                    let cut: BTreeSet<&str> =
                        given.iter().flat_map(|g| &g.cut).map(|s| &s[..]).collect();
                    let all: BTreeSet<&str> = OPERATORS.iter().copied().collect();
                    assert_eq!(cut, all, "operators that gave several batches");
                }
            }
        }
    }
}

async fn open(db: &Path, set: &str) -> SessionContext {
    let ctx = open_session(db, &OpenOptions::default()).await.unwrap();
    ok(&ctx, set).await;
    ctx
}

/// The stored indexes of the database `db`: each its entry and its file.
fn stored(db: &Path) -> Vec<(Entry, PathBuf)> {
    let indexes = PathBuf::from(format!("{}.d/indexes", db.display()));
    let entries = read_manifest(&indexes);
    let file = |e: &Entry| indexes.join(&e.file);
    entries.into_iter().map(|e| (e.clone(), file(&e))).collect()
}

fn version(file: &Path) -> u32 {
    let bytes = std::fs::read(file).unwrap();
    u32::from_le_bytes(bytes[8..12].try_into().unwrap())
}

/// The section of `kind` of the index file `bytes`: where it is, and the
/// width of its elements (the format's section table).
fn section(bytes: &[u8], kind: u32) -> (std::ops::Range<usize>, usize) {
    let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let table = (64 + u64_at(32)).next_multiple_of(8);
    let entry = (0..u32_at(40) as usize)
        .map(|i| table + 32 * i)
        .find(|&e| u32_at(e) == kind)
        .unwrap();
    let (width, at) = (u32_at(entry + 4) as usize, u64_at(entry + 8));
    (at..at + width * u64_at(entry + 16), width)
}

/// Queries of a graph large enough to be relabelled (#172).
fn few_queries() -> Vec<String> {
    let (a, b) = (name(0), name(30));
    vec![
        "SELECT * FROM degree(g)".into(),
        "SELECT * FROM pagerank(g)".into(),
        "SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 300".into(),
        "SELECT * FROM edge_support(g)".into(),
        format!("SELECT * FROM hop(g, seeds => [{a}, {b}], steps => 2, direction => 'both')"),
        format!("SELECT * FROM shortest_path(g, source => {a}, target => {b})"),
        format!(
            "SELECT * FROM GRAPH_TABLE (g MATCH p = ANY SHORTEST (a WHERE a.id = {a})-[e]->*(b) \
             COLUMNS (b.id AS b, vertices(p) AS vs))"
        ),
        format!(
            "SELECT * FROM GRAPH_TABLE (g MATCH (a WHERE a.id = {a})-[e]->(b)-[f]->(c) \
             COLUMNS (b.id AS b, c.label AS c))"
        ),
    ]
}

/// Built, stored and mapped again, in each layout: past the limit as version
/// 8, within it as version 7, and either read whatever the limit is now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_index_of_wide_ids_is_stored_as_version_8_and_loads() {
    let limits = limits::lower(limits::MAX, limits::MAX);
    let dir = tempfile::tempdir().unwrap();
    files(dir.path(), 5_000, 80_000).await;
    let queries = few_queries();
    for (layout, relabel) in [
        ("plain", false),
        ("plain", true),
        ("compressed", false),
        ("compressed", true),
    ] {
        let what = format!("{layout}, relabelled: {relabel}");
        let set = format!("SET ursa.index_layout = '{layout}'; SET ursa.relabel = {relabel}");
        let mut expected: Option<Vec<Given>> = None;
        for (store, as_version) in [(limits::MAX, VERSION), (STORE, VERSION_8)] {
            limits.set(store, 32 * BATCH);
            let db = dir.path().join(format!("{layout}-{relabel}-{store}.ursa"));
            let first = open(&db, &set).await;
            define(&first, dir.path()).await;
            let given = answers(&first, &queries).await;
            let builds = index_builds(&first);
            assert_eq!(index_loads(&first), 0, "{what}");
            drop(first);
            match &expected {
                Some(expected) => same(&queries, expected, &given, &what),
                None => {
                    let failed = given.iter().find_map(|g| g.rows.as_ref().err());
                    assert_eq!(failed, None, "{what}");
                    expected = Some(given);
                }
            }
            let expected = expected.as_ref().unwrap();
            let versions = || -> Vec<u32> {
                let files = stored(&db);
                files.iter().map(|(_, file)| version(file)).collect()
            };
            assert_eq!(versions(), vec![as_version; builds as usize], "{what}");
            for now in [STORE, limits::MAX] {
                limits.set(now, 32 * BATCH);
                let again = open(&db, &set).await;
                let given = answers(&again, &queries).await;
                same(
                    &queries,
                    expected,
                    &given,
                    &format!("{what}, loaded under {now}"),
                );
                assert_eq!(
                    (index_builds(&again), index_loads(&again)),
                    (0, builds),
                    "{what}"
                );
                drop(again);
                // Loaded, and not written again.
                assert_eq!(versions(), vec![as_version; builds as usize], "{what}");
            }
        }
    }
}

/// Every byte of the wide offsets and of the ids is under a checksum, checked
/// as the file loads; a session that finds one wrong builds the index again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_wide_offset_is_found() {
    /// Kinds of sections: string ids' offsets and bytes.
    const OFFSETS: u32 = 8;
    const BYTES: u32 = 9;
    let limits = limits::lower(STORE, BATCH);
    let dir = tempfile::tempdir().unwrap();
    files(dir.path(), 300, 1_500).await;
    let db = dir.path().join("g.ursa");
    let query = "SELECT * FROM degree(g)";
    let first = open(&db, "SELECT 1").await;
    define(&first, dir.path()).await;
    let expected = ok(&first, query).await;
    drop(first);

    let (entry, file) = stored(&db).pop().unwrap();
    let good = std::fs::read(&file).unwrap();
    let (offsets, width) = section(&good, OFFSETS);
    assert_eq!((width, offsets.len()), (8, 322 * 8));
    assert!(read_file(&file, &entry.key).is_ok());
    let copy = dir.path().join("damaged.idx");
    for at in offsets.clone().chain(section(&good, BYTES).0.step_by(61)) {
        let mut bad = good.clone();
        bad[at] ^= 0x40;
        std::fs::write(&copy, &bad).unwrap();
        let read = read_file(&copy, &entry.key);
        let why = read
            .err()
            .unwrap_or_else(|| panic!("read with byte {at} wrong"));
        assert!(why.contains("does not match"), "{why}");
    }

    let mut bad = good;
    bad[offsets.start + 8 * 100] ^= 1;
    std::fs::write(&file, &bad).unwrap();
    let again = open(&db, "SELECT 1").await;
    assert_eq!(ok(&again, query).await, expected);
    assert_eq!((index_builds(&again), index_loads(&again)), (1, 0));
    drop(again);
    drop(limits);
}

/// [`real_size`] with the nodes in first-seen order, which holds one copy of
/// the ids as it builds. On few threads (`taskset -c 0`), which build without
/// partitions, it takes the least memory. Run it with
/// `cargo test --release -p ursa-sql --test wide_ids -- --ignored`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "more than 2 GiB of distinct ids: more than 5 GB of memory and 3 GB of disk"]
async fn more_than_two_gib_of_ids_build_store_load_and_answer() {
    real_size("SET ursa.relabel = false; SET ursa.build_read_ahead = 1").await;
}

/// [`real_size`] as a graph is built by default: relabelled for locality,
/// which holds the ids twice while it reorders them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "more than 2 GiB of distinct ids, relabelled: 7 GB of memory or more and 3 GB of disk"]
async fn more_than_two_gib_of_ids_relabelled_build_store_load_and_answer() {
    real_size("SELECT 1").await;
}

/// The real size: 2.2 million ids of 1,000 bytes, 2.2 GB of them, under the
/// real limits. Built and stored in one session, mapped by the next; a hop
/// and PageRank through SQL in each, every id read.
///
/// Its edges, a ring and a chord from each node, are written to Parquet a
/// batch at a time, and results are read as a stream, so what it holds is the
/// index and one batch of a result.
async fn real_size(set: &str) {
    use futures::StreamExt;
    const NODES: usize = 2_200_000;
    let _limits = limits::lower(limits::MAX, limits::MAX);
    // Digits first, so that ids differ early, then what makes them long.
    let tail = "x".repeat(990);
    let id = |i: usize| format!("{:010}{tail}", i % NODES);
    assert!(NODES * id(0).len() > limits::MAX);

    let dir = tempfile::tempdir().unwrap();
    let edges = dir.path().join("e.parquet");
    let mut writer: Option<ArrowWriter<std::fs::File>> = None;
    for start in (0..NODES).step_by(8_192) {
        let nodes = || (start..(start + 8_192).min(NODES)).flat_map(|i| [i, i]);
        let to = |(r, i): (usize, usize)| if r % 2 == 0 { i + 1 } else { i * 7 + 3 };
        let s = StringArray::from_iter_values(nodes().map(id));
        let d = StringArray::from_iter_values(nodes().enumerate().map(to).map(id));
        let batch =
            RecordBatch::try_from_iter([("s", Arc::new(s) as _), ("d", Arc::new(d) as _)]).unwrap();
        let writer = writer.get_or_insert_with(|| {
            let properties = WriterProperties::builder()
                .set_compression(Compression::SNAPPY)
                .set_dictionary_enabled(false)
                .set_max_row_group_row_count(Some(64 << 10))
                .build();
            let file = std::fs::File::create(&edges).unwrap();
            ArrowWriter::try_new(file, batch.schema(), Some(properties)).unwrap()
        });
        writer.write(&batch).unwrap();
    }
    writer.unwrap().close().unwrap();

    let db = dir.path().join("wide.ursa");
    let define = format!(
        "CREATE VIEW e AS SELECT * FROM '{}';
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (s) DESTINATION KEY (d))",
        edges.display()
    );
    for (session, first) in [("built", &define[..]), ("loaded", "SELECT 1")] {
        let started = std::time::Instant::now();
        let ctx = open(&db, set).await;
        ok(&ctx, first).await;
        let hop = format!(
            "SELECT id FROM hop(g, seeds => ['{}'], steps => 2) ORDER BY id",
            id(10)
        );
        let mut reached: Vec<String> = [10, 11, 73, 12, 80, 74, 514].map(id).to_vec();
        reached.sort();
        let mut given = ok(&ctx, &hop).await;
        given.dedup();
        let seeded = given.contains(&id(10));
        reached.retain(|r| seeded || *r != id(10));
        assert_eq!(given, reached, "{session}");
        eprintln!("{session}: hop after {:?}", started.elapsed());

        let sql = "SELECT id, pagerank FROM pagerank(g)";
        let statement = ursa_sql::parse_sql_for(&ctx, sql).unwrap().pop().unwrap();
        let frame = ursa_sql::execute(&ctx, statement).await.unwrap();
        assert_eq!(frame.schema().field(0).data_type(), &DataType::Utf8);
        let mut batches = frame.execute_stream().await.unwrap();
        let mut seen = vec![false; NODES];
        let mut total = 0.0;
        while let Some(batch) = batches.next().await {
            let batch = batch.unwrap();
            let ids = batch.column(0).as_string::<i32>();
            for id in ids.iter().flatten() {
                assert!(id.len() == 1_000 && id.ends_with(&tail));
                let node: usize = id[..10].parse().unwrap();
                assert!(!std::mem::replace(&mut seen[node], true), "{node} twice");
            }
            let ranks = batch.column(1).as_primitive::<Float64Type>();
            total += ranks.values().iter().sum::<f64>();
        }
        assert!(seen.iter().all(|s| *s), "{session}: an id is missing");
        assert!(
            (total - 1.0).abs() < 1e-6,
            "{session}: ranks sum to {total}"
        );
        eprintln!("{session}: PageRank after {:?}", started.elapsed());
        // Every node but the seed, in the order a search meets them: their ids
        // are copied, where PageRank's may be runs of the store.
        let sql = format!(
            "SELECT id FROM hop(g, seeds => ['{}'], steps => 80)",
            id(10)
        );
        let statement = ursa_sql::parse_sql_for(&ctx, &sql).unwrap().pop().unwrap();
        let frame = ursa_sql::execute(&ctx, statement).await.unwrap();
        let mut batches = frame.execute_stream().await.unwrap();
        let mut seen = vec![false; NODES];
        while let Some(batch) = batches.next().await {
            for id in batch.unwrap().column(0).as_string::<i32>().iter().flatten() {
                seen[id[..10].parse::<usize>().unwrap()] = true;
            }
        }
        seen[10] = true;
        assert!(seen.iter().all(|s| *s), "{session}: a node is not reached");
        let (builds, loads) = (index_builds(&ctx), index_loads(&ctx));
        assert_eq!(
            (builds, loads),
            if session == "built" { (1, 0) } else { (0, 1) }
        );
        drop(ctx);
        for (_, file) in stored(&db) {
            let mut head = [0; 12];
            use std::io::Read;
            let mut file = std::fs::File::open(file).unwrap();
            file.read_exact(&mut head).unwrap();
            assert_eq!(head[8..], VERSION_8.to_le_bytes());
        }
    }
}
