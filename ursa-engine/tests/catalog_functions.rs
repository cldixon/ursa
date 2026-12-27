//! The M2 surface (#236): every catalog function, `weight =>`, `algorithms()`,
//! statistics, subgraphs and `ursa_functions()`. Values against the
//! reference fixture are in `parity.rs`; this file checks shapes, sharing,
//! the index cache and the messages.

use std::path::{Path, PathBuf};

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::error::Result;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{index_builds, registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

fn data(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../datasets")
        .join(file)
}

/// Define `graph` over the table or view `table`, with endpoints `src` and
/// `dst`.
fn put_graph(ctx: &SessionContext, graph: &str, table: &str) {
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: None,
    });
}

/// Define `graph` over a view `view` of the CSV at `path`.
async fn define(ctx: &SessionContext, graph: &str, view: &str, path: &Path) {
    ctx.sql(&format!(
        "CREATE OR REPLACE VIEW {view} AS SELECT * FROM '{}'",
        path.display()
    ))
    .await
    .unwrap();
    put_graph(ctx, graph, view);
}

async fn session() -> SessionContext {
    let ctx = new_session();
    define(&ctx, "karate", "ties", &data("karate_edges.csv")).await;
    define(&ctx, "lesmis", "scenes", &data("lesmis_edges.csv")).await;
    ctx
}

async fn table(ctx: &SessionContext, sql: &str) -> Result<String> {
    let batches = ctx.sql(sql).await?.collect().await?;
    Ok(pretty_format_batches(&batches)?.to_string())
}

async fn csv(ctx: &SessionContext, sql: &str) -> String {
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut out = Vec::new();
    {
        let mut writer = datafusion::arrow::csv::Writer::new(&mut out);
        for b in &batches {
            writer.write(b).unwrap();
        }
    }
    String::from_utf8(out).unwrap()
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

/// Getting Started, "Combine algorithms and attributes", as written: one
/// `algorithms()` call joined to the node table with `USING (id)`.
#[tokio::test]
async fn combine_algorithms_and_attributes_with_algorithms() {
    let ctx = session().await;
    ctx.sql(&format!(
        "CREATE VIEW members AS SELECT * FROM '{}'",
        data("karate_nodes.csv").display()
    ))
    .await
    .unwrap();
    let out = table(
        &ctx,
        "SELECT id, club, degree, triangles, community \
         FROM members \
         JOIN algorithms(karate, \
                         degree(direction => 'both'), \
                         triangles => triangle_count(), \
                         community => louvain(seed => 1)) USING (id) \
         ORDER BY degree DESC \
         LIMIT 5",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+----+---------+--------+-----------+-----------+
| id | club    | degree | triangles | community |
+----+---------+--------+-----------+-----------+
| 33 | Officer | 17     | 15        | 2         |
| 0  | Mr. Hi  | 16     | 18        | 0         |
| 32 | Officer | 12     | 13        | 2         |
| 2  | Mr. Hi  | 10     | 11        | 0         |
| 1  | Mr. Hi  | 9      | 12        | 0         |
+----+---------+--------+-----------+-----------+"
    );
    assert_eq!(index_builds(&ctx), 1);
}

/// `algorithms()` gives exactly what the single functions give.
#[tokio::test]
async fn algorithms_equals_the_single_functions() {
    let ctx = session().await;
    let combined = csv(
        &ctx,
        "SELECT * FROM algorithms(lesmis, \
             pagerank(direction => 'both', weight => weight), \
             cc => clustering_coefficient(), \
             triangle_count(), \
             betweenness(weight => weight), \
             louvain(seed => 2)) \
         ORDER BY id",
    )
    .await;
    let separate = csv(
        &ctx,
        "SELECT p.id, pagerank, clustering_coefficient AS cc, triangle_count, \
                betweenness, louvain \
         FROM pagerank(lesmis, direction => 'both', weight => weight) AS p \
         JOIN clustering_coefficient(lesmis) AS c ON c.id = p.id \
         JOIN triangle_count(lesmis) AS t ON t.id = p.id \
         JOIN betweenness(lesmis, weight => weight) AS b ON b.id = p.id \
         JOIN louvain(lesmis, seed => 2) AS v ON v.id = p.id \
         ORDER BY p.id",
    )
    .await;
    assert!(combined.starts_with("id,pagerank,cc,triangle_count,betweenness,louvain\n"));
    assert_eq!(combined, separate);
    assert_eq!(combined.lines().count(), 78);
    // Weighted and unweighted calls, in one query or several, share the index.
    assert_eq!(index_builds(&ctx), 1);
}

#[tokio::test]
async fn algorithms_names_its_columns() {
    let ctx = session().await;
    let schema = table(
        &ctx,
        "DESCRIBE SELECT * FROM algorithms(karate, degree(), in_degree => degree(direction => \
         'in'), closeness(), c => closeness(direction => 'both'))",
    )
    .await
    .unwrap();
    let names: Vec<&str> = schema
        .lines()
        .skip(3)
        .filter_map(|l| l.split('|').nth(1).map(str::trim))
        .filter(|n| !n.is_empty())
        .collect();
    assert_eq!(names, ["id", "degree", "in_degree", "closeness", "c"]);
    assert!(
        schema
            .lines()
            .any(|l| l.contains("| closeness ") && l.contains("| Float64 ")),
        "{schema}"
    );
    // The columns are qualified by the function's name, as a table's are.
    table(
        &ctx,
        "SELECT algorithms.id, algorithms.degree FROM algorithms(karate, degree())",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn algorithms_errors() {
    let ctx = session().await;
    for (sql, expected) in [
        (
            "SELECT * FROM algorithms(karate, degree(), degree(direction => 'in'))",
            "algorithms(): two columns are named 'degree'; give each call its own name, as in \
             in_degree => degree(direction => 'in'), out_degree => degree()",
        ),
        (
            "SELECT * FROM algorithms(karate, closeness(), closeness(direction => 'in'))",
            "algorithms(): two columns are named 'closeness'; give each call its own name, as \
             in in_degree => degree(direction => 'in'), out_degree => degree()",
        ),
        (
            "SELECT * FROM algorithms(karate, id => degree())",
            "algorithms(): no column can be named 'id', which holds the node ids; give degree() \
             another name with name => degree(...)",
        ),
        (
            "SELECT * FROM algorithms(karate, density())",
            "algorithms(): density() is a statistic, with one row for the whole graph, not one \
             per node; call it on its own: SELECT * FROM density(<graph>)",
        ),
        (
            "SELECT * FROM algorithms(karate, pagerenk())",
            "algorithms(): there is no graph function 'pagerenk'; did you mean 'pagerank'?",
        ),
        (
            "SELECT * FROM algorithms(karate, upper('x'))",
            "algorithms(): there is no graph function 'upper'. The graph functions are: degree, \
             pagerank, connected_components, triangle_count, clustering_coefficient, \
             betweenness, closeness, harmonic, label_propagation, louvain, leiden, articulation_points, \
             core_number, strength, eigenvector, katz, fiedler, robustness, hits, avg_neighbor_degree, \
             eccentricity, node_reciprocity, directed_triangles, trophic_level, reaching_centrality, constraint, effective_size, \
             local_efficiency, coloring, independent_set, fastrp, layout_fa2, layout_fr",
        ),
        (
            "SELECT * FROM algorithms(karate, pagerank(0.9))",
            "algorithms(): pagerank() takes its parameters by name, as name => value; got 0.9. \
             Write pagerank(damping => 0.85, max_iter => 100, tol => 1e-6, weight => NULL, \
             direction => 'out')",
        ),
        (
            "SELECT * FROM algorithms(karate, degree(karate))",
            "algorithms(): degree() takes its parameters by name, as name => value; got karate. \
             The graph is algorithms()'s first argument only: write degree(direction => 'out', normalized => false)",
        ),
        (
            "SELECT * FROM algorithms(karate, pagerank(dampng => 0.9))",
            "algorithms(): pagerank() has no parameter 'dampng'; did you mean 'damping'? Its \
             parameters are: damping, max_iter, tol, weight, direction",
        ),
        (
            "SELECT * FROM algorithms(karate, pagerank(direction => 'up'))",
            "algorithms(): pagerank(direction => 'up') is not supported; use one of 'out', \
             'in', 'both'",
        ),
        (
            "SELECT * FROM algorithms(karate, connected_components(direction => 'both'))",
            "algorithms(): connected_components() has no parameter 'direction'; use mode => \
             'weak' or 'strong' ('weak' ignores edge direction, 'strong' needs a path each way)",
        ),
        (
            "SELECT * FROM algorithms(karate, degree)",
            "algorithms(): each argument after the graph is a call to a per-node graph \
             function, as degree() or name => louvain(seed => 1); got degree (write degree())",
        ),
        (
            "SELECT * FROM algorithms(karate, damping => 0.9)",
            "algorithms(): each argument after the graph is a call to a per-node graph \
             function, as degree() or name => louvain(seed => 1); got damping => 0.9",
        ),
        (
            "SELECT * FROM algorithms(karate)",
            "algorithms() needs at least one call after the graph: algorithms(<graph>, \
             degree(direction => 'both'), community => louvain(seed => 1), ...)",
        ),
        (
            "SELECT * FROM algorithms(degree())",
            "algorithms() needs a graph as its first argument: algorithms(<graph>, \
             degree(direction => 'both'), community => louvain(seed => 1), ...)",
        ),
        (
            "SELECT * FROM algorithm(karate, degree())",
            "there is no graph function 'algorithm'; did you mean 'algorithms'?",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, expected, "{sql}");
    }
}

/// Statistics: one row, no `id`.
#[tokio::test]
async fn statistics_return_one_row() {
    let ctx = session().await;
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM describe(karate, full => true, direction => 'both')"
        )
        .await
        .unwrap(),
        "\
+---------+---------+---------------------+-------------------+--------------+-----------------+--------------------+
| n_nodes | n_edges | density             | avg_degree        | n_components | n_dropped_edges | result_cache_bytes |
+---------+---------+---------------------+-------------------+--------------+-----------------+--------------------+
| 34      | 78      | 0.13903743315508021 | 4.588235294117647 | 1            | 0               | 0                  |
+---------+---------+---------------------+-------------------+--------------+-----------------+--------------------+"
    );
    // The components are counted unless `full => false` (URSA-37).
    assert_eq!(
        csv(&ctx, "SELECT n_components FROM describe(karate)").await,
        "n_components\n1\n"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT n_components IS NULL AS unset FROM describe(karate, full => false)"
        )
        .await,
        "unset\ntrue\n"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT * FROM diameter(karate, approximate => false, direction => 'both')"
        )
        .await,
        "diameter\n5\n"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT round(avg_path_length, 4) AS apl FROM avg_path_length(karate, direction \
             => 'both')"
        )
        .await,
        "apl\n2.4082\n"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT d.density = s.density AS same FROM density(karate) AS d, \
             describe(karate) AS s"
        )
        .await,
        "same\ntrue\n"
    );
    let schema = table(&ctx, "DESCRIBE SELECT * FROM describe(karate)")
        .await
        .unwrap();
    assert!(
        schema.contains("| n_components       | Int64     | YES         |"),
        "{schema}"
    );
    assert!(
        schema.contains("| n_nodes            | Int64     | NO          |"),
        "{schema}"
    );
    assert!(
        schema.contains("| n_dropped_edges    | Int64     | NO          |"),
        "{schema}"
    );
    for (sql, expected) in [
        (
            "SELECT * FROM diameter(karate, approximate => 1)",
            "diameter(approximate =>) must be a boolean or NULL; got 1",
        ),
        (
            "SELECT * FROM describe(karate, nodes => 'some')",
            "describe(nodes => 'some') is not supported; use one of 'all', 'touched'",
        ),
        (
            "SELECT * FROM density(karate, weight => weight)",
            "density() has no parameter 'weight'. Its parameters are: direction, exclude, \
             exclude_edges, partition",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, expected, "{sql}");
    }
}

/// Getting Started, "Weights".
#[tokio::test]
async fn weights_match_getting_started() {
    let ctx = new_session();
    ctx.sql(&format!(
        "CREATE VIEW lesmis_edges AS SELECT * FROM '{}'",
        data("lesmis_edges.csv").display()
    ))
    .await
    .unwrap();
    put_graph(&ctx, "lesmis", "lesmis_edges");
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM pagerank(lesmis, weight => weight, direction => 'both') \
             ORDER BY pagerank DESC LIMIT 5"
        )
        .await
        .unwrap(),
        "\
+----------+----------------------+
| id       | pagerank             |
+----------+----------------------+
| Valjean  | 0.0995583148561022   |
| Marius   | 0.05166805427412376  |
| Myriel   | 0.03923177918504168  |
| Cosette  | 0.03690961981216875  |
| Enjolras | 0.036616581510694794 |
+----------+----------------------+"
    );
    // A weight expression, evaluated per edge (`log` is base 10).
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM louvain(lesmis, weight => log(1 + weight), seed => 7) \
             ORDER BY id LIMIT 5"
        )
        .await
        .unwrap(),
        "\
+------------+---------+
| id         | louvain |
+------------+---------+
| Anzelma    | 3       |
| Babet      | 3       |
| Bahorel    | 5       |
| Bamatabois | 1       |
| BaronessT  | 4       |
+------------+---------+"
    );
    // Two weightings and none: one index.
    table(&ctx, "SELECT * FROM degree(lesmis)").await.unwrap();
    assert_eq!(index_builds(&ctx), 1);
}

#[tokio::test]
async fn weights_change_results_and_are_cached_on_the_index() {
    let ctx = session().await;
    let unweighted = csv(&ctx, "SELECT * FROM closeness(lesmis) ORDER BY id").await;
    let weighted = csv(
        &ctx,
        "SELECT * FROM closeness(lesmis, weight => weight) ORDER BY id",
    )
    .await;
    assert_ne!(unweighted, weighted);
    // NULL is unweighted; a constant weight is a scaled hop count.
    assert_eq!(
        csv(
            &ctx,
            "SELECT * FROM closeness(lesmis, weight => NULL) ORDER BY id"
        )
        .await,
        unweighted
    );
    let again = csv(
        &ctx,
        "SELECT * FROM closeness(lesmis, weight => weight) ORDER BY id",
    )
    .await;
    assert_eq!(again, weighted);
    assert_eq!(index_builds(&ctx), 1);
    // A cached weighted plan reads only the endpoints for the index; the
    // weights come from a second child that reads the weight column.
    let plan = table(
        &ctx,
        "EXPLAIN SELECT * FROM pagerank(lesmis, weight => weight * 2)",
    )
    .await
    .unwrap();
    assert!(
        plan.contains(
            "outputs=[pagerank(damping => 0.85, max_iter => 100, tol => 1e-6, \
             weight => weight * 2, direction => 'out')]"
        ),
        "{plan}"
    );
    assert!(plan.contains("projection=[src, dst]"), "{plan}");
    assert!(plan.contains("projection=[src, dst, weight]"), "{plan}");
    assert!(!plan.contains("RoundRobinBatch"), "{plan}");
}

#[tokio::test]
async fn weight_errors() {
    let ctx = session().await;
    for (sql, expected) in [
        (
            "SELECT * FROM pagerank(lesmis, weight => weight - 5)",
            "weight expression produced a negative value (-4); weights must be non-negative",
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => CASE WHEN weight > 3 THEN weight END)",
            "weight expression produced a null value; weights must be non-null",
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => src)",
            "pagerank(weight => src): weight expression must be numeric; it produced a column of \
             type Utf8 (a string or other non-numeric column cannot be a weight)",
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => wieght)",
            "pagerank(weight => wieght): No field named wieght. Did you mean 'scenes.weight'? \
             Valid fields are scenes.src, scenes.dst, scenes.weight.",
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => weight, weight => weight)",
            "pagerank() was given 'weight' more than once",
        ),
        (
            "SELECT * FROM triangle_count(lesmis, weight => weight)",
            "triangle_count() has no parameter 'weight'. Its parameters are: exclude, exclude_edges, \
             partition",
        ),
        (
            "SELECT * FROM degree(lesmis, weight => weight)",
            "degree() has no parameter 'weight'. Its parameters are: direction, normalized, \
             exclude, exclude_edges, partition",
        ),
        (
            "SELECT * FROM pagerank(karate, weight => weight)",
            "pagerank(weight => weight): No field named weight. Valid fields are ties.src, \
             ties.dst.",
        ),
        (
            "SELECT * FROM pagerank(lesmis, dtype => 'f32')",
            "pagerank() has no parameter 'dtype' in SQL; cast its column instead, for example \
             CAST(pagerank AS REAL)",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, expected, "{sql}");
    }
}

/// Getting Started, "Subgraphs": a graph over a filtered view is its own
/// graph, whose nodes are the endpoints of the kept edges.
#[tokio::test]
async fn subgraphs_match_getting_started() {
    let ctx = new_session();
    ctx.sql(&format!(
        "CREATE VIEW lesmis_edges AS SELECT * FROM '{}'",
        data("lesmis_edges.csv").display()
    ))
    .await
    .unwrap();
    put_graph(&ctx, "lesmis", "lesmis_edges");
    ctx.sql("CREATE VIEW strong_ties AS SELECT * FROM lesmis_edges WHERE weight >= 3")
        .await
        .unwrap();
    put_graph(&ctx, "lesmis_strong", "strong_ties");
    assert_eq!(
        table(
            &ctx,
            "SELECT count(DISTINCT connected_components) AS groups \
             FROM connected_components(lesmis_strong)"
        )
        .await
        .unwrap(),
        "\
+--------+
| groups |
+--------+
| 3      |
+--------+"
    );
    assert_eq!(
        csv(&ctx, "SELECT n_nodes, n_edges FROM describe(lesmis_strong)").await,
        "n_nodes,n_edges\n44,107\n"
    );
    // Weights over a subgraph read the subgraph's rows.
    let weighted = csv(
        &ctx,
        "SELECT count(*) AS n, sum(CASE WHEN pagerank > 0 THEN 1 END) AS positive \
         FROM pagerank(lesmis_strong, weight => weight)",
    )
    .await;
    assert_eq!(weighted, "n,positive\n44,44\n");
    // The parent and the subgraph each have their index; the subgraph's is
    // built once for its weighted and unweighted queries.
    table(&ctx, "SELECT * FROM degree(lesmis)").await.unwrap();
    assert_eq!(index_builds(&ctx), 2);
    let plan = table(
        &ctx,
        "EXPLAIN SELECT * FROM connected_components(lesmis_strong)",
    )
    .await
    .unwrap();
    assert!(!plan.contains("RoundRobinBatch"), "{plan}");
}

/// Getting Started, "Find out what is available": one query lists the whole
/// surface.
#[tokio::test]
async fn ursa_functions_lists_every_function() {
    let ctx = new_session();
    let names = csv(&ctx, "SELECT name, family FROM ursa_functions()").await;
    assert_eq!(
        names,
        "\
name,family
degree,algorithm
pagerank,algorithm
connected_components,algorithm
triangle_count,algorithm
clustering_coefficient,algorithm
betweenness,algorithm
closeness,algorithm
harmonic,algorithm
label_propagation,algorithm
louvain,algorithm
leiden,algorithm
articulation_points,algorithm
bridges,algorithm
biconnected_components,algorithm
edge_betweenness,algorithm
spanning_tree,algorithm
core_number,algorithm
edge_support,algorithm
truss_number,algorithm
local_bridges,algorithm
strength,algorithm
eigenvector,algorithm
katz,algorithm
fiedler,algorithm
robustness,algorithm
hits,algorithm
avg_neighbor_degree,algorithm
eccentricity,algorithm
node_reciprocity,algorithm
directed_triangles,algorithm
trophic_level,algorithm
reaching_centrality,algorithm
constraint,algorithm
effective_size,algorithm
local_efficiency,algorithm
coloring,algorithm
independent_set,algorithm
fastrp,algorithm
layout_fa2,layout
layout_fr,layout
neighbors_agg,aggregation
density,statistic
avg_path_length,statistic
diameter,statistic
transitivity,statistic
assortativity,statistic
algebraic_connectivity,statistic
efficiency,statistic
reciprocity,statistic
trophic_incoherence,statistic
flow_hierarchy,statistic
global_reaching_centrality,statistic
describe,statistic
hop,traversal
shortest_path,traversal
distances,traversal
random_walk,traversal
induced_edges,traversal
max_flow,traversal
max_flow_edges,traversal
min_cut,traversal
node_connectivity,traversal
min_node_cut,traversal
global_min_cut,traversal
personalized_pagerank,traversal
topological_sort,traversal
find_cycle,traversal
longest_path,traversal
node_similarity,traversal
k_shortest_paths,traversal
all_shortest_paths,traversal
bipartite_projection,traversal
bipartite_sets,traversal
max_matching,traversal
modularity,traversal
community_stats,traversal
mixing_matrix,traversal
rich_club,traversal
dyad_census,traversal
triad_census,traversal
betweenness_subset,traversal
edge_betweenness_subset,traversal
group_betweenness,traversal
maximal_cliques,traversal
rewire,traversal
temporal_reach,traversal
earliest_arrival,traversal
cascade,traversal
cascade_size,traversal
sir,traversal
influence_maximization,traversal
voterank,traversal
closeness_top_k,traversal
harmonic_top_k,traversal
brokerage_roles,traversal
algorithms,combinator
erdos_renyi,generator
barabasi_albert,generator
watts_strogatz,generator
rmat,generator
stochastic_block_model,generator
weakly_connected_component,algorithm
strongly_connected_component,algorithm
local_clustering_coefficient,algorithm
"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT name, summary, networkx, array_to_string(directions, ' ') AS directions \
             FROM ursa_functions() WHERE name = 'pagerank'"
        )
        .await,
        "\
name,summary,networkx,directions
pagerank,PageRank (pull-based fixpoint); a dangling node spreads its score to all nodes. Scores sum to 1 over every node and isolated nodes count too: with a vertex table more keys give lower scores.,\
\"nx.pagerank(G, alpha=damping, max_iter=max_iter, tol=tol / n) (in: nx.pagerank(G.reverse()); both: nx.pagerank(U))\",out in both
"
    );
    // The list columns are lists and structs: unnest them in SQL.
    assert_eq!(
        csv(
            &ctx,
            "SELECT p['name'] AS name, p['type'] AS type, p['default'] AS default \
             FROM (SELECT unnest(parameters) AS p FROM ursa_functions() WHERE name = 'pagerank')"
        )
        .await,
        "\
name,type,default
damping,number,0.85
max_iter,integer,100
tol,number,1e-6
weight,expression,NULL
direction,string,'out'
exclude,node ids,NULL
exclude_edges,query,NULL
partition,expression,NULL
"
    );
    // Every catalog function, algorithms() and every traversal take the
    // exclusions, last.
    assert_eq!(
        csv(
            &ctx,
            "SELECT family, count(*) AS functions \
             FROM (SELECT family, unnest(parameters) AS p FROM ursa_functions()) \
             WHERE p['name'] = 'exclude_edges' GROUP BY family ORDER BY family"
        )
        .await,
        "\
family,functions
aggregation,1
algorithm,41
combinator,1
layout,2
statistic,12
traversal,42
"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT name FROM ursa_functions() WHERE array_has(directions, 'in') ORDER BY name"
        )
        .await,
        "name\nall_shortest_paths\navg_neighbor_degree\navg_path_length\nbetweenness\nbetweenness_subset\nbipartite_projection\ncascade\ncascade_size\ncloseness\ncloseness_top_k\ndegree\ndensity\ndescribe\ndiameter\ndistances\nearliest_arrival\neccentricity\nedge_betweenness\nedge_betweenness_subset\nefficiency\neigenvector\nfastrp\nglobal_reaching_centrality\ngroup_betweenness\nharmonic\nharmonic_top_k\nhop\ninfluence_maximization\nk_shortest_paths\nkatz\nlongest_path\nmax_flow\nmax_flow_edges\nmin_cut\nmin_node_cut\nneighbors_agg\nnode_connectivity\nnode_similarity\npagerank\npersonalized_pagerank\nrandom_walk\nreaching_centrality\nshortest_path\nsir\nstrength\ntemporal_reach\ntopological_sort\nvoterank\n"
    );
    // A traversal's node ids are required, but for find_cycle's and node_similarity's; its outputs have the graph's id
    // type.
    assert_eq!(
        csv(
            &ctx,
            "SELECT name, p['name'] AS param, p['type'] AS type, p['default'] AS default \
             FROM (SELECT name, unnest(parameters) AS p FROM ursa_functions() \
                   WHERE family = 'traversal')"
        )
        .await,
        "\
name,param,type,default
hop,seeds,node ids,required
hop,steps,integer,1
hop,direction,string,'out'
hop,per_seed,boolean,true
hop,exclude,node ids,NULL
hop,exclude_edges,query,NULL
shortest_path,source,node id,required
shortest_path,target,node id,required
shortest_path,weight,expression,NULL
shortest_path,direction,string,'out'
shortest_path,exclude,node ids,NULL
shortest_path,exclude_edges,query,NULL
distances,source,node ids,required
distances,weight,expression,NULL
distances,direction,string,'out'
distances,max_distance,number or NULL,NULL
distances,exclude,node ids,NULL
distances,exclude_edges,query,NULL
random_walk,seeds,node ids,required
random_walk,steps,integer,required
random_walk,walks_per_node,integer,1
random_walk,random_seed,integer or NULL,NULL
random_walk,weight,expression,NULL
random_walk,direction,string,'out'
random_walk,return_factor,number,1.0
random_walk,in_out_factor,number,1.0
random_walk,restart,number,0.0
random_walk,exclude,node ids,NULL
random_walk,exclude_edges,query,NULL
induced_edges,nodes,node ids,required
induced_edges,exclude,node ids,NULL
induced_edges,exclude_edges,query,NULL
max_flow,source,node ids,required
max_flow,target,node ids,required
max_flow,capacity,expression,NULL
max_flow,direction,string,'out'
max_flow,max_steps,integer or NULL,NULL
max_flow,exclude,node ids,NULL
max_flow,exclude_edges,query,NULL
max_flow_edges,source,node ids,required
max_flow_edges,target,node ids,required
max_flow_edges,capacity,expression,NULL
max_flow_edges,direction,string,'out'
max_flow_edges,max_steps,integer or NULL,NULL
max_flow_edges,exclude,node ids,NULL
max_flow_edges,exclude_edges,query,NULL
min_cut,source,node ids,required
min_cut,target,node ids,required
min_cut,capacity,expression,NULL
min_cut,direction,string,'out'
min_cut,max_steps,integer or NULL,NULL
min_cut,exclude,node ids,NULL
min_cut,exclude_edges,query,NULL
node_connectivity,source,node ids,required
node_connectivity,target,node ids,required
node_connectivity,direction,string,'out'
node_connectivity,exclude,node ids,NULL
node_connectivity,exclude_edges,query,NULL
min_node_cut,source,node ids,required
min_node_cut,target,node ids,required
min_node_cut,direction,string,'out'
min_node_cut,exclude,node ids,NULL
min_node_cut,exclude_edges,query,NULL
global_min_cut,weight,expression,NULL
global_min_cut,exclude,node ids,NULL
global_min_cut,exclude_edges,query,NULL
personalized_pagerank,seeds,node ids,required
personalized_pagerank,damping,number,0.85
personalized_pagerank,max_iter,integer,100
personalized_pagerank,tol,number,1e-6
personalized_pagerank,weight,expression,NULL
personalized_pagerank,direction,string,'out'
personalized_pagerank,per_seed,boolean,false
personalized_pagerank,exclude,node ids,NULL
personalized_pagerank,exclude_edges,query,NULL
topological_sort,direction,string,'out'
topological_sort,exclude,node ids,NULL
topological_sort,exclude_edges,query,NULL
find_cycle,source,node id,NULL
find_cycle,exclude,node ids,NULL
find_cycle,exclude_edges,query,NULL
longest_path,weight,expression,NULL
longest_path,direction,string,'out'
longest_path,exclude,node ids,NULL
longest_path,exclude_edges,query,NULL
node_similarity,seeds,node ids,NULL
node_similarity,pairs,query,NULL
node_similarity,metric,string,'jaccard'
node_similarity,top_k,integer or NULL,NULL
node_similarity,min_similarity,number or NULL,NULL
node_similarity,degree_cutoff,integer or NULL,NULL
node_similarity,weight,expression,NULL
node_similarity,direction,string,'out'
node_similarity,exclude,node ids,NULL
node_similarity,exclude_edges,query,NULL
k_shortest_paths,source,node id,required
k_shortest_paths,target,node id,required
k_shortest_paths,k,integer,3
k_shortest_paths,weight,expression,NULL
k_shortest_paths,direction,string,'out'
k_shortest_paths,exclude,node ids,NULL
k_shortest_paths,exclude_edges,query,NULL
all_shortest_paths,source,node id,required
all_shortest_paths,target,node id,required
all_shortest_paths,weight,expression,NULL
all_shortest_paths,direction,string,'out'
all_shortest_paths,max_paths,integer,1000
all_shortest_paths,exclude,node ids,NULL
all_shortest_paths,exclude_edges,query,NULL
bipartite_projection,metric,string,'count'
bipartite_projection,min_shared,integer,1
bipartite_projection,degree_cutoff,integer or NULL,NULL
bipartite_projection,direction,string,'out'
bipartite_projection,exclude,node ids,NULL
bipartite_projection,exclude_edges,query,NULL
bipartite_sets,exclude,node ids,NULL
bipartite_sets,exclude_edges,query,NULL
max_matching,exclude,node ids,NULL
max_matching,exclude_edges,query,NULL
modularity,communities,query,required
modularity,weight,expression,NULL
modularity,resolution,number,1.0
modularity,exclude,node ids,NULL
modularity,exclude_edges,query,NULL
community_stats,communities,query,required
community_stats,weight,expression,NULL
community_stats,exclude,node ids,NULL
community_stats,exclude_edges,query,NULL
mixing_matrix,values,query,NULL
mixing_matrix,attribute,expression,NULL
mixing_matrix,direction,string,'out'
mixing_matrix,exclude,node ids,NULL
mixing_matrix,exclude_edges,query,NULL
rich_club,exclude,node ids,NULL
rich_club,exclude_edges,query,NULL
dyad_census,exclude,node ids,NULL
dyad_census,exclude_edges,query,NULL
triad_census,exclude,node ids,NULL
triad_census,exclude_edges,query,NULL
betweenness_subset,source,node ids,required
betweenness_subset,target,node ids,required
betweenness_subset,weight,expression,NULL
betweenness_subset,direction,string,'out'
betweenness_subset,exclude,node ids,NULL
betweenness_subset,exclude_edges,query,NULL
edge_betweenness_subset,source,node ids,required
edge_betweenness_subset,target,node ids,required
edge_betweenness_subset,weight,expression,NULL
edge_betweenness_subset,direction,string,'out'
edge_betweenness_subset,exclude,node ids,NULL
edge_betweenness_subset,exclude_edges,query,NULL
group_betweenness,nodes,node ids,required
group_betweenness,weight,expression,NULL
group_betweenness,direction,string,'out'
group_betweenness,normalized,boolean,false
group_betweenness,exclude,node ids,NULL
group_betweenness,exclude_edges,query,NULL
maximal_cliques,min_size,integer,3
maximal_cliques,max_cliques,integer,1000000
maximal_cliques,exclude,node ids,NULL
maximal_cliques,exclude_edges,query,NULL
rewire,swaps,integer or NULL,NULL
rewire,direction,string,'out'
rewire,keep_reciprocal,boolean,false
rewire,shuffle_reciprocal,boolean,false
rewire,copies,integer or NULL,NULL
rewire,seed,integer or NULL,NULL
rewire,exclude,node ids,NULL
rewire,exclude_edges,query,NULL
temporal_reach,seeds,node ids,required
temporal_reach,time,expression,required
temporal_reach,start,time or NULL,NULL
temporal_reach,end,time or NULL,NULL
temporal_reach,direction,string,'out'
temporal_reach,exclude,node ids,NULL
temporal_reach,exclude_edges,query,NULL
earliest_arrival,source,node id,required
earliest_arrival,target,node id,required
earliest_arrival,time,expression,NULL
earliest_arrival,departs,expression,NULL
earliest_arrival,arrives,expression,NULL
earliest_arrival,min_transfer,number or interval,0
earliest_arrival,start,time or NULL,NULL
earliest_arrival,end,time or NULL,NULL
earliest_arrival,direction,string,'out'
earliest_arrival,exclude,node ids,NULL
earliest_arrival,exclude_edges,query,NULL
cascade,seeds,node ids,required
cascade,probability,number,0.1
cascade,weight,expression,NULL
cascade,direction,string,'out'
cascade,runs,integer,1000
cascade,seed,integer or NULL,NULL
cascade,exclude,node ids,NULL
cascade,exclude_edges,query,NULL
cascade_size,seeds,node ids,required
cascade_size,probability,number,0.1
cascade_size,weight,expression,NULL
cascade_size,direction,string,'out'
cascade_size,runs,integer,1000
cascade_size,seed,integer or NULL,NULL
cascade_size,exclude,node ids,NULL
cascade_size,exclude_edges,query,NULL
sir,seeds,node ids,required
sir,beta,number,required
sir,gamma,number,required
sir,steps,integer,required
sir,direction,string,'out'
sir,runs,integer,1000
sir,seed,integer or NULL,NULL
sir,exclude,node ids,NULL
sir,exclude_edges,query,NULL
influence_maximization,k,integer,10
influence_maximization,probability,number,0.1
influence_maximization,weight,expression,NULL
influence_maximization,direction,string,'out'
influence_maximization,runs,integer,1000
influence_maximization,seed,integer or NULL,NULL
influence_maximization,exclude,node ids,NULL
influence_maximization,exclude_edges,query,NULL
voterank,k,integer or NULL,10
voterank,direction,string,'out'
voterank,exclude,node ids,NULL
voterank,exclude_edges,query,NULL
closeness_top_k,k,integer,10
closeness_top_k,weight,expression,NULL
closeness_top_k,direction,string,'out'
closeness_top_k,wf_improved,boolean,true
closeness_top_k,exclude,node ids,NULL
closeness_top_k,exclude_edges,query,NULL
harmonic_top_k,k,integer,10
harmonic_top_k,weight,expression,NULL
harmonic_top_k,direction,string,'out'
harmonic_top_k,exclude,node ids,NULL
harmonic_top_k,exclude_edges,query,NULL
brokerage_roles,groups,query,required
brokerage_roles,expected,boolean,false
brokerage_roles,exclude,node ids,NULL
brokerage_roles,exclude_edges,query,NULL
"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT name, o['name'] AS output, o['type'] AS type \
             FROM (SELECT name, unnest(outputs) AS o FROM ursa_functions() \
                   WHERE family = 'traversal')"
        )
        .await,
        "\
name,output,type
hop,seed,Int64 or Utf8
hop,id,Int64 or Utf8
hop,distance,Int64
shortest_path,src,Int64 or Utf8
shortest_path,dst,Int64 or Utf8
shortest_path,step,Int64
shortest_path,cost,Float64
distances,id,Int64 or Utf8
distances,distance,Float64
distances,hops,Int64
distances,predecessor,Int64 or Utf8
random_walk,walk_id,Int64
random_walk,step,Int64
random_walk,id,Int64 or Utf8
random_walk,start,Int64 or Utf8
induced_edges,src,Int64 or Utf8
induced_edges,dst,Int64 or Utf8
induced_edges,edge,Int64
max_flow,max_flow,Float64
max_flow_edges,src,Int64 or Utf8
max_flow_edges,dst,Int64 or Utf8
max_flow_edges,edge,Int64
max_flow_edges,capacity,Float64
max_flow_edges,flow,Float64
min_cut,src,Int64 or Utf8
min_cut,dst,Int64 or Utf8
min_cut,edge,Int64
min_cut,capacity,Float64
node_connectivity,node_connectivity,Int64
min_node_cut,id,Int64 or Utf8
global_min_cut,id,Int64 or Utf8
global_min_cut,side,Int64
global_min_cut,cut_weight,Float64
personalized_pagerank,seed,Int64 or Utf8
personalized_pagerank,id,Int64 or Utf8
personalized_pagerank,personalized_pagerank,Float64
topological_sort,id,Int64 or Utf8
topological_sort,position,Int64
topological_sort,layer,Int64
find_cycle,src,Int64 or Utf8
find_cycle,dst,Int64 or Utf8
find_cycle,edge,Int64
find_cycle,step,Int64
longest_path,src,Int64 or Utf8
longest_path,dst,Int64 or Utf8
longest_path,step,Int64
longest_path,cost,Float64
node_similarity,id,Int64 or Utf8
node_similarity,other,Int64 or Utf8
node_similarity,similarity,Float64
node_similarity,shared,Int64
k_shortest_paths,path,Int64
k_shortest_paths,step,Int64
k_shortest_paths,src,Int64 or Utf8
k_shortest_paths,dst,Int64 or Utf8
k_shortest_paths,cost,Float64
all_shortest_paths,path,Int64
all_shortest_paths,step,Int64
all_shortest_paths,src,Int64 or Utf8
all_shortest_paths,dst,Int64 or Utf8
all_shortest_paths,cost,Float64
bipartite_projection,src,Int64 or Utf8
bipartite_projection,dst,Int64 or Utf8
bipartite_projection,weight,Float64
bipartite_projection,shared,Int64
bipartite_sets,id,Int64 or Utf8
bipartite_sets,side,Int64
max_matching,src,Int64 or Utf8
max_matching,dst,Int64 or Utf8
max_matching,edge,Int64
modularity,modularity,Float64
modularity,n_communities,Int64
modularity,coverage,Float64
community_stats,community,the labels' type
community_stats,size,Int64
community_stats,internal_weight,Float64
community_stats,cut_weight,Float64
community_stats,conductance,Float64
mixing_matrix,source_value,the values' type
mixing_matrix,target_value,the values' type
mixing_matrix,edges,Int64
mixing_matrix,share,Float64
rich_club,degree,Int64
rich_club,nodes,Int64
rich_club,edges,Int64
rich_club,rich_club,Float64
dyad_census,dyad,Utf8
dyad_census,pairs,Int64
triad_census,triad,Utf8
triad_census,triads,Int64
betweenness_subset,id,Int64 or Utf8
betweenness_subset,betweenness_subset,Float64
edge_betweenness_subset,src,Int64 or Utf8
edge_betweenness_subset,dst,Int64 or Utf8
edge_betweenness_subset,edge,Int64
edge_betweenness_subset,edge_betweenness_subset,Float64
group_betweenness,group_betweenness,Float64
maximal_cliques,clique,Int64
maximal_cliques,size,Int64
maximal_cliques,id,Int64 or Utf8
rewire,copy,Int64
rewire,src,Int64 or Utf8
rewire,dst,Int64 or Utf8
temporal_reach,id,Int64 or Utf8
temporal_reach,arrival,the times' type
temporal_reach,hops,Int64
temporal_reach,predecessor,Int64 or Utf8
earliest_arrival,src,Int64 or Utf8
earliest_arrival,dst,Int64 or Utf8
earliest_arrival,edge,Int64
earliest_arrival,step,Int64
earliest_arrival,departure,the times' type
earliest_arrival,arrival,the times' type
cascade,id,Int64 or Utf8
cascade,reached_share,Float64
cascade,mean_step,Float64
cascade_size,mean_size,Float64
cascade_size,stddev_size,Float64
cascade_size,min_size,Int64
cascade_size,max_size,Int64
sir,step,Int64
sir,susceptible,Float64
sir,infected,Float64
sir,recovered,Float64
influence_maximization,rank,Int64
influence_maximization,id,Int64 or Utf8
influence_maximization,marginal_gain,Float64
influence_maximization,expected_spread,Float64
voterank,rank,Int64
voterank,id,Int64 or Utf8
closeness_top_k,rank,Int64
closeness_top_k,id,Int64 or Utf8
closeness_top_k,closeness,Float64
harmonic_top_k,rank,Int64
harmonic_top_k,id,Int64 or Utf8
harmonic_top_k,harmonic,Float64
brokerage_roles,id,Int64 or Utf8
brokerage_roles,coordinator,Int64
brokerage_roles,itinerant,Int64
brokerage_roles,gatekeeper,Int64
brokerage_roles,representative,Int64
brokerage_roles,liaison,Int64
brokerage_roles,total,Int64
brokerage_roles,coordinator_expected,Float64
brokerage_roles,itinerant_expected,Float64
brokerage_roles,gatekeeper_expected,Float64
brokerage_roles,representative_expected,Float64
brokerage_roles,liaison_expected,Float64
brokerage_roles,coordinator_z,Float64
brokerage_roles,itinerant_z,Float64
brokerage_roles,gatekeeper_z,Float64
brokerage_roles,representative_z,Float64
brokerage_roles,liaison_z,Float64
"
    );
    assert_eq!(
        csv(
            &ctx,
            "SELECT o['name'] AS name, o['type'] AS type, o['nullable'] AS nullable \
             FROM (SELECT unnest(outputs) AS o FROM ursa_functions() WHERE name = 'describe')"
        )
        .await,
        "\
name,type,nullable
n_nodes,Int64,false
n_edges,Int64,false
density,Float64,false
avg_degree,Float64,false
n_components,Int64,true
n_dropped_edges,Int64,false
result_cache_bytes,Int64,false
"
    );
    // Nothing SQL cannot call is listed, and dtype is not a SQL parameter.
    assert_eq!(
        csv(
            &ctx,
            "SELECT count(*) AS n FROM (SELECT unnest(parameters) AS p FROM ursa_functions()) \
             WHERE p['name'] = 'dtype'"
        )
        .await,
        "n\n0\n"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM ursa_functions(1)").await,
        "ursa_functions() takes no arguments: SELECT * FROM ursa_functions()"
    );
}

#[tokio::test]
async fn every_function_runs_on_an_empty_graph() {
    let ctx = session().await;
    ctx.sql("CREATE VIEW none AS SELECT * FROM scenes WHERE weight < 0")
        .await
        .unwrap();
    put_graph(&ctx, "empty", "none");
    for f in ursa_engine::graph::functions::specs() {
        // A neighbour aggregation needs node values: none.
        let args = if f.reads_attribute() {
            ", values => (SELECT 'Valjean', 1.0)"
        } else {
            ""
        };
        let sql = format!("SELECT count(*) AS n FROM {}(empty{args})", f.name);
        // A statistic is one row; a per-node or per-edge function has none.
        let expected = if f.shape == ursa_core::catalog::Shape::OneRow {
            "n\n1\n"
        } else {
            "n\n0\n"
        };
        assert_eq!(csv(&ctx, &sql).await, expected, "{sql}");
    }
    let weighted = "SELECT count(*) AS n FROM algorithms(empty, pagerank(weight => weight), \
                    louvain(weight => weight), closeness(weight => weight))";
    assert_eq!(csv(&ctx, weighted).await, "n\n0\n");
    // Ids from a query: on an empty graph, none is a node (#416).
    for sql in [
        "SELECT count(*) AS n FROM hop(empty, seeds => (SELECT 'Valjean'), steps => 2)",
        "SELECT count(*) AS n FROM shortest_path(empty, source => (SELECT 'Valjean'), target \
         => (SELECT 'Marius'), weight => weight)",
        "SELECT count(*) AS n FROM random_walk(empty, seeds => (SELECT 'Valjean'), steps => 3)",
        "SELECT count(*) AS n FROM max_flow(empty, source => (SELECT 'Valjean'), target \
         => (SELECT 'Marius'), capacity => weight)",
        "SELECT count(*) AS n FROM max_flow_edges(empty, source => (SELECT 'Valjean'), \
         target => (SELECT 'Marius'), direction => 'both')",
        "SELECT count(*) AS n FROM min_cut(empty, source => (SELECT 'Valjean'), target \
         => (SELECT 'Marius'))",
        "SELECT count(*) AS n FROM min_node_cut(empty, source => (SELECT 'Valjean'), target \
         => (SELECT 'Marius'))",
        "SELECT count(*) AS n FROM global_min_cut(empty, weight => weight)",
        "SELECT count(*) AS n FROM biconnected_components(empty)",
        "SELECT count(*) AS n FROM temporal_reach(empty, seeds => (SELECT 'Valjean'), time => \
         weight)",
        "SELECT count(*) AS n FROM earliest_arrival(empty, source => (SELECT 'Valjean'), target \
         => (SELECT 'Marius'), departs => weight, arrives => weight)",
    ] {
        assert_eq!(csv(&ctx, sql).await, "n\n0\n", "{sql}");
    }
}

/// The trivial layouts (`layout_random`, `layout_circle`) are not functions:
/// a call fails as an unknown function does, and nothing suggests or lists
/// them. `layout_fa2` and `layout_fr`
/// are offered (`tests/layouts.rs`).
#[tokio::test]
async fn trivial_layouts_are_hidden() {
    let ctx = session().await;
    let per_node = "degree, pagerank, connected_components, triangle_count, \
                    clustering_coefficient, betweenness, closeness, harmonic, label_propagation, louvain, leiden, \
                    articulation_points, core_number, strength, eigenvector, katz, fiedler, robustness, \
                    hits, avg_neighbor_degree, eccentricity, node_reciprocity, directed_triangles, trophic_level, reaching_centrality, constraint, effective_size, \
             local_efficiency, coloring, independent_set, fastrp, layout_fa2, layout_fr";
    let all = "degree, pagerank, connected_components, triangle_count, clustering_coefficient, \
               betweenness, closeness, harmonic, label_propagation, louvain, leiden, articulation_points, bridges, biconnected_components, \
               edge_betweenness, spanning_tree, core_number, edge_support, truss_number, local_bridges, strength, eigenvector, katz, fiedler, robustness, hits, \
               avg_neighbor_degree, eccentricity, node_reciprocity, directed_triangles, trophic_level, reaching_centrality, constraint, effective_size, \
             local_efficiency, coloring, independent_set, fastrp, layout_fa2, layout_fr, neighbors_agg, density, avg_path_length, \
               diameter, transitivity, assortativity, algebraic_connectivity, efficiency, reciprocity, trophic_incoherence, flow_hierarchy, global_reaching_centrality, describe, hop, shortest_path, distances, random_walk, \
               induced_edges, max_flow, max_flow_edges, min_cut, node_connectivity, min_node_cut, global_min_cut, personalized_pagerank, \
               topological_sort, find_cycle, longest_path, node_similarity, \
               k_shortest_paths, all_shortest_paths, bipartite_projection, bipartite_sets, \
               max_matching, modularity, community_stats, mixing_matrix, rich_club, dyad_census, triad_census, \
               betweenness_subset, edge_betweenness_subset, group_betweenness, maximal_cliques, rewire, temporal_reach, earliest_arrival, cascade, cascade_size, sir, influence_maximization, voterank, closeness_top_k, harmonic_top_k, brokerage_roles, algorithms";
    let unknown =
        |name: &str| format!("there is no graph function '{name}'. The graph functions are: {all}");
    let unknown_nested = |name: &str| {
        format!(
            "algorithms(): there is no graph function '{name}'. The graph functions are: \
             {per_node}"
        )
    };
    for layout in ["layout_random", "layout_circle"] {
        for sql in [
            format!("SELECT * FROM {layout}(karate)"),
            format!("SELECT * FROM {layout}(karate, seed => 1)"),
        ] {
            assert_eq!(error(&ctx, &sql).await, unknown(layout), "{sql}");
        }
        for sql in [
            format!("SELECT * FROM algorithms(karate, degree(), {layout}())"),
            format!("SELECT * FROM algorithms(karate, pos => {layout}(seed => 1))"),
        ] {
            assert_eq!(error(&ctx, &sql).await, unknown_nested(layout), "{sql}");
        }
        // Without a graph argument it is not ours, and DataFusion says so.
        let message = error(&ctx, &format!("SELECT * FROM {layout}()")).await;
        assert!(!message.contains("did you mean"), "{message}");
        assert_eq!(
            csv(
                &ctx,
                &format!("SELECT count(*) AS n FROM ursa_functions() WHERE name = '{layout}'")
            )
            .await,
            "n\n0\n"
        );
    }
    // A near miss suggests no hidden name.
    for typo in ["layout_circl", "layout_randm"] {
        for sql in [
            format!("SELECT * FROM {typo}(karate)"),
            format!("SELECT * FROM algorithms(karate, {typo}())"),
        ] {
            let message = error(&ctx, &sql).await;
            assert!(
                message.starts_with(&format!(
                    "{}there is no graph function '{typo}'",
                    if sql.contains("algorithms") {
                        "algorithms(): "
                    } else {
                        ""
                    }
                )),
                "{sql}: {message}"
            );
            assert!(
                !message.contains("layout_circle") && !message.contains("layout_random"),
                "{sql}: {message}"
            );
        }
    }
    assert_eq!(
        csv(
            &ctx,
            "SELECT name FROM ursa_functions() WHERE family = 'layout' ORDER BY name"
        )
        .await,
        "name\nlayout_fa2\nlayout_fr\n"
    );
}
