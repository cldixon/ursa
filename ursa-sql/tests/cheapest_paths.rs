//! `ANY CHEAPEST` in `GRAPH_TABLE … MATCH`: one path of the least total
//! `COST` between two nodes, checked against `distances`, the function that
//! gives the least total weight from one node.

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<RecordBatch>> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
    }
    Ok(batches)
}

/// The rows of `sql`, each as its cells joined by `|`.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)));
    pretty_format_batches(&batches)
        .unwrap()
        .to_string()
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

/// 45 nodes, five of them with no edge, and 150 edges with whole weights
/// from 1 to 9: many paths cost the same.
async fn roads() -> SessionContext {
    let ctx = ursa_engine::new_session();
    run(
        &ctx,
        "CREATE TABLE town AS SELECT x AS id FROM generate_series(0, 44) t(x);
         CREATE TABLE road AS SELECT (x * 7 + 3) % 40 AS s, (x * 37 + (x / 40) * 11 + 5) % 40 AS d, 1 + (x * x) % 9 AS w
           FROM generate_series(0, 149) t(x);
         CREATE VIEW light AS SELECT * FROM road WHERE w < 5;
         CREATE PROPERTY GRAPH g VERTEX TABLES (town)
           EDGE TABLES (road SOURCE KEY (s) REFERENCES town (id) DESTINATION KEY (d) REFERENCES town (id));
         CREATE PROPERTY GRAPH lit VERTEX TABLES (town)
           EDGE TABLES (light SOURCE KEY (s) REFERENCES town (id) DESTINATION KEY (d) REFERENCES town (id))",
    )
    .await
    .unwrap();
    ctx
}

/// The cost of the cheapest path from `from` to each node it reaches is the
/// distance `distances` gives, in each direction, and the path is one of
/// that cost from the one to the other.
#[tokio::test]
async fn the_cheapest_path_costs_what_distances_says() {
    let ctx = roads().await;
    for (edge, direction) in [
        ("-[e COST e.w]->*", "out"),
        ("<-[e COST e.w]-*", "in"),
        ("-[e COST e.w]-*", "both"),
    ] {
        for from in [0, 7, 23, 41] {
            let cheapest = format!(
                "SELECT id, cost FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id = {from}){edge}(b) \
                 COLUMNS (b.id AS id, CAST(coalesce(sum(e.w), 0) AS DOUBLE) AS cost)) ORDER BY 1"
            );
            let distances = format!(
                "SELECT id, distance FROM distances(g, source => {from}, weight => w, direction => '{direction}') ORDER BY 1"
            );
            let found = rows(&ctx, &cheapest).await;
            assert!(!found.is_empty());
            assert_eq!(found, rows(&ctx, &distances).await, "{edge} from {from}");
        }
    }
    // The path's own lists: it starts and ends at the two nodes, has an
    // edge per step, and its edges' weights, read by their rows, are its cost.
    let checked = "WITH paths AS (
           SELECT * FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->*(b)
             COLUMNS (b.id AS id, vertices(p) AS v, edges(p) AS ed, path_length(p) AS n, coalesce(sum(e.w), 0) AS cost))),
         numbered AS (SELECT s, d, w, row_number() OVER () - 1 AS r FROM road),
         stepped AS (SELECT v, ed, unnest(range(1, n + 1)) AS i FROM paths WHERE n > 0),
         steps AS (SELECT v, ed[i] AS r, i FROM stepped)
         SELECT count(*), count(*) FILTER (WHERE v[i] = s AND v[i + 1] = d) FROM steps JOIN numbered USING (r)";
    let counts = rows(&ctx, checked).await;
    let (steps, right) = counts[0].split_once('|').unwrap();
    assert!(steps.parse::<u32>().unwrap() > 40, "{counts:?}");
    assert_eq!(steps, right);
    let ends = "SELECT count(*) FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->*(b)
                  COLUMNS (b.id AS id, vertices(p) AS v, edges(p) AS ed, path_length(p) AS n))
                WHERE v[1] <> 0 OR v[-1] <> id OR array_length(v) <> n + 1 OR coalesce(array_length(ed), 0) <> n";
    assert_eq!(rows(&ctx, ends).await, ["0"]);
}

/// From several nodes at once, to given nodes, with a condition in the edge,
/// and back to the start.
#[tokio::test]
async fn starts_targets_conditions_and_cycles() {
    let ctx = roads().await;
    // Every start is searched on its own.
    let several = "SELECT a, b, cost FROM GRAPH_TABLE (g MATCH ANY CHEAPEST (a WHERE a.id IN (0, 7, 23))-[e COST e.w]->*(b) \
                   COLUMNS (a.id AS a, b.id AS b, coalesce(sum(e.w), 0) AS cost)) ORDER BY 1, 2";
    let mut one_by_one = Vec::new();
    for from in [0, 7, 23] {
        one_by_one.extend(
            rows(
                &ctx,
                &format!(
                    "SELECT {from}, id, CAST(distance AS BIGINT) FROM distances(g, source => {from}, weight => w) ORDER BY 2"
                ),
            )
            .await,
        );
    }
    assert_eq!(rows(&ctx, several).await, one_by_one);
    // To one node, and to a node that is not reached.
    let to = |target: i64| {
        format!(
            "SELECT cost FROM GRAPH_TABLE (g MATCH ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->*(b WHERE b.id = {target}) \
             COLUMNS (CAST(sum(e.w) AS DOUBLE) AS cost))"
        )
    };
    assert_eq!(
        rows(&ctx, &to(17)).await,
        rows(
            &ctx,
            "SELECT distance FROM distances(g, source => 0, weight => w) WHERE id = 17"
        )
        .await
    );
    assert!(rows(&ctx, &to(44)).await.is_empty());
    // A condition leaves edges out, as a graph without them does.
    let kept = "SELECT id, cost FROM GRAPH_TABLE (g MATCH ANY CHEAPEST (a WHERE a.id = 0)-[e WHERE e.w < 5 COST e.w]->*(b) \
                COLUMNS (b.id AS id, CAST(coalesce(sum(e.w), 0) AS DOUBLE) AS cost)) ORDER BY 1";
    assert_eq!(
        rows(&ctx, kept).await,
        rows(
            &ctx,
            "SELECT id, distance FROM distances(lit, source => 0, weight => w) ORDER BY 1"
        )
        .await
    );
    // The cost is any number read of the edge.
    let doubled = "SELECT id, cost FROM GRAPH_TABLE (g MATCH ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w * 2.0]->*(b) \
                   COLUMNS (b.id AS id, sum(e.w) * 2.0 AS cost)) WHERE id <> 0 ORDER BY 1";
    assert_eq!(
        rows(&ctx, doubled).await,
        rows(&ctx, "SELECT id, distance * 2 FROM distances(g, source => 0, weight => w) WHERE id <> 0 ORDER BY 1").await
    );
    // With +, a path has an edge: the start is reached by its cheapest way
    // round, an edge into it after the cheapest path to that edge's source.
    let round = "SELECT cost FROM GRAPH_TABLE (g MATCH ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->+(b WHERE b.id = 0) \
                 COLUMNS (CAST(sum(e.w) AS DOUBLE) AS cost))";
    let by_hand = "SELECT min(distance + w) FROM distances(g, source => 0, weight => w) JOIN road ON id = s WHERE d = 0";
    assert_eq!(rows(&ctx, round).await, rows(&ctx, by_hand).await);
    let others = "SELECT id, cost FROM GRAPH_TABLE (g MATCH ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->+(b) \
                  COLUMNS (b.id AS id, CAST(sum(e.w) AS DOUBLE) AS cost)) WHERE id <> 0 ORDER BY 1";
    assert_eq!(
        rows(&ctx, others).await,
        rows(&ctx, "SELECT id, distance FROM distances(g, source => 0, weight => w) WHERE id <> 0 ORDER BY 1").await
    );
}

#[tokio::test]
async fn what_is_refused_says_what_to_write() {
    let ctx = roads().await;
    let matched =
        |pattern: &str| format!("SELECT * FROM GRAPH_TABLE (g MATCH {pattern} COLUMNS (b.id))");
    for (pattern, expected) in [
        (
            "ANY CHEAPEST (a WHERE a.id = 0)-[e]->*(b)",
            "ANY CHEAPEST needs what an edge costs: write it in the edge, as -[e COST e.weight]->*",
        ),
        (
            "ANY SHORTEST (a WHERE a.id = 0)-[e COST e.w]->*(b)",
            "the COST in edge 'e' is for the cheapest path: write ANY CHEAPEST before the path",
        ),
        (
            "ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->{1,3}(b)",
            "ANY CHEAPEST takes an edge that repeats without an upper bound",
        ),
        (
            "ALL CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->*(b)",
            "ALL CHEAPEST and the k cheapest are not supported yet",
        ),
        (
            "ANY CHEAPEST TRAIL (a WHERE a.id = 0)-[e COST e.w]->*(b)",
            "ANY CHEAPEST does not take a path mode",
        ),
        (
            "ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->*(b)-[f]->(c)",
            "ANY CHEAPEST takes a path that is one repeated edge between two nodes for now",
        ),
        (
            "ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w > 1]->*(b)",
            "the COST in edge 'e' is a number read of one edge, as COST e.weight; 'e.w > 1' is Boolean",
        ),
        (
            "ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w - 5]->*(b)",
            "ANY CHEAPEST needs every edge's COST to be a number above 0, and it is not for row",
        ),
        (
            "ANY CHEAPEST (a WHERE a.id = 0)-[e COST]->*(b)",
            "COST needs what an edge costs, as COST e.weight",
        ),
    ] {
        let message = err(&ctx, &matched(pattern)).await;
        assert!(message.contains(expected), "{pattern}\n{message}");
    }
    // Edges whose cost is no such number can be left out.
    let kept = matched("ANY CHEAPEST (a WHERE a.id = 0)-[e WHERE e.w > 5 COST e.w - 5]->*(b)");
    assert!(!rows(&ctx, &kept).await.is_empty());
}
