//! Keys of several columns (URSA-143): `KEY (a, b)` and `SOURCE KEY (x, y)
//! REFERENCES t (a, b)`.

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

/// Accounts are keyed by (bank, number); a transfer names both ends so.
const ACCOUNTS: &str = "
CREATE TABLE account AS SELECT * FROM (VALUES
  ('north', 1, 'ann'), ('north', 2, 'bob'), ('south', 1, 'cy'), ('south', 2, 'dee'), ('south', 3, 'eve')
) t (bank, number, owner);
CREATE TABLE transfer AS SELECT * FROM (VALUES
  ('north', 1, 'north', 2, 10), ('north', 2, 'south', 1, 20), ('south', 1, 'south', 2, 30),
  ('south', 2, 'north', 1, 40), ('north', 1, 'south', 1, 50)
) t (from_bank, from_number, to_bank, to_number, amount);
CREATE PROPERTY GRAPH bank
  VERTEX TABLES (account KEY (bank, number))
  EDGE TABLES (transfer
    SOURCE KEY (from_bank, from_number) REFERENCES account (bank, number)
    DESTINATION KEY (to_bank, to_number) REFERENCES account (bank, number));
";

async fn bank() -> SessionContext {
    let ctx = ursa_engine::new_session();
    ok(&ctx, ACCOUNTS).await;
    ctx
}

#[tokio::test]
async fn a_pattern_over_keys_of_several_columns() {
    let ctx = bank().await;
    let sql = "SELECT * FROM GRAPH_TABLE (bank MATCH (a:account)-[t:transfer]->(b:account) \
               COLUMNS (a.owner AS payer, b.owner AS payee, t.amount)) ORDER BY amount";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "ann|bob|10",
            "bob|cy|20",
            "cy|dee|30",
            "dee|ann|40",
            "ann|cy|50"
        ]
    );
    // Two edges: north 1 pays south 1 directly and through north 2.
    let sql = "SELECT * FROM GRAPH_TABLE (bank MATCH (a)-[t]->(b)-[u]->(c) \
               WHERE a.bank = 'north' AND a.number = 1 \
               COLUMNS (b.owner AS via, c.owner AS payee)) ORDER BY 1, 2";
    assert_eq!(rows(&ctx, sql).await, ["bob|cy", "cy|dee"]);
    // The derived column is not a property.
    let sql =
        "SELECT * FROM GRAPH_TABLE (bank MATCH (a:account) WHERE a.owner = 'eve' COLUMNS (a.*))";
    assert_eq!(rows(&ctx, sql).await, ["south|3|eve"]);
}

#[tokio::test]
async fn an_algorithm_s_id_is_the_key_as_a_struct() {
    let ctx = bank().await;
    let sql = "SELECT id, degree FROM degree(bank) ORDER BY id['bank'], id['number']";
    let degrees = [
        "{bank: north, number: 1}|2",
        "{bank: north, number: 2}|1",
        "{bank: south, number: 1}|1",
        "{bank: south, number: 2}|1",
        "{bank: south, number: 3}|0",
    ];
    assert_eq!(rows(&ctx, sql).await, degrees);
    // Whatever type string ids are given as inside (URSA-78).
    for output in ["view", "dictionary"] {
        ok(&ctx, &format!("SET ursa.id_output = '{output}'")).await;
        assert_eq!(rows(&ctx, sql).await, degrees, "{output}");
    }
    ok(&ctx, "RESET ursa.id_output").await;
    // Its fields join back to the vertex table, and so does the struct.
    let sql = "SELECT a.owner, c.connected_components FROM connected_components(bank) c \
               JOIN account a ON a.bank = c.id['bank'] AND a.number = c.id['number'] ORDER BY 1";
    assert_eq!(
        rows(&ctx, sql).await,
        ["ann|0", "bob|0", "cy|0", "dee|0", "eve|4"]
    );
    let sql = "SELECT n.owner, d.degree FROM bank.nodes n JOIN degree(bank, direction => 'in') d \
               USING (id) ORDER BY 1";
    assert_eq!(
        rows(&ctx, sql).await,
        ["ann|1", "bob|1", "cy|2", "dee|1", "eve|0"]
    );
    // Several algorithms at once, and node values read from the nodes table
    // or given by a query whose ids are structs.
    let sql = "SELECT id['number'], degree, round(pagerank, 2) FROM \
               algorithms(bank, degree(), pagerank()) WHERE id['bank'] = 'north' ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["1|2|0.27", "2|1|0.15"]);
    let by_attribute = "SELECT id['bank'], id['number'], neighbors_agg FROM \
                        neighbors_agg(bank, attribute => number, agg => 'sum') ORDER BY 1, 2";
    let by_values = "SELECT id['bank'], id['number'], neighbors_agg FROM neighbors_agg(bank, \
                     values => (SELECT {bank: bank, number: number}, number FROM account), \
                     agg => 'sum') ORDER BY 1, 2";
    let sums = [
        "north|1|3.0",
        "north|2|1.0",
        "south|1|2.0",
        "south|2|1.0",
        "south|3|0.0",
    ];
    assert_eq!(rows(&ctx, by_attribute).await, sums);
    assert_eq!(rows(&ctx, by_values).await, sums);
    // Once per value of a partition.
    let sql = "SELECT from_bank, id['number'], degree FROM \
               degree(bank, partition => from_bank) WHERE degree > 1";
    assert_eq!(rows(&ctx, sql).await, ["north|1|2"]);
}

#[tokio::test]
async fn the_graph_s_tables_and_its_description() {
    let ctx = bank().await;
    assert_eq!(
        rows(&ctx, "SELECT * FROM bank.nodes ORDER BY owner LIMIT 1").await,
        ["{bank: north, number: 1}|north|1|ann"]
    );
    assert_eq!(
        rows(&ctx, "SELECT * FROM bank.edges ORDER BY amount LIMIT 1").await,
        ["north|1|north|2|10"]
    );
    assert_eq!(
        rows(&ctx, "SHOW GRAPHS").await,
        ["bank|transfer|from_bank, from_number|to_bank, to_number|account|bank, number|ok|"]
    );
    let described: Vec<String> = rows(&ctx, "DESCRIBE GRAPH bank")
        .await
        .into_iter()
        .filter(|row| !row.contains("||"))
        .collect();
    assert_eq!(
        described,
        [
            "nodes|id|Struct(\"bank\": Utf8, \"number\": Int64)|node id|account.bank, account.number",
            "edges|from_bank|Utf8|source|transfer.from_bank",
            "edges|from_number|Int64|source|transfer.from_number",
            "edges|to_bank|Utf8|destination|transfer.to_bank",
            "edges|to_number|Int64|destination|transfer.to_number",
        ]
    );
    let sql = "SELECT table_name, edge_count, unique_source_count, isolated_sources, \
               isolated_destinations, max_out_degree FROM (SUMMARIZE PROPERTY GRAPH bank) \
               WHERE NOT is_vertex_table";
    assert_eq!(rows(&ctx, sql).await, ["transfer|5|4|1|1|2"]);
}

#[tokio::test]
async fn element_ids_and_paths() {
    let ctx = bank().await;
    let sql = "SELECT * FROM GRAPH_TABLE (bank MATCH (a)-[t]->(b) WHERE t.amount = 20 \
               COLUMNS (element_id(a), element_id(b) AS b, element_id(t) AS t))";
    assert_eq!(
        rows(&ctx, sql).await,
        ["{bank: north, number: 2}|{bank: south, number: 1}|1"]
    );
    assert!(ok(&ctx, sql).await.contains("| element_id(a) "));
    // Compared, they are compared as keys.
    let sql = "SELECT count(*) FROM GRAPH_TABLE (bank MATCH (a)-[t]->(b)-[u]->(c) \
               WHERE element_id(a) <> element_id(c) AND NOT same(a, c) COLUMNS (a.owner))";
    assert_eq!(rows(&ctx, sql).await, ["6"]);
    // A path of single edges, a searched path and a quantified edge.
    let sql =
        "SELECT * FROM GRAPH_TABLE (bank MATCH p = (a WHERE a.owner = 'ann')-[t]->(b)-[u]->(c \
               WHERE c.owner = 'dee') COLUMNS (vertices(p), path_length(p) AS n))";
    let path = "[{bank: north, number: 1}, {bank: south, number: 1}, {bank: south, number: 2}]|2";
    assert_eq!(rows(&ctx, sql).await, [path]);
    let sql = "SELECT * FROM GRAPH_TABLE (bank MATCH p = ANY SHORTEST (a WHERE a.owner = 'ann')\
               -[t]->+(b WHERE b.owner = 'dee') COLUMNS (vertices(p) AS v, path_length(p) AS n))";
    assert_eq!(rows(&ctx, sql).await, [path]);
    let sql = "SELECT * FROM GRAPH_TABLE (bank MATCH (a WHERE a.owner = 'ann')-[t]->{1,3}(b) \
               COLUMNS (b.owner)) ORDER BY 1";
    assert_eq!(
        rows(&ctx, sql).await,
        ["ann", "bob", "cy", "cy", "dee", "dee"]
    );
}

#[tokio::test]
async fn how_keys_may_be_written() {
    let ctx = bank().await;
    let count = "SELECT count(*) FROM GRAPH_TABLE (g MATCH (a)-[t]->(b) WHERE a.owner = 'ann' \
                 AND b.owner = 'cy' COLUMNS (t.amount))";
    // REFERENCES pairs the columns as listed; without a list, in the key's
    // order; and a vertex key left out is the one the edges name.
    for edges in [
        "SOURCE KEY (from_number, from_bank) REFERENCES account (number, bank) \
         DESTINATION KEY (to_bank, to_number) REFERENCES account (bank, number)",
        "SOURCE KEY (from_bank, from_number) REFERENCES account \
         DESTINATION KEY (to_bank, to_number) REFERENCES account",
    ] {
        ok(
            &ctx,
            &format!(
                "CREATE OR REPLACE PROPERTY GRAPH g VERTEX TABLES (account KEY (bank, number)) \
                 EDGE TABLES (transfer KEY (from_bank, from_number, amount) {edges})"
            ),
        )
        .await;
        assert_eq!(rows(&ctx, count).await, ["1"], "{edges}");
    }
    ok(
        &ctx,
        "CREATE OR REPLACE PROPERTY GRAPH g VERTEX TABLES (account) EDGE TABLES (transfer \
         SOURCE KEY (from_bank, from_number) REFERENCES account (bank, number) \
         DESTINATION KEY (to_bank, to_number) REFERENCES account (bank, number))",
    )
    .await;
    assert_eq!(rows(&ctx, count).await, ["1"]);
    assert!(ok(&ctx, "SHOW GRAPHS")
        .await
        .contains("| account      | bank, number |"));
    // Without vertex tables the nodes are the edges' ends.
    ok(
        &ctx,
        "CREATE OR REPLACE PROPERTY GRAPH g EDGE TABLES (transfer \
         SOURCE KEY (from_bank, from_number) DESTINATION KEY (to_bank, to_number))",
    )
    .await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, degree FROM degree(g) ORDER BY degree DESC, id['from_number'] LIMIT 1"
        )
        .await,
        ["{from_bank: north, from_number: 1}|2"]
    );
    assert_eq!(rows(&ctx, "SELECT count(*) FROM g.nodes").await, ["4"]);
    // A key of several columns beside a key of one.
    ok(
        &ctx,
        "CREATE TABLE bank AS SELECT * FROM (VALUES ('north', 'N'), ('south', 'S')) t (name, code);
         CREATE TABLE held AS SELECT bank, number, bank AS at FROM account;
         CREATE OR REPLACE PROPERTY GRAPH g VERTEX TABLES (account KEY (bank, number), bank KEY (name))
           EDGE TABLES (held SOURCE KEY (bank, number) REFERENCES account (bank, number)
                             DESTINATION KEY (at) REFERENCES bank (name))",
    )
    .await;
    let sql = "SELECT * FROM GRAPH_TABLE (g MATCH (a:account)-[h:held]->(b:bank) \
               WHERE b.code = 'N' COLUMNS (a.owner)) ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["ann", "bob"]);
}

#[tokio::test]
async fn what_a_definition_refuses() {
    let ctx = bank().await;
    let graph = |vertices: &str, edges: &str| {
        format!("CREATE PROPERTY GRAPH g VERTEX TABLES ({vertices}) EDGE TABLES (transfer {edges})")
    };
    let both = "SOURCE KEY (from_bank, from_number) REFERENCES account (bank, number) \
                DESTINATION KEY (to_bank, to_number) REFERENCES account (bank, number)";
    for (sql, why) in [
        (
            graph("account KEY (bank, number)", "SOURCE KEY (from_bank) REFERENCES account DESTINATION KEY (to_bank, to_number) REFERENCES account"),
            "SOURCE KEY (from_bank) of edge table 'transfer' has 1 column, but the key of vertex table 'account' has 2 (bank, number)",
        ),
        (
            graph("account KEY (bank, owner)", both),
            "REFERENCES account (bank, number), but the vertex table is account KEY (bank, owner)",
        ),
        (
            graph("account KEY (bank, bank)", both),
            "names the column 'bank' twice",
        ),
        (
            graph("account KEY (bank, nmuber)", "SOURCE KEY (from_bank, from_number) REFERENCES account DESTINATION KEY (to_bank, to_number) REFERENCES account"),
            "has no column 'nmuber'",
        ),
        (
            graph("account KEY (bank, number)", "SOURCE KEY (from_number, from_bank) REFERENCES account DESTINATION KEY (to_bank, to_number) REFERENCES account"),
            "the column 'from_number' of SOURCE KEY of edge table 'transfer' is Int64, but the key column 'bank' of vertex table 'account' it refers to is Utf8",
        ),
    ] {
        let e = err(&ctx, &sql).await;
        assert!(e.contains(why), "{sql}\n{e}");
    }
    ok(
        &ctx,
        "CREATE TABLE priced AS SELECT bank, number, 1.5 AS price FROM account",
    )
    .await;
    let e = err(
        &ctx,
        "CREATE PROPERTY GRAPH g VERTEX TABLES (priced KEY (bank, price))",
    )
    .await;
    assert!(
        e.contains("a key column must be an integer or a string"),
        "{e}"
    );
}

#[tokio::test]
async fn node_ids_are_given_as_structs() {
    let ctx = bank().await;
    // One id, a list of ids and a query of ids.
    let sql = "SELECT id['bank'], id['number'], distance FROM \
               hop(bank, seeds => [{bank: 'north', number: 1}], steps => 1) ORDER BY 3, 1, 2";
    assert_eq!(rows(&ctx, sql).await, ["north|2|1", "south|1|1"]);
    let sql = "SELECT seed, id['number'], distance FROM hop(bank, seeds => \
               (SELECT {bank: bank, number: number} FROM account WHERE owner = 'dee'), \
               steps => 1, per_seed => true)";
    assert_eq!(rows(&ctx, sql).await, ["{bank: south, number: 2}|1|1"]);
    let sql = "SELECT * FROM shortest_path(bank, source => {bank: 'north', number: 1}, \
               target => {bank: 'south', number: 2}) ORDER BY step";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "{bank: north, number: 1}|{bank: south, number: 1}|0|1.0",
            "{bank: south, number: 1}|{bank: south, number: 2}|1|2.0",
        ]
    );
    // An id column without a role, and a NULL one.
    let sql = "SELECT id['number'], predecessor FROM \
               distances(bank, source => {bank: 'north', number: 1}) WHERE hops < 2 ORDER BY hops, 1";
    assert_eq!(
        rows(&ctx, sql).await,
        [
            "1|",
            "1|{bank: north, number: 1}",
            "2|{bank: north, number: 1}"
        ]
    );
    // In the key's order when the fields are not named as the key's are.
    let sql = "SELECT count(*) FROM hop(bank, seeds => [struct('north', 1)], steps => 1)";
    assert_eq!(rows(&ctx, sql).await, ["2"]);
    // An id read from the row before.
    let sql = "SELECT d.id['number'], h.n FROM degree(bank) d, LATERAL (SELECT count(*) AS n \
               FROM hop(bank, seeds => [d.id], steps => 1)) h WHERE d.id['bank'] = 'north' ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["1|2", "2|1"]);
    // Nodes and edges left out.
    let sql =
        "SELECT id['number'], degree FROM degree(bank, exclude => [{bank: 'south', number: 1}], \
               direction => 'both') WHERE id['bank'] = 'north' ORDER BY 1";
    assert_eq!(rows(&ctx, sql).await, ["1|2", "2|1"]);
    let sql = "SELECT sum(degree) FROM degree(bank, exclude_edges => (SELECT \
               {bank: from_bank, number: from_number}, {bank: to_bank, number: to_number} \
               FROM transfer WHERE amount > 20))";
    assert_eq!(rows(&ctx, sql).await, ["2"]);
    // An id that is not a struct of the key says what one is.
    for sql in [
        "SELECT * FROM hop(bank, seeds => [1])",
        "SELECT * FROM hop(bank, seeds => ['[\"north\",1]'])",
        "SELECT * FROM hop(bank, seeds => (SELECT number FROM account))",
        "SELECT * FROM hop(bank, seeds => [{bank: 'north'}])",
    ] {
        let e = err(&ctx, sql).await;
        assert!(
            e.contains(
                "hop(seeds =>): a node id of graph 'bank' is a key of 2 columns (bank, number); \
                 give each as a struct, as {bank: …, number: …}; got "
            ),
            "{sql}\n{e}"
        );
    }
    // A literal id that is no node of the graph.
    let sql = "SELECT * FROM hop(bank, seeds => [{bank: 'west', number: 1}])";
    assert_eq!(
        err(&ctx, sql).await,
        "hop(seeds =>): ('west', 1) is not a node of graph 'bank'"
    );
}

#[tokio::test]
async fn a_table_under_the_graph_is_replaced_or_kept() {
    let ctx = bank().await;
    // The new table fits: the graph reads it.
    ok(
        &ctx,
        "CREATE OR REPLACE TABLE account AS SELECT * FROM (VALUES ('north', 1, 'zed'), \
         ('north', 2, 'bob')) t (bank, number, owner)",
    )
    .await;
    let sql = "SELECT * FROM GRAPH_TABLE (bank MATCH (a)-[t]->(b) COLUMNS (a.owner, b.owner))";
    assert_eq!(rows(&ctx, sql).await, ["zed|bob"]);
    // One without a key column does not.
    let e = err(
        &ctx,
        "CREATE OR REPLACE TABLE account AS SELECT 'north' AS bank, 'x' AS owner",
    )
    .await;
    assert!(e.contains("graph 'bank' uses it"), "{e}");
    assert!(e.contains("number"), "{e}");
    let e = err(&ctx, "DROP TABLE account").await;
    assert!(e.contains("bank"), "{e}");
}

#[tokio::test]
async fn a_row_without_a_whole_key_is_no_node() {
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        "CREATE TABLE e AS SELECT * FROM (VALUES ('a', 1, 'a', 2), ('a', 2, NULL, 3), \
         ('a', 2, 'a', NULL)) t (s1, s2, d1, d2);
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (s1, s2) DESTINATION KEY (d1, d2))",
    )
    .await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, degree FROM degree(g, direction => 'both') ORDER BY 1"
        )
        .await,
        ["{s1: a, s2: 1}|1", "{s1: a, s2: 2}|1"]
    );
    // Text that needs escaping, and a number that is not the text of one.
    ok(
        &ctx,
        r#"CREATE TABLE v AS SELECT * FROM (VALUES ('a,"b"]', '1'), ('a', '"b"],1'), ('x', '1')) t (p, q);
           CREATE TABLE w AS SELECT * FROM (VALUES ('a,"b"]', '1', 'x', '1'), ('a', '"b"],1', 'x', '1')) t (p, q, r, s);
           CREATE PROPERTY GRAPH h VERTEX TABLES (v KEY (p, q))
             EDGE TABLES (w SOURCE KEY (p, q) REFERENCES v DESTINATION KEY (r, s) REFERENCES v)"#,
    )
    .await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT id['p'], id['q'], degree FROM degree(h, direction => 'both') ORDER BY 1, 2"
        )
        .await,
        ["a|\"b\"],1|1", "a,\"b\"]|1|1", "x|1|2"]
    );
}
