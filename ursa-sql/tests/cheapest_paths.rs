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
            "ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->{3,}(b)",
            "at least 3 edges needs an upper bound too, as ->{3,10}",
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
    // The total cost is a cheapest path's.
    let message = err(
        &ctx,
        "SELECT * FROM GRAPH_TABLE (g MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]->*(b) COLUMNS (path_cost(p)))",
    )
    .await;
    assert!(
        message.contains("path_cost(p) is what the edges of a cheapest path cost together"),
        "{message}"
    );
    // Edges whose cost is no such number can be left out.
    let kept = matched("ANY CHEAPEST (a WHERE a.id = 0)-[e WHERE e.w > 5 COST e.w - 5]->*(b)");
    assert!(!rows(&ctx, &kept).await.is_empty());
}

/// The least cost of a walk from `from` of each number of edges up to
/// `most`, by joins: `(edges, id, cost)` rows. `either` takes each road
/// both ways.
fn walks(from: u32, most: u32, either: bool) -> String {
    let roads = match either {
        false => "SELECT s, d, w FROM road",
        true => "SELECT s, d, w FROM road UNION ALL SELECT d, s, w FROM road WHERE s <> d",
    };
    let mut ctes = vec![
        format!("roads AS ({roads})"),
        format!("w0 AS (SELECT {from} AS id, 0 AS cost)"),
    ];
    for h in 1..=most {
        ctes.push(format!(
            "w{h} AS (SELECT d AS id, min(cost + w) AS cost FROM w{} JOIN roads ON s = id GROUP BY d)",
            h - 1
        ));
    }
    let all: Vec<String> = (0..=most)
        .map(|h| format!("SELECT {h} AS edges, id, cost FROM w{h}"))
        .collect();
    format!(
        "WITH {}, walks AS ({})",
        ctes.join(", "),
        all.join(" UNION ALL ")
    )
}

/// With an upper bound the path is the cheapest of those of so many edges:
/// what joins of so many roads give.
#[tokio::test]
async fn a_limit_on_the_edges() {
    let ctx = roads().await;
    for (edge, either) in [("-[e COST e.w]->", false), ("-[e COST e.w]-", true)] {
        for (least, most) in [
            (1, 1),
            (1, 2),
            (1, 3),
            (1, 4),
            (0, 3),
            (2, 4),
            (3, 3),
            (0, 0),
        ] {
            for from in [0, 23] {
                let cheapest = format!(
                    "SELECT id, cost, cost = added AND n BETWEEN {least} AND {most} AND array_length(v) = n + 1 AND v[1] = {from} AND v[-1] = id                      FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id = {from}){edge}{{{least},{most}}}(b)                      COLUMNS (b.id AS id, path_cost(p) AS cost, CAST(coalesce(sum(e.w), 0) AS DOUBLE) AS added, path_length(p) AS n, vertices(p) AS v)) ORDER BY 1"
                );
                let joined = format!(
                    "{} SELECT id, CAST(min(cost) AS DOUBLE), true FROM walks WHERE edges BETWEEN {least} AND {most} GROUP BY id ORDER BY 1",
                    walks(from, most, either)
                );
                let found = rows(&ctx, &cheapest).await;
                assert!(!found.is_empty());
                assert_eq!(
                    found,
                    rows(&ctx, &joined).await,
                    "{edge}{{{least},{most}}} from {from}"
                );
            }
        }
    }
    // Among paths of one cost, the one of fewer edges.
    let fewest = format!(
        "{}, least AS (SELECT id, min(cost) AS cost FROM walks GROUP BY id)          SELECT id, min(edges) FROM walks JOIN least USING (id, cost) GROUP BY id ORDER BY 1",
        walks(0, 4, false)
    );
    let lengths = "SELECT id, n FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->{0,4}(b) \
                   COLUMNS (b.id AS id, path_length(p) AS n)) ORDER BY 1";
    assert_eq!(rows(&ctx, lengths).await, rows(&ctx, &fewest).await);
    // Each step of a path is a road from the one node to the next.
    let stepped = "WITH paths AS (
           SELECT * FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->{2,4}(b)
             COLUMNS (vertices(p) AS v, edges(p) AS ed, path_length(p) AS n))),
         numbered AS (SELECT s, d, w, row_number() OVER () - 1 AS r FROM road),
         stepped AS (SELECT v, ed, unnest(range(1, n + 1)) AS i FROM paths),
         steps AS (SELECT v, ed[i] AS r, i FROM stepped)
         SELECT count(*), count(*) FILTER (WHERE v[i] = s AND v[i + 1] = d) FROM steps JOIN numbered USING (r)";
    let counts = rows(&ctx, stepped).await;
    let (steps, right) = counts[0].split_once('|').unwrap();
    assert!(steps.parse::<u32>().unwrap() > 40, "{counts:?}");
    assert_eq!(steps, right);
    // A limit no path reaches is no limit, and the total is the same.
    for (bounded, unbounded) in [("{0,200}", "*"), ("{1,200}", "+")] {
        let of = |quantifier: &str| {
            format!(
                "SELECT a, b, cost FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id IN (0, 7, 41))-[e COST e.w]->{quantifier}(b) \
                 COLUMNS (a.id AS a, b.id AS b, path_cost(p) AS cost)) ORDER BY 1, 2"
            )
        };
        assert_eq!(
            rows(&ctx, &of(bounded)).await,
            rows(&ctx, &of(unbounded)).await
        );
    }
    // To a target, and with a condition in the edge.
    let to = "SELECT cost FROM GRAPH_TABLE (g MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e WHERE e.w < 5 COST e.w]->{1,3}(b WHERE b.id IN (5, 9, 44)) \
              COLUMNS (b.id AS id, path_cost(p) AS cost)) ORDER BY id";
    let lit = "SELECT cost FROM GRAPH_TABLE (lit MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->{1,3}(b WHERE b.id IN (5, 9, 44)) \
               COLUMNS (b.id AS id, path_cost(p) AS cost)) ORDER BY id";
    assert_eq!(rows(&ctx, to).await, rows(&ctx, lit).await);
}

/// The same roads in four edge tables between two vertex tables (the towns
/// of even and of odd ids): the cheapest paths cost the same.
#[tokio::test]
async fn edges_of_several_tables() {
    let ctx = roads().await;
    run(
        &ctx,
        "CREATE TABLE even AS SELECT id FROM town WHERE id % 2 = 0;
         CREATE TABLE odd AS SELECT id FROM town WHERE id % 2 = 1;
         CREATE TABLE ee AS SELECT * FROM road WHERE s % 2 = 0 AND d % 2 = 0;
         CREATE TABLE eo AS SELECT * FROM road WHERE s % 2 = 0 AND d % 2 = 1;
         CREATE TABLE oe AS SELECT s, d, w AS minutes FROM road WHERE s % 2 = 1 AND d % 2 = 0;
         CREATE TABLE oo AS SELECT * FROM road WHERE s % 2 = 1 AND d % 2 = 1;
         CREATE PROPERTY GRAPH parts VERTEX TABLES (even, odd) EDGE TABLES (
           ee SOURCE KEY (s) REFERENCES even (id) DESTINATION KEY (d) REFERENCES even (id),
           eo SOURCE KEY (s) REFERENCES even (id) DESTINATION KEY (d) REFERENCES odd (id),
           oe SOURCE KEY (s) REFERENCES odd (id) DESTINATION KEY (d) REFERENCES even (id),
           oo SOURCE KEY (s) REFERENCES odd (id) DESTINATION KEY (d) REFERENCES odd (id))",
    )
    .await
    .unwrap();
    // One table names its cost otherwise: a property a table lacks is NULL.
    let cost = "COST coalesce(e.w, e.minutes)";
    for (edge, quantifier) in [
        ("-[e {cost}]->", "*"),
        ("<-[e {cost}]-", "*"),
        ("-[e {cost}]-", "*"),
        ("-[e {cost}]->", "+"),
        ("-[e {cost}]->", "{1,3}"),
        ("-[e {cost}]-", "{2,3}"),
    ] {
        for from in [0, 7] {
            let of = |graph: &str, cost: &str| {
                format!(
                    "SELECT id, cost, n FROM GRAPH_TABLE ({graph} MATCH p = ANY CHEAPEST (a WHERE a.id = {from}){}{quantifier}(b) \
                     COLUMNS (b.id AS id, path_cost(p) AS cost, path_length(p) AS n)) ORDER BY 1",
                    edge.replace("{cost}", cost)
                )
            };
            let found = rows(&ctx, &of("parts", cost)).await;
            assert!(found.len() > 5, "{found:?}");
            assert_eq!(
                found,
                rows(&ctx, &of("g", "COST e.w")).await,
                "{edge}{quantifier} from {from}"
            );
        }
    }
    // Some of the tables, a condition, a target, and the path's nodes.
    let some = "SELECT id, cost, v[1], v[-1] = id, array_length(v) = n + 1 \
                FROM GRAPH_TABLE (parts MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e:ee|eo|oo WHERE e.w < 8 COST e.w * 1.5]->*(b WHERE b.id IN (4, 9, 21, 38)) \
                COLUMNS (b.id AS id, path_cost(p) AS cost, path_length(p) AS n, vertices(p) AS v)) ORDER BY 1";
    let same = "CREATE VIEW kept AS SELECT * FROM road WHERE w < 8 AND NOT (s % 2 = 1 AND d % 2 = 0);
                CREATE PROPERTY GRAPH few VERTEX TABLES (town)
                  EDGE TABLES (kept SOURCE KEY (s) REFERENCES town (id) DESTINATION KEY (d) REFERENCES town (id));
                SELECT id, cost, 0, true AS x, true AS y FROM GRAPH_TABLE (few MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w * 1.5]->*(b WHERE b.id IN (4, 9, 21, 38)) \
                COLUMNS (b.id AS id, path_cost(p) AS cost)) ORDER BY 1";
    let found = rows(&ctx, some).await;
    assert!(!found.is_empty());
    assert_eq!(found, rows(&ctx, same).await);
    // A table without the cost's property has no cost: its edges are left
    // out by a condition, or the search says so.
    let matched = |edge: &str| {
        format!(
            "SELECT id, cost FROM GRAPH_TABLE (parts MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[{edge}]->*(b) \
             COLUMNS (b.id AS id, path_cost(p) AS cost)) ORDER BY 1"
        )
    };
    let message = err(&ctx, &matched("e COST e.w")).await;
    assert!(
        message.contains("ANY CHEAPEST needs every edge's COST to be a number above 0"),
        "{message}"
    );
    assert_eq!(
        rows(&ctx, &matched("e WHERE e.w IS NOT NULL COST e.w")).await,
        rows(&ctx, &matched("e:ee|eo|oo COST e.w")).await
    );
    for (edge, expected) in [
        (
            "e COST e.miles",
            "the COST in a repeated edge over several edge tables (ee, eo, oe, oo) reads 'miles', which none of them has",
        ),
        (
            "e COST a.id",
            "the COST in a repeated edge over several edge tables (ee, eo, oe, oo) reads a.id; it can read the edge's own properties only",
        ),
    ] {
        let message = err(&ctx, &matched(edge)).await;
        assert!(message.contains(expected), "{edge}\n{message}");
    }
    let message = err(
        &ctx,
        "SELECT * FROM GRAPH_TABLE (parts MATCH p = ANY CHEAPEST (a WHERE a.id = 0)-[e COST e.w]->*(b) COLUMNS (sum(e.w)))",
    )
    .await;
    assert!(
        message.contains("what a cheapest path costs is path_cost(p)"),
        "{message}"
    );
}
