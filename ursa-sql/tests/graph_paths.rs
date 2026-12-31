//! Variable-length and shortest paths in `GRAPH_TABLE … MATCH` (#297): the
//! quantified edges, selectors, path modes and path functions, on DuckPGQ's
//! own test graph (its `test/sql/path_finding/shortest_path.test`) and on
//! the karate club, checked against `hop` and `shortest_path`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;

fn data(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("datasets")
        .join(file)
}

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<RecordBatch>> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
    }
    Ok(batches)
}

async fn ok(ctx: &SessionContext, sql: &str) -> String {
    let batches = run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)));
    pretty_format_batches(&batches).unwrap().to_string()
}

/// The rows of `sql`, each as its cells joined by `|`.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    ok(ctx, sql)
        .await
        .lines()
        .skip(3)
        .filter(|l| !l.starts_with('+'))
        .map(|l| {
            l.trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

async fn err(ctx: &SessionContext, sql: &str) -> String {
    match run(ctx, sql).await {
        Ok(batches) => panic!(
            "{sql} should fail; got {}",
            pretty_format_batches(&batches).unwrap()
        ),
        Err(e) => ursa_engine::user_message(&e),
    }
}

fn assert_contains(message: &str, part: &str) {
    assert!(message.contains(part), "expected '{part}' in:\n{message}");
}

/// DuckPGQ's test graph: five students and who knows whom.
async fn students() -> SessionContext {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        "CREATE TABLE student AS SELECT * FROM (VALUES
           (0, 'Daniel'), (1, 'Tavneet'), (2, 'Gabor'), (3, 'Peter'), (4, 'David')) AS t(id, name);
         CREATE TABLE know AS SELECT * FROM (VALUES
           (0, 1, 10), (0, 2, 11), (0, 3, 12), (3, 0, 13), (1, 2, 14), (1, 3, 15), (2, 3, 16), (4, 3, 17))
           AS t(src, dst, createdate);
         CREATE TABLE school AS SELECT * FROM (VALUES ('VU', 0), ('UVA', 1)) AS t(name, id);
         CREATE TABLE studyat AS SELECT * FROM (VALUES (0, 0), (1, 0), (2, 1), (3, 1), (4, 1)) AS t(personid, schoolid);
         CREATE PROPERTY GRAPH pg
           VERTEX TABLES (student PROPERTIES (id, name) LABEL person, school LABEL school)
           EDGE TABLES (
             know SOURCE KEY (src) REFERENCES student (id)
                  DESTINATION KEY (dst) REFERENCES student (id) LABEL knows,
             studyat SOURCE KEY (personid) REFERENCES student (id)
                     DESTINATION KEY (schoolid) REFERENCES school (id) LABEL studyat);",
    )
    .await;
    ctx
}

#[tokio::test]
async fn any_shortest_matches_duckpgq() {
    let ctx = students().await;
    // DuckPGQ's expected rows, from shortest_path.test.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH p = ANY SHORTEST (a:person WHERE a.name = 'Daniel')-[k:knows]->{1,3}(b:person)
               WHERE a.id <> b.id
               COLUMNS (element_id(p), a.name AS name, b.name AS b_name)) study
             ORDER BY name, b_name"
        )
        .await,
        vec![
            "[0, 1, 2]|Daniel|Gabor",
            "[0, 2, 3]|Daniel|Peter",
            "[0, 0, 1]|Daniel|Tavneet",
        ]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH p = ANY SHORTEST (a:person)-[k:knows]->{1,3}(b:person)
               WHERE a.id <> b.id
               COLUMNS (path_length(p), element_id(p), a.name AS name, b.name AS b_name)) study
             ORDER BY study.name, study.b_name"
        )
        .await,
        vec![
            "1|[0, 1, 2]|Daniel|Gabor",
            "1|[0, 2, 3]|Daniel|Peter",
            "1|[0, 0, 1]|Daniel|Tavneet",
            "2|[4, 7, 3, 3, 0]|David|Daniel",
            "3|[4, 7, 3, 3, 0, 1, 2]|David|Gabor",
            "1|[4, 7, 3]|David|Peter",
            "3|[4, 7, 3, 3, 0, 0, 1]|David|Tavneet",
            "2|[2, 6, 3, 3, 0]|Gabor|Daniel",
            "1|[2, 6, 3]|Gabor|Peter",
            "3|[2, 6, 3, 3, 0, 0, 1]|Gabor|Tavneet",
            "1|[3, 3, 0]|Peter|Daniel",
            "2|[3, 3, 0, 1, 2]|Peter|Gabor",
            "2|[3, 3, 0, 0, 1]|Peter|Tavneet",
            "2|[1, 5, 3, 3, 0]|Tavneet|Daniel",
            "1|[1, 4, 2]|Tavneet|Gabor",
            "1|[1, 5, 3]|Tavneet|Peter",
        ]
    );
    // SQL/PGQ: a shortest path of one edge or more from a node back to
    // itself is a cycle, as Daniel → Peter → Daniel. (DuckPGQ leaves these
    // out; the WHERE above does too, to compare.)
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH p = ANY SHORTEST (a:person WHERE a.id = 0)-[k:knows]->{1,3}(b:person WHERE b.id = 0)
               COLUMNS (vertices(p) AS v, edges(p) AS e))"
        )
        .await,
        vec!["[0, 3, 0]|[2, 3]"]
    );
    // A selector on a fixed edge, between two vertex tables.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH ANY SHORTEST (a:person)-[s:studyat]->(b:school)
               WHERE a.name = 'Daniel'
               COLUMNS (a.name AS name, b.name AS school))"
        )
        .await,
        vec!["Daniel|VU"]
    );
}

#[tokio::test]
async fn walks_modes_and_selectors() {
    let ctx = students().await;
    // Every walk of one or two edges from Peter, under SQL/PGQ's walk
    // semantics: Peter → Daniel, then on to each of Daniel's three.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH (a:person)-[k:knows]->{1,2}(b:person)
               WHERE a.name = 'Peter'
               COLUMNS (a.name AS a_name, b.name AS b_name))
             ORDER BY b_name"
        )
        .await,
        vec![
            "Peter|Daniel",
            "Peter|Gabor",
            "Peter|Peter",
            "Peter|Tavneet"
        ]
    );
    // ACYCLIC drops the walk back to Peter.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH p = ACYCLIC (a:person WHERE a.name = 'Peter')-[k:knows]->+(b:person)
               COLUMNS (vertices(p) AS v))
             ORDER BY v"
        )
        .await,
        vec!["[3, 0]", "[3, 0, 1]", "[3, 0, 1, 2]", "[3, 0, 2]"]
    );
    // SHORTEST 2 and ALL SHORTEST, from Daniel to Peter.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH p = SHORTEST 2 (a:person WHERE a.id = 0)-[k:knows]->*(b:person WHERE b.id = 3)
               COLUMNS (vertices(p) AS v, edges(p) AS e))"
        )
        .await,
        vec!["[0, 3]|[2]", "[0, 1, 3]|[0, 5]"]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH p = ALL SHORTEST (a:person WHERE a.id = 0)-[k:knows]->{2,}(b:person WHERE b.id = 3)
               COLUMNS (vertices(p) AS v))
             ORDER BY v"
        )
        .await,
        vec!["[0, 1, 3]", "[0, 2, 3]"]
    );
    // Undirected, from David (as DuckPGQ's undirected_paths.test, without 2-4).
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH o = ANY SHORTEST (a:person WHERE a.id = 4)-[e:knows]- *(b:person)
               COLUMNS (a.id AS a_id, b.id AS b_id, path_length(o)))
             ORDER BY a_id, b_id"
        )
        .await,
        vec!["4|0|2", "4|1|2", "4|2|2", "4|3|1", "4|4|0"]
    );
    // Against the edges.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH (a:person WHERE a.id = 3)<-[e:knows]-{1,1}(b:person)
               COLUMNS (b.id AS b))
             ORDER BY b"
        )
        .await,
        vec!["0", "1", "2", "4"]
    );
    // A quantified edge between fixed ones.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH (s:school)<-[:studyat]-(a:person)-[:knows]->{2,3}(b:person)-[:studyat]->(t:school)
               WHERE a.id = 4
               COLUMNS (b.name AS b, t.name AS school))
             ORDER BY b"
        )
        .await,
        vec!["Daniel|VU", "Gabor|UVA", "Peter|UVA", "Tavneet|VU"]
    );
}

#[tokio::test]
async fn paths_agree_with_hop_and_shortest_path() {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        &format!(
            "CREATE VIEW members AS SELECT * FROM '{}';
             CREATE VIEW ties AS SELECT * FROM '{}';
             CREATE PROPERTY GRAPH karate
               VERTEX TABLES (members KEY (id))
               EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id)
                                 DESTINATION KEY (dst) REFERENCES members (id));",
            data("karate_nodes.csv").display(),
            data("karate_edges.csv").display()
        ),
    )
    .await;
    // Reached in one or two steps either way = hop(steps => 2)'s nodes.
    let reached = rows(
        &ctx,
        "SELECT b FROM GRAPH_TABLE (karate
           MATCH ANY SHORTEST (a WHERE a.id = 0)-[e]-{1,2}(m)
           WHERE m.id <> 0
           COLUMNS (m.id AS b))
         ORDER BY b",
    )
    .await;
    let hop = rows(
        &ctx,
        "SELECT DISTINCT id FROM hop(karate, seeds => [0], steps => 2, direction => 'both')
         WHERE id <> 0 ORDER BY id",
    )
    .await;
    assert!(reached.len() > 10);
    assert_eq!(reached, hop);
    // Shortest path lengths match shortest_path's.
    let length = rows(
        &ctx,
        "SELECT * FROM GRAPH_TABLE (karate
           MATCH p = ANY SHORTEST (a WHERE a.id = 16)-[e]-*(b WHERE b.id = 26)
           COLUMNS (path_length(p) AS n))",
    )
    .await;
    let edges = rows(
        &ctx,
        "SELECT count(*) FROM shortest_path(karate, source => 16, target => 26, direction => 'both')",
    )
    .await;
    assert_eq!(length, edges);
    // hop's distance is the shortest path's length (#328).
    let lengths = rows(
        &ctx,
        "SELECT b, n FROM GRAPH_TABLE (karate
           MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]-{1,3}(m)
           WHERE m.id <> 0
           COLUMNS (m.id AS b, path_length(p) AS n))
         ORDER BY b",
    )
    .await;
    let distances = rows(
        &ctx,
        "SELECT id, distance FROM hop(karate, seeds => [0], steps => 3, direction => 'both')
         ORDER BY id",
    )
    .await;
    assert!(lengths.len() > 20);
    assert_eq!(lengths, distances);
    // The search reuses the graph's index, as the traversals do.
    let explain = ok(
        &ctx,
        "EXPLAIN FROM GRAPH_TABLE (karate
           MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]->*(b) COLUMNS (b.id))",
    )
    .await;
    assert_contains(
        &explain,
        "PathSearchExec: graph=karate, search=ANY SHORTEST WALK -[]->{0,}",
    );
}

#[tokio::test]
async fn refusals() {
    let ctx = students().await;
    for (sql, expected) in [
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->*(b:person) COLUMNS (a.id))",
            "has no upper bound, so its walks are endless",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST TRAIL (a:person)-[k:knows]->{1,2}(b)-[:knows]->(c) COLUMNS (a.id))",
            "a path mode (TRAIL, SIMPLE or ACYCLIC) with a selector over a path of several edges is not supported yet",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->{1,2}(b) COLUMNS (path_length(a)))",
            "path_length() takes a path variable",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH a = ANY SHORTEST (a:person)-[k:knows]->*(b) COLUMNS (b.id))",
            "'a' names a path and another variable",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person) COLUMNS (a.id))",
            "a path variable needs a path with an edge",
        ),
    ] {
        assert_contains(&err(&ctx, sql).await, expected);
    }
}

/// A complete graph on 50 nodes: 2,450 edges, every pair both ways.
async fn complete() -> SessionContext {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        "CREATE VIEW e AS SELECT a.x AS s, b.x AS d
           FROM generate_series(0, 49) a(x), generate_series(0, 49) b(x) WHERE a.x <> b.x;
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (s) DESTINATION KEY (d))",
    )
    .await;
    ctx
}

/// `ursa.max_paths` limits a path search, names itself in the error, and
/// each error names the remedy that fits the query (#384, N50).
#[tokio::test]
async fn max_paths_limits_a_search_with_the_right_remedy() {
    let ctx = complete().await;
    assert_eq!(
        rows(&ctx, "SHOW ursa.max_paths").await,
        ["ursa.max_paths|10000000"]
    );
    // With the largest end, for a plain count lists no walks (URSA-80) and
    // is not limited.
    const WALKS: &str = "SELECT count(*), max(b) FROM GRAPH_TABLE (g
        MATCH (a)-[e]->{1,2}(b) COLUMNS (b.id AS b))";
    // 2,450 paths of one edge, and 49 more of two from each.
    assert_eq!(rows(&ctx, WALKS).await, ["122500|49"]);
    ok(&ctx, "SET ursa.max_paths = 1000").await;
    let message = err(&ctx, WALKS).await;
    assert_contains(
        &message,
        "the path search reached 1000 paths, the limit ursa.max_paths sets",
    );
    assert_contains(&message, "keep fewer paths with ANY SHORTEST");
    assert_contains(
        &message,
        "SET ursa.max_paths to a higher limit (0 for none)",
    );

    // ANY SHORTEST from every node keeps 2,500 paths (one back to the start
    // too, in two edges), over the limit: the
    // remedy is hop, not the selector the query already uses.
    const SHORTEST: &str = "SELECT count(*) FROM GRAPH_TABLE (g
        MATCH p = ANY SHORTEST (a)-[e]->{1,2}(b) COLUMNS (b.id AS b))";
    let message = err(&ctx, SHORTEST).await;
    assert_contains(
        &message,
        "ANY SHORTEST keeps one path per pair of nodes already",
    );
    assert_contains(&message, "hop(");
    assert!(!message.contains("keep fewer paths"), "{message}");
    // ALL SHORTEST holds every prefix: hop, or a lower bound.
    let message = err(
        &ctx,
        "SELECT count(*) FROM GRAPH_TABLE (g
           MATCH p = ALL SHORTEST (a)-[e]->{1,2}(b) COLUMNS (b.id AS b))",
    )
    .await;
    assert_contains(&message, "lower upper bound");
    assert_contains(&message, "hop(");
    assert!(!message.contains("keep fewer paths"), "{message}");

    // ANY SHORTEST from one node keeps one path per node at most, and the
    // limit never refuses those: a limit of 10 lets its 50 through.
    ok(&ctx, "SET ursa.max_paths = 10").await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM GRAPH_TABLE (g
               MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]->{1,2}(b) COLUMNS (b.id AS b))"
        )
        .await,
        ["50"]
    );

    // 0 is no limit.
    ok(&ctx, "SET ursa.max_paths = 0").await;
    assert_eq!(rows(&ctx, WALKS).await, ["122500|49"]);
    assert_eq!(rows(&ctx, SHORTEST).await, ["2500"]);
    ok(&ctx, "RESET ursa.max_paths").await;
    assert_eq!(
        rows(&ctx, "SHOW ursa.max_paths").await,
        ["ursa.max_paths|10000000"]
    );
}

/// A bad `ursa.max_paths` names the setting and what it takes, in the style
/// of the other settings, not DataFusion's "Error parsing '-5' as usize"
/// (#388); `ursa.graph_max_edges` too.
#[tokio::test]
async fn a_bad_limit_names_its_setting() {
    let ctx = ursa_engine::new_session();
    for (setting, value, shown) in [
        ("max_paths", "-5", "-5"),
        ("max_paths", "'lots'", "lots"),
        ("max_paths", "1.5", "1.5"),
        ("graph_max_edges", "-1", "-1"),
    ] {
        let message = err(&ctx, &format!("SET ursa.{setting} = {value}")).await;
        assert_contains(
            &message,
            &format!("ursa.{setting} must be a non-negative integer (0 for no limit); got {shown}"),
        );
        assert!(!message.contains("usize"), "{message}");
    }
    // Nothing changed, and good values still work.
    assert_eq!(
        rows(&ctx, "SHOW ursa.max_paths").await,
        ["ursa.max_paths|10000000"]
    );
    ok(&ctx, "SET ursa.max_paths = '1000'").await;
    assert_eq!(
        rows(&ctx, "SHOW ursa.max_paths").await,
        ["ursa.max_paths|1000"]
    );
}

/// `ursa.max_paths` below the floor of an ANY SHORTEST (or SHORTEST k)
/// search, one path (k) per node, says that the floor is used; the rows are
/// the same (#388).
#[tokio::test]
async fn a_limit_below_the_floor_says_so() {
    let ctx = complete().await;
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = {
        let said = Arc::clone(&said);
        Arc::new(move |line: &str| said.lock().unwrap().push(line.to_string()))
    };
    ursa_engine::notices::set_sink(&ctx.state(), Some(sink));
    let taken = || std::mem::take(&mut *said.lock().unwrap());
    const ANY: &str = "SELECT count(*) FROM GRAPH_TABLE (g
        MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]->{1,2}(b) COLUMNS (b.id AS b))";
    const TWO: &str = "SELECT count(*) FROM GRAPH_TABLE (g
        MATCH p = SHORTEST 2 (a WHERE a.id = 0)-[e]->{1,2}(b) COLUMNS (b.id AS b))";
    let (any, two) = (rows(&ctx, ANY).await, rows(&ctx, TWO).await);
    assert_eq!(taken(), Vec::<String>::new());

    ok(&ctx, "SET ursa.max_paths = 10").await;
    assert_eq!(rows(&ctx, ANY).await, any);
    assert_eq!(
        taken(),
        ["ursa.max_paths 10 is below the node count; ANY SHORTEST keeps up to 50 paths"]
    );
    assert_eq!(rows(&ctx, TWO).await, two);
    assert_eq!(
        taken(),
        ["ursa.max_paths 10 is below 2 times the node count; SHORTEST 2 keeps up to 100 paths"]
    );

    // At or above the floor, or no limit, or a search with no floor: nothing.
    for limit in ["100", "0"] {
        ok(&ctx, &format!("SET ursa.max_paths = {limit}")).await;
        rows(&ctx, ANY).await;
        rows(&ctx, TWO).await;
        assert_eq!(taken(), Vec::<String>::new(), "{limit}");
    }
    ok(&ctx, "SET ursa.max_paths = 10").await;
    err(
        &ctx,
        "SELECT max(b) FROM GRAPH_TABLE (g MATCH (a)-[e]->{1,2}(b) COLUMNS (b.id AS b))",
    )
    .await;
    assert_eq!(taken(), Vec::<String>::new());
    // `ursa.notices = 'off'` silences it.
    ok(&ctx, "SET ursa.notices = 'off'").await;
    rows(&ctx, ANY).await;
    assert_eq!(taken(), Vec::<String>::new());
}

/// N50's repro: ANY SHORTEST from one node reaches 12,004,000 nodes within
/// two edges, more than the default limit of paths, and keeps one path to
/// each, as hop counts them (#384).
#[tokio::test(flavor = "multi_thread")]
async fn any_shortest_counts_destinations_not_paths() {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        "CREATE VIEW e AS SELECT 0 AS s, x AS d FROM generate_series(1, 4000) t(x)
           UNION ALL SELECT x AS s, 1000000 + x * 4000 + y AS d
           FROM generate_series(1, 4000) a(x), generate_series(1, 3000) b(y);
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (s) DESTINATION KEY (d))",
    )
    .await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM GRAPH_TABLE (g
               MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]->{1,2}(b) COLUMNS (b.id AS b))"
        )
        .await,
        ["12004000"]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT distance, count(*) FROM hop(g, seeds => [0], steps => 2) GROUP BY 1 ORDER BY 1"
        )
        .await,
        ["1|4000", "2|12000000"]
    );
}

/// A path search builds only the columns the query reads (URSA-76): a
/// histogram of path lengths reads no end node, and a count of the paths no
/// column at all. `EXPLAIN` says which (`projection=[...]`), and nothing when
/// every column is read; the rows are the same.
#[tokio::test]
async fn a_path_search_builds_only_the_columns_the_query_reads() {
    let ctx = students().await;
    // Counts of walks list none otherwise (URSA-80, `match_kernels.rs`).
    ok(&ctx, "SET ursa.match_kernels = false").await;
    let operator = |sql: String| {
        let ctx = ctx.clone();
        async move {
            let plan = ok(&ctx, &format!("EXPLAIN {sql}")).await;
            let line = plan
                .lines()
                .find(|line| line.contains("PathSearchExec: "))
                .unwrap_or_else(|| panic!("no path search in {plan}"));
            let line = &line[line.find("PathSearchExec: ").expect("found above")..];
            line.trim_end_matches(|c: char| c == '|' || c.is_whitespace())
                .to_string()
        }
    };
    let paths = |columns: &str| {
        format!(
            "GRAPH_TABLE (pg MATCH p = (a:person)-[k:knows]->{{1,3}}(b:person) COLUMNS ({columns}))"
        )
    };
    let search = "PathSearchExec: graph=pg, search=WALK -[]->{1,3}";
    let lengths = paths("path_length(p) AS n");
    for (sql, projection) in [
        (
            format!("SELECT n, count(*) FROM {lengths} GROUP BY n"),
            ", projection=[__length]",
        ),
        (format!("SELECT count(*) FROM {lengths}"), ", projection=[]"),
        (
            format!("SELECT DISTINCT b FROM {}", paths("b.id AS b")),
            ", projection=[__end]",
        ),
        (
            format!(
                "FROM {}",
                paths("a.id AS a, b.id AS b, path_length(p) AS n")
            ),
            "",
        ),
    ] {
        assert_eq!(
            operator(sql.clone()).await,
            format!("{search}{projection}"),
            "{sql}"
        );
    }
    // The rows, against the search that builds every column.
    let whole = paths("a.id AS a, b.id AS b, path_length(p) AS n");
    assert_eq!(
        rows(
            &ctx,
            &format!("SELECT n, count(*) FROM {lengths} GROUP BY n ORDER BY n")
        )
        .await,
        rows(
            &ctx,
            &format!("SELECT n, count(a + b) FROM {whole} GROUP BY n ORDER BY n")
        )
        .await
    );
    assert_eq!(
        rows(
            &ctx,
            &format!("SELECT n, count(*) FROM {lengths} GROUP BY n ORDER BY n")
        )
        .await,
        vec!["1|8", "2|11", "3|20"]
    );
    assert_eq!(
        rows(&ctx, &format!("SELECT count(*) FROM {lengths}")).await,
        vec!["39"]
    );
    assert_eq!(
        rows(
            &ctx,
            &format!("SELECT DISTINCT b FROM {} ORDER BY b", paths("b.id AS b"))
        )
        .await,
        rows(&ctx, &format!("SELECT DISTINCT b FROM {whole} ORDER BY b")).await
    );
}

// ---- A path variable over several single edges (URSA-34) --------------------

#[tokio::test]
async fn a_path_variable_over_several_single_edges() {
    let ctx = students().await;
    // Daniel's walks of two edges: the nodes' ids and the edges' rows in
    // `know`, as `edges(p)` of a searched path numbers them.
    let two = "SELECT * FROM GRAPH_TABLE (pg
                 MATCH p = (a:person WHERE a.id = 0)-[e:knows]->(b)-[:knows]->(c)
                 COLUMNS (vertices(p), edges(p), path_length(p), c.name)) ORDER BY 1";
    assert_eq!(
        rows(&ctx, two).await,
        [
            "[0, 1, 2]|[0, 4]|2|Gabor",
            "[0, 1, 3]|[0, 5]|2|Peter",
            "[0, 2, 3]|[1, 6]|2|Peter",
            "[0, 3, 0]|[2, 3]|2|Daniel",
        ]
    );
    let header = ok(&ctx, two).await;
    assert_contains(&header, "| vertices(p) | edges(p) | path_length(p) | name ");

    // The same walks as the search of `{2,2}` finds them.
    let searched = rows(
        &ctx,
        "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 0)-[e:knows]->{2,2}(c)
           COLUMNS (vertices(p), edges(p), path_length(p), c.name)) ORDER BY 1",
    )
    .await;
    assert_eq!(rows(&ctx, two).await, searched);

    // Read without the edges, from every node, in a condition, and under
    // a name of the query's.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person)-[:knows]->(b)-[:knows]->(c)-[:knows]->(d)
               WHERE path_length(p) = 3 AND vertices(p)[1] = 4
               COLUMNS (vertices(p) AS nodes, path_length(p) + 1 AS n)) ORDER BY 1"
        )
        .await,
        ["[4, 3, 0, 1]|4", "[4, 3, 0, 2]|4", "[4, 3, 0, 3]|4"]
    );

    // Two edge tables, to a node of another vertex table: each edge's row
    // is its row in its own table.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM GRAPH_TABLE (pg
               MATCH p = (a:person WHERE a.id = 4)-[:knows]->(b:person)-[:studyat]->(s:school)
               COLUMNS (vertices(p), edges(p), s.name))"
        )
        .await,
        ["[4, 3, 1]|[7, 3]|UVA"]
    );

    // Undirected edges, and a second path beside it.
    let count = |columns: &str, path: &str| {
        format!(
            "SELECT count(*) FROM GRAPH_TABLE (pg
               MATCH {path}(a:person WHERE a.id = 4)-[:knows]-(b)-[:knows]-(c), (c)-[:knows]->(d)
               COLUMNS ({columns}))"
        )
    };
    assert_eq!(
        rows(&ctx, &count("vertices(p), edges(p)", "p = ")).await,
        rows(&ctx, &count("a.id", "")).await
    );

    for (sql, expected) in [
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person)-[:knows]->(b)-[:knows]->(c) COLUMNS (element_id(p)))",
            "element_id(p) of a path of several edges is not supported yet; use vertices(p) and edges(p)",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH b = (a:person)-[:knows]->(b)-[:knows]->(c) COLUMNS (a.id))",
            "'b' names a path and another variable",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = ACYCLIC (a:person)-[:knows]->(b)-[:studyat]->(c) COLUMNS (a.id))",
            "ACYCLIC over a path of several edges needs its nodes to be of one vertex table for now",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = TRAIL (a:person)-[]->(b)-[:knows]->(c) COLUMNS (a.id))",
            "TRAIL over a path of several edges needs each edge to be of one edge table, and one of them can be \
             of know, studyat; give it one label",
        ),
    ] {
        assert_contains(&err(&ctx, sql).await, expected);
    }
}

/// A selector over a path of several edges keeps, per pair of the path's
/// first and last nodes, the shortest of the whole path (URSA-34).
#[tokio::test]
async fn a_selector_over_several_edges() {
    let ctx = students().await;
    let path = "(a:person WHERE a.id = 0)-[k:knows]->*(b:person)-[s:studyat]->(c:school)";
    // Daniel studies at VU himself; UVA is one acquaintance away, by two.
    let sql = format!(
        "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST {path} \
         COLUMNS (c.name, path_length(p), vertices(p), edges(p))) ORDER BY 1"
    );
    assert_eq!(
        rows(&ctx, &sql).await,
        ["UVA|2|[0, 2, 1]|[1, 2]", "VU|1|[0, 0]|[0]"]
    );
    let sql = format!(
        "SELECT * FROM GRAPH_TABLE (pg MATCH p = ALL SHORTEST {path} \
         COLUMNS (c.name, b.id, path_length(p), vertices(p), edges(p))) ORDER BY 1, 2"
    );
    assert_eq!(
        rows(&ctx, &sql).await,
        [
            "UVA|2|2|[0, 2, 1]|[1, 2]",
            "UVA|3|2|[0, 3, 1]|[2, 3]",
            "VU|0|1|[0, 0]|[0]"
        ]
    );
    // The same rows as the shortest of every path, counted outside.
    let all = "SELECT name, min(n) FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 0)\
               -[k:knows]->{0,4}(b:person)-[s:studyat]->(c:school) \
               COLUMNS (c.name, path_length(p) AS n)) GROUP BY name ORDER BY 1";
    assert_eq!(rows(&ctx, all).await, ["UVA|2", "VU|1"]);
    // Without a variable, from every node, and written the other way round.
    let sql = "SELECT id, count(*) FROM GRAPH_TABLE (pg MATCH ANY SHORTEST \
               (a:person)-[k:knows]->*(b:person)-[s:studyat]->(c:school) COLUMNS (a.id, c.name)) \
               GROUP BY id ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["0|2", "1|2", "2|2", "3|2", "4|2"]);
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST \
               (c:school)<-[s:studyat]-(b:person)<-[k:knows]-*(a:person WHERE a.id = 0) \
               COLUMNS (c.name, vertices(p) AS v)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["UVA|[1, 2, 0]", "VU|[0, 0]"]);
    // Single edges only: one of the paths of two edges per pair of ends.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST (a:person)-[:knows]->(b)-[:knows]->(c) \
               WHERE a.id = 0 COLUMNS (c.id AS c, vertices(p) AS v)) ORDER BY 1";
    assert_eq!(
        rows(&ctx, sql).await,
        ["0|[0, 3, 0]", "2|[0, 1, 2]", "3|[0, 1, 3]"]
    );
    // Two searched edges, and the two shortest.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = SHORTEST 2 (a:person WHERE a.id = 4)-[:knows]->+(b)\
               -[:knows]->+(c:person WHERE c.id = 1) COLUMNS (b.id, path_length(p) AS n, vertices(p) AS v)) \
               ORDER BY 1";
    assert_eq!(
        rows(&ctx, sql).await,
        ["0|3|[4, 3, 0, 1]", "3|3|[4, 3, 0, 1]"]
    );
    // KEEP is the selector before the path.
    let sql = format!(
        "SELECT * FROM GRAPH_TABLE (pg MATCH {path} KEEP ANY SHORTEST COLUMNS (c.name)) ORDER BY 1"
    );
    assert_eq!(rows(&ctx, &sql).await, ["UVA", "VU"]);

    for (sql, expected) in [
        (
            format!("SELECT * FROM GRAPH_TABLE (pg MATCH ANY SHORTEST {path}, (c)<-[:studyat]-(d) COLUMNS (d.id))"),
            "ANY SHORTEST over a path of several edges must be the only path of the MATCH for now",
        ),
        (
            format!("SELECT * FROM GRAPH_TABLE (pg MATCH ANY SHORTEST {path} WHERE b.id > 1 COLUMNS (c.name))"),
            "the condition after the pattern reads 'b', inside a path of several edges with ANY SHORTEST",
        ),
        (
            format!("SELECT * FROM GRAPH_TABLE (pg MATCH p = ALL SHORTEST {path} WHERE path_length(p) > 1 COLUMNS (c.name))"),
            "the condition after the pattern reads 'p', inside a path of several edges with ALL SHORTEST",
        ),
        (
            format!("SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST {path} COLUMNS (element_id(p)))"),
            "element_id(p) of a path of several edges is not supported yet",
        ),
    ] {
        assert_contains(&err(&ctx, &sql).await, expected);
    }
}

/// A path variable on a path with a quantified edge among others: every
/// walk, read from its parts (URSA-34).
#[tokio::test]
async fn a_path_variable_over_a_quantified_edge_and_others() {
    let ctx = students().await;
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 4)-[k:knows]->{1,2}(b:person)\
               -[s:studyat]->(c:school) WHERE path_length(p) < 4 \
               COLUMNS (c.name, b.id, path_length(p) AS n, vertices(p) AS v, edges(p) AS e)) ORDER BY 1, 2";
    assert_eq!(
        rows(&ctx, sql).await,
        ["UVA|3|2|[4, 3, 1]|[7, 3]", "VU|0|3|[4, 3, 0, 0]|[7, 3, 0]"]
    );
    // Beside another path.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 4)-[k:knows]->{1,2}(b:person)\
               -[s:studyat]->(c:school), (c)<-[:studyat]-(d:person WHERE d.id = 1) \
               COLUMNS (path_length(p) AS n, d.name))";
    assert_eq!(rows(&ctx, sql).await, ["3|Tavneet"]);
}

/// `KEEP` over several paths is the selector before each (URSA-34).
#[tokio::test]
async fn keep_over_several_paths() {
    let ctx = students().await;
    let sql =
        "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 0)-[k:knows]->*(b:person), \
               (b)-[s:studyat]->(c:school) KEEP ANY SHORTEST COLUMNS (b.id, c.name)) ORDER BY 1";
    let written = "SELECT * FROM GRAPH_TABLE (pg MATCH ANY SHORTEST (a:person WHERE a.id = 0)-[k:knows]->*(b:person), \
                   ANY SHORTEST (b)-[s:studyat]->(c:school) COLUMNS (b.id, c.name)) ORDER BY 1";
    let expected = ["0|VU", "1|VU", "2|UVA", "3|UVA"];
    assert_eq!(rows(&ctx, sql).await, expected);
    assert_eq!(rows(&ctx, written).await, expected);
}

/// `LATERAL GRAPH_TABLE` reads the tables before it: a match per row
/// (URSA-34, URSA-141).
#[tokio::test]
async fn a_lateral_graph_table() {
    let ctx = students().await;
    let sql = "SELECT s.name, g.b FROM student s, LATERAL GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->(b:person) \
               WHERE a.id = s.id COLUMNS (b.id AS b)) g ORDER BY s.id, 2";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "Daniel|1",
            "Daniel|2",
            "Daniel|3",
            "Tavneet|2",
            "Tavneet|3",
            "Gabor|3",
            "Peter|0",
            "David|3"
        ]
    );
    // A search from the row's node: the search starts there, once per row.
    let sql = "SELECT s.id, g.* FROM student s, LATERAL GRAPH_TABLE (pg MATCH p = ANY SHORTEST \
               (a:person WHERE a.id = s.id)-[k:knows]->*(b:person WHERE b.id = 0) \
               COLUMNS (path_length(p) AS n, vertices(p) AS v)) g ORDER BY 1";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "0|0|[0]",
            "1|2|[1, 3, 0]",
            "2|2|[2, 3, 0]",
            "3|1|[3, 0]",
            "4|2|[4, 3, 0]"
        ]
    );
    // The row's values in COLUMNS, a path of several edges, and a parameter
    // table of one row, as a query with parameters is written.
    let sql = "WITH params AS (SELECT 0 AS person, 'UVA' AS school) \
               SELECT g.* FROM params, LATERAL GRAPH_TABLE (pg MATCH p = ANY SHORTEST \
               (a:person WHERE a.id = params.person)-[k:knows]->*(b:person)-[s:studyat]->\
               (c:school WHERE c.name = params.school) \
               COLUMNS (params.school AS wanted, c.name, path_length(p) AS n)) g";
    assert_eq!(rows(&ctx, sql).await, ["UVA|UVA|2"]);
    // LEFT JOIN LATERAL keeps a row without a match.
    let sql = "SELECT s.id, g.b FROM student s LEFT JOIN LATERAL GRAPH_TABLE (pg MATCH \
               (a:person WHERE a.id = s.id)-[k:knows]->(b:person WHERE b.id = 0) COLUMNS (b.id AS b)) g \
               ON true ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["0|", "1|", "2|", "3|0", "4|"]);
    let explain = ok(
        &ctx,
        "EXPLAIN SELECT * FROM student s, LATERAL GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->(b:person) \
         WHERE a.id = s.id COLUMNS (b.id AS b))",
    )
    .await;
    assert_contains(&explain, "GraphApplyExec: Inner join, for each (s.id)");
}

/// An aggregate in `COLUMNS` over a quantified edge is over the edges of
/// each path (URSA-34): a group variable's aggregate.
#[tokio::test]
async fn aggregates_over_the_edges_of_a_path() {
    let ctx = students().await;
    // From David: no edge, 4->3 (17), and 4->3->0 (17 and 13).
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 4)-[k:knows]->{0,2}(b:person) \
               COLUMNS (b.id, vertices(p) AS v, sum(k.createdate) AS s, count(k.createdate) AS n, \
               max(k.createdate), array_agg(k.dst ORDER BY k.createdate) AS d)) ORDER BY 1";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "0|[4, 3, 0]|30|2|17|[0, 3]",
            "3|[4, 3]|17|1|17|[3]",
            "4|[4]||0||"
        ]
    );
    // In an expression, with a selector, and without a path variable.
    let sql =
        "SELECT * FROM GRAPH_TABLE (pg MATCH ALL SHORTEST (a:person WHERE a.id = 0)-[k:knows]->*\
               (b:person WHERE b.id = 3) COLUMNS (sum(k.createdate) * 2 AS cost))";
    assert_eq!(rows(&ctx, sql).await, ["24"]);
    // Either way along the edges: both paths to Daniel, by 3->0 and by 0->3.
    let sql =
        "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 4)-[k:knows]-{1,2}(b:person) \
               COLUMNS (b.id, sum(k.createdate) AS s)) ORDER BY 1, 2";
    assert_eq!(
        rows(&ctx, sql).await,
        ["0|29", "0|30", "1|32", "2|33", "3|17", "4|34"]
    );
    // In a path of several edges, each quantified edge has its own; the path
    // of no `knows` edge has none.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST (a:person WHERE a.id = 4)-[k:knows]->*\
               (b:person)-[s:studyat]->(c:school) \
               COLUMNS (c.name, sum(k.createdate) AS cost, path_length(p) AS n)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["UVA||1", "VU|30|3"]);
    // The same as the edges' rows, unnested and summed outside.
    let outside = "SELECT b, sum(createdate) FROM (SELECT b, m, unnest(e) AS e FROM GRAPH_TABLE (pg MATCH p = \
                   (a:person WHERE a.id = 0)-[k:knows]->{1,3}(b:person) COLUMNS (b.id AS b, edges(p) AS e, \
                   MATCHNUM() AS m)) ) JOIN (SELECT row_number() OVER () - 1 AS r, createdate FROM know) \
                   ON e = r GROUP BY b, m ORDER BY 1, 2";
    let inside =
        "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 0)-[k:knows]->{1,3}(b:person) \
                  COLUMNS (b.id AS b, sum(k.createdate) AS s)) ORDER BY 1, 2";
    assert_eq!(rows(&ctx, inside).await, rows(&ctx, outside).await);

    for (sql, expected) in [
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->{1,2}(b:person) COLUMNS (sum(k.createdate + a.id)))",
            "sum(k.createdate + a.id) is an aggregate over the edges of 'k', so it can read only k's properties; it also reads 'a'",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->(b:person) COLUMNS (sum(k.createdate)))",
            "aggregates in COLUMNS need a quantified edge variable, as sum(e.amount) for -[e]->{1,3}",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->{1,2}(b:person) COLUMNS (k.createdate))",
            "edge 'k' is quantified, so it stands for several edges; use an aggregate in COLUMNS, as sum(k.amount), or edges(p)",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person)-[k:knows]->{1,2}(b:person) COLUMNS (sum(k.nope)))",
            "nope",
        ),
    ] {
        assert_contains(&err(&ctx, sql).await, expected);
    }
}

#[tokio::test]
async fn one_row_per_vertex_and_step() {
    let ctx = students().await;
    // From David: no edge, 4->3, and 4->3->0. A step is a vertex, the edge
    // from it and the vertex after; a path of no edges has one step, of its
    // vertex alone. Vertices are numbered 1, 3, 5 and the edges between them
    // 2, 4.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 4)-[k:knows]->{0,2}(b:person) \
               ONE ROW PER STEP (x, e, y) COLUMNS (b.id AS b, path_length(p) AS n, x.name AS x, e.createdate, \
               y.name AS y, element_number(x) AS nx, element_number(e) AS ne, element_number(y) AS ny, \
               element_id(e) AS ie, element_id(y) AS iy)) ORDER BY b, nx";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "0|2|David|17|Peter|1|2|3|7|3",
            "0|2|Peter|13|Daniel|3|4|5|3|0",
            "3|1|David|17|Peter|1|2|3|7|3",
            "4|0|David|||1||||"
        ]
    );
    // Per vertex, with the match's own columns beside the vertex's.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 4)-[k:knows]->{0,2}(b:person) \
               ONE ROW PER VERTEX (v) COLUMNS (b.id AS b, v.*, element_number(v) AS n, MATCHNUM() AS m, a.name)) \
               ORDER BY b, n";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "0|4|David|1|3|David",
            "0|3|Peter|3|3|David",
            "0|0|Daniel|5|3|David",
            "3|4|David|1|2|David",
            "3|3|Peter|3|2|David",
            "4|4|David|1|1|David"
        ]
    );
    // COLUMNS (*), and COLUMNS left out, are the clause's variables.
    let sql =
        "SELECT * FROM GRAPH_TABLE (pg MATCH ANY SHORTEST (a:person WHERE a.id = 4)-[k:knows]->*\
               (b:person WHERE b.id = 0) ONE ROW PER STEP (x, e, y)) ORDER BY 1";
    let all = ["3|Peter|3|0|13|0|Daniel", "4|David|4|3|17|3|Peter"];
    assert_eq!(rows(&ctx, sql).await, all);
    assert_eq!(
        rows(&ctx, &sql.replace("(x, e, y))", "(x, e, y) COLUMNS (*))")).await,
        all
    );
    // Single edges, without a path variable; expressions over both the
    // pattern's variables and the step's.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 4)-[k:knows]->(b:person)-[k2:knows]->(c:person) \
               ONE ROW PER STEP (x, e, y) COLUMNS (c.name, x.name || '>' || y.name AS s, upper(a.name) || x.name AS u, \
               k2.createdate + e.createdate AS d, 1 AS one, k.*)) ORDER BY 1, 2";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "Daniel|David>Peter|DAVIDDavid|30|1|4|3|17",
            "Daniel|Peter>Daniel|DAVIDPeter|26|1|4|3|17"
        ]
    );
    // One path of several, named by IN; an aggregate over the path's edges
    // is the match's, the same in each of its rows.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST (a:person WHERE a.id = 4)-[k:knows]->*(b:person), \
               q = (b)-[s:studyat]->(c:school WHERE c.name = 'VU') ONE ROW PER STEP (x, e, y) IN (p) \
               COLUMNS (b.name AS b, x.name AS x, e.createdate, sum(k.createdate) AS total)) ORDER BY 1, 3";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "Daniel|Peter|13|30",
            "Daniel|David|17|30",
            "Tavneet|Daniel|10|40",
            "Tavneet|Peter|13|40",
            "Tavneet|David|17|40"
        ]
    );
    // A path that is one node has one vertex.
    let sql =
        "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 4) ONE ROW PER VERTEX (v) \
               COLUMNS (v.name, element_number(v) AS n))";
    assert_eq!(rows(&ctx, sql).await, ["David|1"]);
    // Beside a table it reads.
    let sql = "SELECT s.name, g.* FROM student s, LATERAL GRAPH_TABLE (pg MATCH (a:person WHERE a.id = s.id)\
               -[k:knows]->{1,1}(b:person) ONE ROW PER VERTEX (v) COLUMNS (v.name AS v, element_number(v) AS n)) g \
               WHERE s.id = 4 ORDER BY n";
    assert_eq!(rows(&ctx, sql).await, ["David|David|1", "David|Peter|3"]);
    // The same rows as the path's lists, unnested: every vertex, and every
    // edge (a path of no edges has a step without one).
    let walks = "(pg MATCH p = (a:person)-[k:knows]-{0,3}(b:person)";
    assert_eq!(
        rows(&ctx, &format!("SELECT count(*), sum(n) FROM GRAPH_TABLE {walks} ONE ROW PER VERTEX (x) COLUMNS (x.id AS n))")).await,
        rows(&ctx, &format!("SELECT sum(array_length(v)), CAST(sum(list_sum(v)) AS BIGINT) FROM GRAPH_TABLE {walks} COLUMNS (vertices(p) AS v))")).await,
    );
    assert_eq!(
        rows(&ctx, &format!("SELECT count(*), sum(c), count(c) FROM GRAPH_TABLE {walks} ONE ROW PER STEP (x, e, y) COLUMNS (e.createdate AS c))")).await,
        rows(&ctx, &format!("SELECT sum(greatest(n, 1)), sum(s), sum(n) FROM GRAPH_TABLE {walks} COLUMNS (sum(k.createdate) AS s, count(k.src) AS n))")).await,
    );
    // A graph without vertex tables: a vertex is its key.
    ok(
        &ctx,
        "CREATE PROPERTY GRAPH bare EDGE TABLES (know SOURCE KEY (src) DESTINATION KEY (dst))",
    )
    .await;
    let sql = "SELECT * FROM GRAPH_TABLE (bare MATCH (a WHERE a.id = 4)-[k]->{1,2}(b) ONE ROW PER STEP (x, e, y) \
               COLUMNS (b.id AS b, x.*, e.createdate, y.id AS y, element_number(e) AS n)) ORDER BY b, n";
    assert_eq!(
        rows(&ctx, sql).await,
        ["0|4|17|3|2", "0|3|13|0|4", "3|4|17|3|2"]
    );
    // Keys of several columns.
    ok(
        &ctx,
        "CREATE TABLE stop AS SELECT * FROM (VALUES ('a', 1, 'A1'), ('a', 2, 'A2'), ('b', 1, 'B1')) AS t(line, n, name);
         CREATE TABLE ride AS SELECT * FROM (VALUES ('a', 1, 'a', 2, 5), ('a', 2, 'b', 1, 7)) AS t(l1, n1, l2, n2, minutes);
         CREATE PROPERTY GRAPH net VERTEX TABLES (stop KEY (line, n))
           EDGE TABLES (ride SOURCE KEY (l1, n1) REFERENCES stop (line, n)
                             DESTINATION KEY (l2, n2) REFERENCES stop (line, n))",
    )
    .await;
    let sql = "SELECT * FROM GRAPH_TABLE (net MATCH p = (a WHERE a.name = 'A1')-[h]->{0,2}(b) ONE ROW PER STEP (x, e, y) \
               COLUMNS (b.name AS b, x.name AS x, e.minutes, y.name AS y, element_id(y) AS iy, element_number(e) AS n)) \
               ORDER BY b, n";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "A1|A1||||",
            "A2|A1|5|A2|{line: a, n: 2}|2",
            "B1|A1|5|A2|{line: a, n: 2}|2",
            "B1|A2|7|B1|{line: b, n: 1}|4"
        ]
    );
}

#[tokio::test]
async fn one_row_per_says_what_it_needs() {
    let ctx = students().await;
    let knows = |rest: &str| {
        format!("SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 4)-[k:knows]->(b:person) {rest})")
    };
    for (sql, expected) in [
        (
            // The path's vertices are of two tables.
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST (a:person WHERE a.id = 4)-[k:knows]->*(b:person)\
             -[s:studyat]->(c:school) ONE ROW PER STEP (x, e, y) COLUMNS (x.name))"
                .to_string(),
            "in GRAPH_TABLE: ONE ROW PER STEP needs a path whose vertices are rows of one table, so that 'x' has \
             one set of properties; here they are rows of school, student. Return vertices(p) in COLUMNS instead, \
             and unnest it",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST (a:person WHERE a.id = 4)-[k:knows]->*(b:person), \
             q = (b)-[s:studyat]->(c:school) ONE ROW PER STEP (x, e, y) COLUMNS (x.name))"
                .to_string(),
            "in GRAPH_TABLE: the pattern has several paths, so ONE ROW PER STEP says which one's rows it gives: \
             name the path, as p = (a)-[e]->*(b), and write IN (p) after the clause's variables",
        ),
        (
            knows("ONE ROW PER STEP (x, e, y) IN (q) COLUMNS (x.id)"),
            "in GRAPH_TABLE: ONE ROW PER STEP … IN (q) names no path of the pattern; name the path, as \
             q = (a)-[e]->*(b)",
        ),
        (
            knows("ONE ROW PER STEP (x, k, y) COLUMNS (x.name)"),
            "in GRAPH_TABLE: ONE ROW PER STEP names 'k', which the pattern names too; give the row's variable a \
             name of its own",
        ),
        (
            knows("ONE ROW PER VERTEX (x, y) COLUMNS (x.id)"),
            "in GRAPH_TABLE: ONE ROW PER VERTEX takes one variable, as ONE ROW PER VERTEX (x)",
        ),
        (
            knows("ONE ROW PER STEP (x, y) COLUMNS (x.id)"),
            "in GRAPH_TABLE: ONE ROW PER STEP takes three variables, a step's first vertex, its edge and its \
             second vertex, as ONE ROW PER STEP (x, e, y)",
        ),
        (
            knows("ONE ROW PER STEP x COLUMNS (x.id)"),
            "in GRAPH_TABLE: ONE ROW PER STEP names its variables, as ONE ROW PER STEP (x, e, y); found 'x'",
        ),
        (
            knows("ONE ROW PER VERTEX (x) COLUMNS (element_number(a))"),
            "in GRAPH_TABLE: element_number() takes a variable of ONE ROW PER VERTEX, as element_number(x): its \
             place in the path",
        ),
        (
            knows("ONE ROW PER VERTEX (x) COLUMNS (count(x.id))"),
            "in GRAPH_TABLE: an aggregate in COLUMNS is over the edges of a path, as sum(e.amount) for \
             -[e]->{1,3}, and not over a variable of ONE ROW PER VERTEX, which is one vertex or edge in each row. \
             To aggregate over the rows, aggregate outside: SELECT count(*) FROM GRAPH_TABLE (…)",
        ),
        (
            knows("ONE ROW PER STEP (x, e, y) COLUMNS (vertices(x))"),
            "in GRAPH_TABLE: vertices() does not take a variable of ONE ROW PER STEP yet; of such a variable \
             there are its properties, element_id() and element_number()",
        ),
        (
            knows("ONE ROW PER VERTEX (x) COLUMNS (z.id)"),
            "in GRAPH_TABLE: 'z' is not a variable of the pattern",
        ),
        (
            "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 4) ONE ROW PER STEP (v, e, w) COLUMNS (v.name))"
                .to_string(),
            "in GRAPH_TABLE: ONE ROW PER STEP needs a path with an edge, as (a)-[e]->*(b); for a path that is \
             one node, use ONE ROW PER VERTEX (x)",
        ),
    ] {
        let message = err(&ctx, &sql).await;
        assert!(message.contains(expected), "{sql}\n{message}");
    }
}

#[tokio::test]
async fn a_repeated_edge_over_several_edge_tables() {
    let ctx = students().await;
    // A person's id and a school's can be equal (0 and 1 are both), and are
    // never taken for one node: from David, the people he reaches by `knows`
    // and the schools any of them study at.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 4)-[e]->{1,2}(b) \
               COLUMNS (element_id(b) AS b, b.name, path_length(p) AS n)) ORDER BY 1, 3";
    assert_eq!(
        rows(&ctx, sql).await,
        ["0|Daniel|2", "1|UVA|1", "1|UVA|2", "3|Peter|1"]
    );
    // With a selector, to a node of another table than the first.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST (a:person WHERE a.id = 4)\
               -[:knows|studyat]->+(b:school) COLUMNS (b.name, path_length(p) AS n)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["UVA|1", "VU|3"]);
    // The same matches as the edge written out once per repeat, which is
    // planned per combination of tables: forwards and either way, beside
    // another edge, and from every node.
    for (edge, node) in [
        ("->", "(a:person WHERE a.id = 4)"),
        ("-", "(a:person WHERE a.id = 4)"),
        ("->", "(a)"),
        ("-", "(a:school)"),
    ] {
        let arrow = |var: &str| match edge {
            "->" => format!("-[{var}]->"),
            _ => format!("-[{var}]-"),
        };
        let query = |middle: &str| {
            format!(
                "SELECT a, b, c, count(*) FROM GRAPH_TABLE (pg MATCH {node}{middle}(b)<-[s:studyat]-(c) \
                 COLUMNS (element_id(a) AS a, b.name AS b, c.id AS c)) GROUP BY ALL ORDER BY ALL"
            )
        };
        let one = arrow("e1");
        let two = format!("{}(m1){}", arrow("e1"), arrow("e2"));
        let three = format!("{}(m1){}(m2){}", arrow("e1"), arrow("e2"), arrow("e3"));
        let mut matches = 0;
        for (quantifier, middle) in [("{1,1}", &one), ("{2,2}", &two), ("{3,3}", &three)] {
            let repeated = format!("{}{quantifier}", arrow("e"));
            let got = rows(&ctx, &query(&repeated)).await;
            matches += got.len();
            // Written out, a pattern no tables fit is an error; repeated,
            // it has no match.
            match run(&ctx, &query(middle)).await {
                Ok(_) => assert_eq!(got, rows(&ctx, &query(middle)).await, "{node}{repeated}"),
                Err(e) => {
                    let message = ursa_engine::user_message(&e);
                    assert!(
                        message.contains("no combination of the tables"),
                        "{message}"
                    );
                    assert!(got.is_empty(), "{node}{repeated}");
                }
            }
        }
        assert!(matches > 0, "{node}{edge}");
    }
    // One edge table between two vertex tables, either way and repeated:
    // people who study where David does, by their school.
    let sql =
        "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 4)-[:studyat]-{2,2}(b:person) \
               COLUMNS (b.name)) ORDER BY 1";
    let written = "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 4)-[:studyat]->(s)<-[:studyat]-(b:person) \
                   COLUMNS (b.name)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["David", "Gabor", "Peter"]);
    assert_eq!(rows(&ctx, sql).await, rows(&ctx, written).await);
    // No edge at all: the node itself, whichever table it is of.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 1)-[:studyat]->{0,1}(b) \
               COLUMNS (b.name)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["Tavneet", "VU"]);
    // Repeated forwards, it ends after one edge: a school studies nowhere.
    let sql = "SELECT count(*) FROM GRAPH_TABLE (pg MATCH (a:person)-[s:studyat]->{1,2}(b) COLUMNS (a.id))";
    assert_eq!(rows(&ctx, sql).await, ["5"]);
    // A condition in the edge is of each table's rows. A property that a
    // table lacks is NULL there, so this one keeps edges of know alone, and
    // gives what the edge gives with that label.
    let any = "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 0)-[e WHERE e.createdate > 11]->{1,2}(b) \
               COLUMNS (b.name, b.id)) ORDER BY 1";
    assert_eq!(rows(&ctx, any).await, ["Daniel|0", "Peter|3"]);
    assert_eq!(
        rows(&ctx, any).await,
        rows(&ctx, &any.replace("[e WHERE", "[e:know WHERE")).await
    );
    // One that holds for rows of both tables.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH (a:person WHERE a.id = 0)\
               -[e WHERE e.createdate IN (10, 14) OR e.schoolid = 1]->{1,3}(b) COLUMNS (b.name, b.id)) ORDER BY 1, 2";
    assert_eq!(rows(&ctx, sql).await, ["Gabor|2", "Tavneet|1", "UVA|1"]);
    // The path's nodes are their keys, of whichever tables: person 0, then
    // person 2 or 3, then school 1.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 0)-[e]->{1,2}(b:school WHERE b.name = 'UVA') \
               COLUMNS (vertices(p) AS v, path_length(p) AS n)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["[0, 2, 1]|2", "[0, 3, 1]|2"]);
    // They are of the keys' type, and are read in the pattern's condition.
    let sql = "SELECT * FROM GRAPH_TABLE (pg MATCH p = ANY SHORTEST (a:person WHERE a.id = 4)-[:studyat]-{2,2}(b:person) \
               WHERE vertices(p)[3] <> 4 COLUMNS (vertices(p)[3] + 10 AS v, b.name)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["12|Gabor", "13|Peter"]);
    // What reads the path's own nodes and edges is refused for now.
    let knows = |rest: &str| {
        format!("SELECT * FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 4)-[e{rest})")
    };
    for (sql, expected) in [
        (
            knows("]->{1,2}(b) COLUMNS (edges(p))"),
            "in GRAPH_TABLE: edges(p) is not available yet for a repeated edge over several edge tables \
             (know, studyat); path_length() and vertices() are, and so are the nodes at its two ends",
        ),
        (
            knows("]->{1,2}(b) ONE ROW PER VERTEX (v) COLUMNS (v.name)"),
            "in GRAPH_TABLE: ONE ROW PER is not available yet for a repeated edge over several edge tables \
             (know, studyat); vertices() gives its path's nodes",
        ),
        (
            knows("]->{1,2}(b) COLUMNS (sum(e.createdate))"),
            "in GRAPH_TABLE: edge 'e' is repeated over several edge tables (know, studyat), so its properties \
             are not read yet",
        ),
        (
            knows(" WHERE e.createdate > a.id]->{1,2}(b) COLUMNS (b.name)"),
            "in GRAPH_TABLE: the condition in a repeated edge over several edge tables (know, studyat) reads \
             a.id; it can read the edge's own properties only",
        ),
        (
            knows(" WHERE e.weight > 1]->{1,2}(b) COLUMNS (b.name)"),
            "in GRAPH_TABLE: the condition in a repeated edge over several edge tables (know, studyat) reads \
             'weight', which none of them has",
        ),
    ] {
        let message = err(&ctx, &sql).await;
        assert!(message.contains(expected), "{sql}\n{message}");
    }
}

/// A path mode over a path of several edges (URSA-34): each searched part has
/// the mode, and the whole path too. The walks, with the mode's rule applied
/// outside the pattern, are the same paths.
#[tokio::test]
async fn a_path_mode_over_several_edges() {
    let ctx = students().await;
    let paths = |mode: &str, pattern: &str, kept: &str| {
        format!(
            "SELECT * FROM (SELECT * FROM GRAPH_TABLE (pg MATCH p = {mode} (a:person WHERE a.id = 0){pattern} \
             COLUMNS (vertices(p) AS v, edges(p) AS e))) WHERE {kept} ORDER BY 1, 2"
        )
    };
    let all_distinct =
        |list: &str| format!("array_length(array_distinct({list})) = array_length({list})");
    let simple = format!(
        "({} OR (v[1] = v[-1] AND {}))",
        all_distinct("v"),
        all_distinct("array_slice(v, 1, CAST(array_length(v) AS BIGINT) - 1)")
    );
    for pattern in [
        "-[k:knows]->{1,3}(b)-[j:knows]->(c)",
        "-[k:knows]->(b)-[j:knows]->{0,3}(c)",
        "-[k:knows]->{1,2}(b)-[j:knows]->{1,2}(c)",
        "-[k:knows]->(b)-[j:knows]->(c)-[l:knows]->(d)",
        "-[k:knows]-{1,2}(b)-[j:knows]-(c)",
    ] {
        for (mode, kept) in [
            ("TRAIL", all_distinct("e")),
            ("ACYCLIC", all_distinct("v")),
            ("SIMPLE", simple.clone()),
        ] {
            let with_mode = rows(&ctx, &paths(mode, pattern, "true")).await;
            let walks = rows(&ctx, &paths("", pattern, &kept)).await;
            assert!(!with_mode.is_empty(), "{mode} {pattern}");
            assert_eq!(with_mode, walks, "{mode} {pattern}");
        }
    }
    // The modes differ: a walk back to the start is a trail and simple, and
    // not acyclic.
    let closed = "-[k:knows]->(b)-[j:knows]->(c) WHERE c.id = 0";
    assert_eq!(
        rows(&ctx, &paths("TRAIL", closed, "true")).await,
        ["[0, 3, 0]|[2, 3]"]
    );
    assert_eq!(
        rows(&ctx, &paths("SIMPLE", closed, "true")).await,
        ["[0, 3, 0]|[2, 3]"]
    );
    assert!(rows(&ctx, &paths("ACYCLIC", closed, "true"))
        .await
        .is_empty());
    // Without an upper bound the mode ends the search: one edge and then any
    // number is one or more.
    let ends = |pattern: &str| {
        format!(
            "SELECT * FROM GRAPH_TABLE (pg MATCH p = ACYCLIC (a:person WHERE a.id = 0){pattern} \
             COLUMNS (vertices(p) AS v)) ORDER BY 1"
        )
    };
    assert_eq!(
        rows(&ctx, &ends("-[:knows]->(b)-[:knows]->*(c)")).await,
        rows(&ctx, &ends("-[:knows]->+(c)")).await
    );
    // A trail's edges are compared within their edge table: an edge of know
    // and one of studyat with the same number are two edges.
    let mixed = "SELECT count(*) FROM GRAPH_TABLE (pg MATCH TRAIL (a:person WHERE a.id = 0)-[k:knows]->{1,2}(b)\
                 -[s:studyat]->(c) COLUMNS (a.id))";
    let walked = "SELECT count(*) FROM GRAPH_TABLE (pg MATCH p = (a:person WHERE a.id = 0)-[k:knows]->{1,2}(b)\
                  -[s:studyat]->(c) COLUMNS (array_slice(edges(p), 1, path_length(p) - 1) AS e)) \
                  WHERE coalesce(array_length(array_distinct(e)), 0) = coalesce(array_length(e), 0)";
    assert_eq!(rows(&ctx, mixed).await, rows(&ctx, walked).await);
}
