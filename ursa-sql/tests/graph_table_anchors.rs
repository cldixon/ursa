//! A `GRAPH_TABLE` whose start is limited by a subquery, or that goes on from
//! a searched path, follows the edges from there (URSA-215): no plan has a
//! join without a key where an edge connects its sides, and the rows are
//! those of the same match written as plain joins.

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::prelude::SessionContext;

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<RecordBatch>> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
    }
    Ok(batches)
}

/// The rows of `sql`, sorted.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)));
    let options = FormatOptions::default().with_null("NULL");
    let mut out = Vec::new();
    for batch in &batches {
        let columns: Vec<ArrayFormatter> = batch
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
            .collect();
        for row in 0..batch.num_rows() {
            let values: Vec<String> = columns.iter().map(|c| c.value(row).to_string()).collect();
            out.push(values.join("|"));
        }
    }
    out.sort();
    out
}

async fn physical(ctx: &SessionContext, query: &str) -> String {
    let explain = rows(ctx, &format!("EXPLAIN {query}")).await.join("\n");
    explain[explain.find("physical_plan").expect("a physical plan")..].to_string()
}

/// Tables for two graphs. `fleet`: operators, aircraft, models and
/// directives, with string keys. `social`: people, messages and tags, with
/// integer keys that repeat from one table to another.
const TABLES: &[(&str, &str)] = &[
    (
        "operator",
        "SELECT 'CO ' || i AS id, 'operator ' || i AS name FROM generate_series(1, 6) t(i)",
    ),
    (
        "aircraft",
        "SELECT 'AC ' || i AS id, i % 7 AS age FROM generate_series(1, 60) t(i)",
    ),
    (
        "model",
        "SELECT 'M ' || i AS id, 'model ' || i AS name FROM generate_series(1, 9) t(i)",
    ),
    (
        "directive",
        "SELECT 'AD ' || i AS id, 'subject ' || i AS subject FROM generate_series(1, 30) t(i)",
    ),
    (
        "operated_by",
        "SELECT 'AC ' || i AS src, 'CO ' || (1 + i * i % 5) AS dst FROM generate_series(1, 60) t(i)",
    ),
    (
        "registered_as",
        "SELECT 'AC ' || i AS src, 'M ' || (1 + i * 5 % 8) AS dst FROM generate_series(1, 60) t(i)",
    ),
    (
        "applies_to",
        "SELECT 'AD ' || (1 + i % 30) AS src, 'M ' || (1 + i * 7 % 9) AS dst, 'rule ' || (i % 3) AS rule
         FROM generate_series(1, 70) t(i)",
    ),
    (
        "person",
        "SELECT i AS id, 'person ' || i AS name FROM generate_series(1, 20) t(i)",
    ),
    (
        "message",
        "SELECT i AS id, i % 4 = 1 AS is_post, i * 10 AS created FROM generate_series(1, 80) t(i)",
    ),
    (
        "tag",
        "SELECT i AS id, 'tag ' || i AS name FROM generate_series(1, 10) t(i)",
    ),
    (
        "knows",
        "SELECT 1 + i % 20 AS src, 1 + i * 7 % 19 AS dst FROM generate_series(1, 50) t(i)",
    ),
    (
        "has_creator",
        "SELECT i AS src, 1 + i * 11 % 20 AS dst FROM generate_series(1, 80) t(i)",
    ),
    (
        "reply_of",
        "SELECT i AS src, i - 1 AS dst FROM generate_series(1, 80) t(i) WHERE i % 4 <> 1",
    ),
    (
        "has_tag",
        "SELECT 1 + i % 80 AS src, 1 + i * 3 % 10 AS dst FROM generate_series(1, 120) t(i)",
    ),
];

const GRAPHS: &str = "
    CREATE PROPERTY GRAPH fleet
      VERTEX TABLES (operator KEY (id), aircraft KEY (id), model KEY (id), directive KEY (id))
      EDGE TABLES (
        operated_by SOURCE KEY (src) REFERENCES aircraft (id) DESTINATION KEY (dst) REFERENCES operator (id),
        registered_as SOURCE KEY (src) REFERENCES aircraft (id) DESTINATION KEY (dst) REFERENCES model (id),
        applies_to SOURCE KEY (src) REFERENCES directive (id) DESTINATION KEY (dst) REFERENCES model (id));
    CREATE PROPERTY GRAPH social
      VERTEX TABLES (person KEY (id), message KEY (id), tag KEY (id))
      EDGE TABLES (
        knows SOURCE KEY (src) REFERENCES person (id) DESTINATION KEY (dst) REFERENCES person (id),
        has_creator SOURCE KEY (src) REFERENCES message (id) DESTINATION KEY (dst) REFERENCES person (id),
        reply_of SOURCE KEY (src) REFERENCES message (id) DESTINATION KEY (dst) REFERENCES message (id),
        has_tag SOURCE KEY (src) REFERENCES message (id) DESTINATION KEY (dst) REFERENCES tag (id));";

/// The graphs over Parquet files, whose edges have an index, or over tables
/// in memory, whose edges are joined.
async fn session(files: Option<&std::path::Path>) -> SessionContext {
    let ctx = ursa_engine::new_session();
    for (name, query) in TABLES {
        let sql = match files {
            Some(dir) => {
                let file = dir.join(format!("{name}.parquet"));
                let file = file.display();
                format!("COPY ({query}) TO '{file}'; CREATE VIEW {name} AS SELECT * FROM '{file}'")
            }
            None => format!("CREATE TABLE {name} AS {query}"),
        };
        run(&ctx, &sql).await.unwrap();
    }
    run(&ctx, GRAPHS).await.unwrap();
    ctx
}

/// `matched` gives the rows of `joined` however it runs, and no plan of it
/// has a join without a key.
async fn check(matched: &str, joined: &str, any_rows: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (files, memory) = (session(Some(dir.path())).await, session(None).await);
    for ctx in [&files, &memory] {
        // DataFusion 55.2 loses rows of plain joins of tables with columns of
        // one name when a join above them gives them its keys: it finds the
        // column a dynamic filter is on by its name alone.
        let dynamic = "SET datafusion.optimizer.enable_dynamic_filter_pushdown";
        run(ctx, &format!("{dynamic} = false")).await.unwrap();
        let expected = rows(ctx, joined).await;
        run(ctx, &format!("{dynamic} = true")).await.unwrap();
        assert_eq!(!expected.is_empty(), any_rows, "{joined}\n{expected:#?}");
        for (partitions, expand) in [(4, true), (4, false), (1, true), (1, false)] {
            let set = format!(
                "SET datafusion.execution.target_partitions = {partitions};
                 SET ursa.pattern_expand = {expand}"
            );
            run(ctx, &set).await.unwrap();
            let plan = physical(ctx, matched).await;
            let how = format!("{matched}\n{set}\n{plan}");
            assert!(!plan.contains("CrossJoinExec"), "{how}");
            assert!(!plan.contains("NestedLoopJoinExec"), "{how}");
            assert_eq!(rows(ctx, matched).await, expected, "{how}");
        }
    }
}

/// Subqueries of operators, and whether any operator they give has aircraft:
/// one, several, some twice, NULLs among them, only NULL, none, and ids that
/// are no operator's.
const OPERATORS: &[(&str, bool)] = &[
    ("SELECT 'CO 1'", true),
    ("SELECT * FROM (VALUES ('CO 1'), ('CO 2')) v(x)", true),
    (
        "SELECT * FROM (VALUES ('CO 2'), ('CO 2'), ('CO 1'), ('CO 2')) v(x)",
        true,
    ),
    (
        "SELECT * FROM (VALUES ('CO 2'), (NULL), ('CO 99'), (NULL)) v(x)",
        true,
    ),
    ("SELECT CAST(NULL AS VARCHAR)", false),
    ("SELECT 'CO 1' WHERE false", false),
    ("SELECT 'CO 99'", false),
];

const FLEET_JOINS: &str = "FROM operator o JOIN operated_by ob ON ob.dst = o.id
    JOIN aircraft a ON a.id = ob.src JOIN registered_as ra ON ra.src = a.id
    JOIN model m ON m.id = ra.dst JOIN applies_to t ON t.dst = m.id
    JOIN directive d ON d.id = t.src";

/// The issue's chain, with an edge whose column is read (which is joined) and
/// with every edge followed on the index.
#[tokio::test(flavor = "multi_thread")]
async fn a_chain_from_a_subquery() {
    for (operators, any) in OPERATORS {
        for (edge, columns, joined) in [
            (
                "t:applies_to",
                "o.id AS o, a.id AS a, m.id AS m, d.id AS d, t.rule AS r",
                "o.id, a.id, m.id, d.id, t.rule",
            ),
            (
                ":applies_to",
                "o.name AS o, a.age AS a, m.id AS m, d.subject AS d",
                "o.name, a.age, m.id, d.subject",
            ),
            (":applies_to", "a.id AS a, d.id AS d", "a.id, d.id"),
        ] {
            check(
                &format!(
                    "SELECT * FROM GRAPH_TABLE (fleet
                     MATCH (o:operator WHERE o.id IN ({operators}))<-[:operated_by]-(a:aircraft)
                           -[:registered_as]->(m:model)<-[{edge}]-(d:directive)
                     COLUMNS ({columns}))"
                ),
                &format!("SELECT {joined} {FLEET_JOINS} WHERE o.id IN ({operators})"),
                *any,
            )
            .await;
        }
    }
}

/// The same chain written from its other end, and limited in its middle, in
/// the pattern's `WHERE`, by a property, by `NOT IN` and by an equality.
#[tokio::test(flavor = "multi_thread")]
async fn a_chain_limited_anywhere() {
    let backward = "MATCH (d:directive)-[t:applies_to]->(m:model)<-[:registered_as]-(a:aircraft)
                    -[:operated_by]->(o:operator)";
    let forward = "MATCH (o:operator)<-[:operated_by]-(a:aircraft)-[:registered_as]->(m:model)
                   <-[:applies_to]-(d:directive)";
    for condition in [
        "o.id IN (SELECT 'CO 2')",
        "m.id IN (SELECT 'M ' || i FROM generate_series(2, 4) s(i))",
        "a.id IN (SELECT * FROM (VALUES ('AC 3'), ('AC 3'), (NULL), ('AC 9')) v(x))",
        "d.id IN (SELECT 'AD 7')",
        "o.name IN (SELECT 'operator 2')",
        "o.id = (SELECT 'CO 2')",
        "o.id NOT IN (SELECT 'CO 2')",
        "a.id IN (SELECT 'AC ' || i FROM generate_series(1, 20) s(i)) AND a.age > 2",
        "o.id IN (SELECT 'CO 2') AND d.id IN (SELECT 'AD ' || i FROM generate_series(1, 9) s(i))",
        "(o.id IN (SELECT 'CO 2') OR m.id = 'M 3')",
        "m.name IN (SELECT 'model 3') AND a.age < 5",
    ] {
        for (matched, columns) in [
            (
                backward,
                "o.id AS o, a.id AS a, m.id AS m, d.id AS d, t.rule AS r",
            ),
            (forward, "o.id AS o, a.id AS a, m.name AS m, d.id AS d"),
        ] {
            let query = format!(
                "SELECT * FROM GRAPH_TABLE (fleet {matched} WHERE {condition} COLUMNS ({columns}))"
            );
            let joined = format!("SELECT {columns} {FLEET_JOINS} WHERE {condition}");
            check(&query, &joined, true).await;
        }
    }
}

/// Five steps from a node bound by its key, between tables whose keys the
/// match need not look up and tables it reads.
#[tokio::test(flavor = "multi_thread")]
async fn five_steps_from_a_key() {
    for bound in ["a.id = 7", "a.id IN (7, 8)", "a.id IN (SELECT 7)"] {
        for columns in [
            "b.id AS b, t.name AS t",
            "a.name AS a, b.id AS b, c.created AS c, m.id AS m, t.id AS t",
        ] {
            check(
                &format!(
                    "SELECT * FROM GRAPH_TABLE (social
                     MATCH (a:person WHERE {bound})-[:knows]->(b:person)<-[:has_creator]-(c:message)
                           -[:reply_of]->(m:message WHERE m.is_post)-[:has_tag]->(t:tag)
                     COLUMNS ({columns}))"
                ),
                &format!(
                    "SELECT {columns} FROM person a JOIN knows k ON k.src = a.id
                     JOIN person b ON b.id = k.dst JOIN has_creator hc ON hc.dst = b.id
                     JOIN message c ON c.id = hc.src JOIN reply_of r ON r.src = c.id
                     JOIN message m ON m.id = r.dst JOIN has_tag ht ON ht.src = m.id
                     JOIN tag t ON t.id = ht.dst WHERE {bound} AND m.is_post"
                ),
                true,
            )
            .await;
        }
    }
}

/// The friends and friends of friends of people, as `ANY SHORTEST` finds
/// them: each pair once.
const FRIENDS: &str = "(SELECT src, dst FROM knows
    UNION SELECT x.src, y.dst FROM knows x JOIN knows y ON y.src = x.dst)";

/// A path pattern after a searched one goes on from the path's end.
#[tokio::test(flavor = "multi_thread")]
async fn a_path_after_any_shortest() {
    for (bound, any) in [
        ("a.id = 7", true),
        ("a.id IN (SELECT 7)", true),
        (
            "a.id IN (SELECT * FROM (VALUES (7), (NULL), (7), (3)) v(x))",
            true,
        ),
        ("a.id IN (SELECT 7 WHERE false)", false),
        // Every person, read for a property.
        ("a.name <> 'person 3'", true),
    ] {
        for (path, edges) in [
            ("(b)<-[:has_creator]-(m:message)-[:has_tag]->(t:tag)", ""),
            // Two paths, of which one goes on from the other's end.
            (
                "(m:message)-[:has_creator]->(b), (m)-[:has_tag]->(t:tag)",
                "",
            ),
            // An edge the query reads, which is joined.
            (
                "(b)<-[c:has_creator]-(m:message)-[:has_tag]->(t:tag)",
                ", c.src AS c",
            ),
        ] {
            let columns = format!("b.id AS b, b.name AS name, m.created AS at, t.name AS t{edges}");
            check(
                &format!(
                    "SELECT * FROM GRAPH_TABLE (social
                     MATCH ANY SHORTEST (a:person WHERE {bound})-[:knows]->{{1,2}}(b:person), {path}
                     COLUMNS ({columns}))"
                ),
                &format!(
                    "SELECT {columns} FROM person a JOIN {FRIENDS} f ON f.src = a.id
                     JOIN person b ON b.id = f.dst JOIN has_creator c ON c.dst = b.id
                     JOIN message m ON m.id = c.src JOIN has_tag ht ON ht.src = m.id
                     JOIN tag t ON t.id = ht.dst WHERE {bound}"
                ),
                any,
            )
            .await;
        }
    }
}

/// A search between messages, and a path from each of its ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_path_from_each_end_of_a_search() {
    for bound in [
        "true",
        "m.id IN (SELECT i FROM generate_series(3, 20) s(i))",
    ] {
        check(
            &format!(
                "SELECT * FROM GRAPH_TABLE (social
                 MATCH ANY SHORTEST (m:message)-[:reply_of]->*(root:message),
                       (root)-[:has_creator]->(p:person), (m)-[:has_tag]->(t:tag)
                 WHERE {bound} AND root.is_post
                 COLUMNS (m.created AS at, p.id AS p, t.name AS t))"
            ),
            // A thread's four messages follow one another.
            &format!(
                "SELECT m.created, p.id, t.name FROM message m
                 JOIN message root ON root.id = m.id - (m.id - 1) % 4
                 JOIN has_creator c ON c.src = root.id JOIN person p ON p.id = c.dst
                 JOIN has_tag ht ON ht.src = m.id JOIN tag t ON t.id = ht.dst WHERE {bound}"
            ),
            true,
        )
        .await;
    }
}

/// Conditions that a correlated subquery, or two nodes, are read by, over
/// nodes that are not joined to their tables.
#[tokio::test(flavor = "multi_thread")]
async fn conditions_on_nodes_known_by_their_keys() {
    let joins = "FROM knows x JOIN knows y ON y.src = x.dst JOIN person c ON c.id = y.dst";
    for (condition, joined) in [
        ("a.id < c.id", "x.src < y.dst"),
        (
            "a.id + b.id > 9 AND b.id <> c.id",
            "x.src + x.dst > 9 AND x.dst <> y.dst",
        ),
        ("b.id NOT IN (SELECT 3)", "x.dst NOT IN (SELECT 3)"),
        (
            "NOT EXISTS (SELECT 1 FROM tag WHERE tag.id = b.id)",
            "NOT EXISTS (SELECT 1 FROM tag WHERE tag.id = x.dst)",
        ),
    ] {
        check(
            &format!(
                "SELECT g.* FROM GRAPH_TABLE (social
                 MATCH (a:person WHERE a.id IN (SELECT i FROM generate_series(5, 9) s(i)))
                       -[:knows]->(b:person)-[:knows]->(c:person)
                 WHERE {condition}
                 COLUMNS (a.id AS a, b.id AS b, c.name AS c)) g
                 WHERE (SELECT count(*) FROM tag) > 0"
            ),
            &format!(
                "SELECT x.src, x.dst, c.name {joins} WHERE x.src BETWEEN 5 AND 9 AND {joined}"
            ),
            true,
        )
        .await;
    }
}
