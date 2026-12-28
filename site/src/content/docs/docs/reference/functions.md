---
title: Function reference
description: Every graph function in Ursa SQL, its parameters and its output, generated from ursa_functions().
---

<!-- Generated from SELECT * FROM ursa_functions(). Do not edit by hand: run
     URSA_BLESS=1 cargo test -p ursa-cli --test docs function_reference
-->

Every graph function Ursa's SQL engine offers. The page is generated from `SELECT * FROM ursa_functions()`, so it matches the engine you run.

An algorithm or a statistic takes the graph as its first argument, then named parameters with `=>`. It returns one row per node: the node's `id` and its output columns. `neighbors_agg` does too, from a value per node it reads, and so does a layout, its columns the node's position, `x` and `y`, and `fastrp`, whose one column is a list, the node's vector. `bridges`, `biconnected_components`, `edge_betweenness`, `edge_support`, `truss_number`, `local_bridges` and `spanning_tree` return one row per edge instead: the edge's ends, `src` and `dst`, and its row in the edge table, `edge`, then any value (`biconnected_components`'s component, `edge_betweenness`'s score, `local_bridges`'s span, `spanning_tree`'s weight). A traversal returns rows of its own: the nodes reached, a path's edges, walks, or a flow, the edges that carry it and the edges that limit it. `modularity` and `community_stats`, listed with them, score communities given as a query, and `mixing_matrix`, `rich_club`, `dyad_census` and `triad_census` describe the whole graph in several rows. `betweenness_subset` and `edge_betweenness_subset` return a score per node and per edge, for the paths between two sets of nodes, and `group_betweenness` one row. `maximal_cliques` returns a row per clique and member. `global_min_cut` returns the side of each node of the whole graph's lightest cut. `temporal_reach` and `earliest_arrival` follow edges with times, in an order the times allow. `rewire` returns the edges of a random graph with the same degrees. `cascade`, `cascade_size` and `sir` simulate a spread from some nodes, and return a row per node, one row and a row per step; `influence_maximization` and `voterank` return the nodes they choose, in order. `closeness_top_k` and `harmonic_top_k` return the first rows of `closeness` and `harmonic`, ranked. `brokerage_roles` returns a row per node: the ways it stands between two others, by group. `algorithms` runs several per-node functions in one call. A generator takes no graph: it returns the edges of a random one, to define a graph over.

A parameter's default is the SQL literal used when the parameter is left out. `required` means the call must give it. A `string` parameter with choices takes one of them, quoted: `direction => 'both'`. An `expression` parameter takes an expression over the edge table's columns: `weight => log10(1 + weight)`, or for an `attribute` over the node table's. A `query` parameter takes a subquery in parentheses. A `time` parameter takes a constant of the type of the edges' times, and a `number or interval` parameter a length of time: `INTERVAL '10 minutes'`, or a number where the times are numbers.

A `node ids` or `node id` parameter takes integers or strings: a list, a query of one column, or one value. On a graph with integer ids, a string must be an integer, such as `'7'`; floats (even `2.0`), booleans and dates are refused. On a graph with string ids, an integer is taken as its string. A NULL, or an id not in the graph, matches no node; a call that is given no node at all says so in a notice.

Every function of a graph also takes `exclude` and `exclude_edges`, to run on the graph with some nodes or edges left out, without defining a second graph: `connected_components(flights, exclude => (SELECT id FROM airports WHERE code = 'DEN'))`. An excluded node leaves the graph with every edge at it, as NetworkX's `remove_nodes_from` removes it: it has no row in the result and counts toward nothing, and a traversal neither reaches it nor starts from it. An excluded edge is a stored row from its source to its destination, as `remove_edges_from` removes it; every node stays. The call lines below leave the two out. To run a function once per row of a table, as closing each hub in turn, call it in a `LATERAL` join: `FROM hubs h, LATERAL connected_components(flights, exclude => h.id) c`.

Every algorithm and statistic, and `algorithms`, also takes `partition`, an expression over the edge table such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value, in a column named after the edge column (`partition` for any other expression): `pagerank(flights, weight => passengers, partition => ym)`. The call lines below leave it out too.

## Algorithms

[`degree`](#degree) · [`pagerank`](#pagerank) · [`connected_components`](#connected_components) · [`triangle_count`](#triangle_count) · [`clustering_coefficient`](#clustering_coefficient) · [`betweenness`](#betweenness) · [`closeness`](#closeness) · [`harmonic`](#harmonic) · [`label_propagation`](#label_propagation) · [`louvain`](#louvain) · [`leiden`](#leiden) · [`articulation_points`](#articulation_points) · [`bridges`](#bridges) · [`biconnected_components`](#biconnected_components) · [`edge_betweenness`](#edge_betweenness) · [`spanning_tree`](#spanning_tree) · [`core_number`](#core_number) · [`edge_support`](#edge_support) · [`truss_number`](#truss_number) · [`local_bridges`](#local_bridges) · [`strength`](#strength) · [`eigenvector`](#eigenvector) · [`katz`](#katz) · [`fiedler`](#fiedler) · [`robustness`](#robustness) · [`hits`](#hits) · [`avg_neighbor_degree`](#avg_neighbor_degree) · [`eccentricity`](#eccentricity) · [`node_reciprocity`](#node_reciprocity) · [`directed_triangles`](#directed_triangles) · [`trophic_level`](#trophic_level) · [`reaching_centrality`](#reaching_centrality) · [`constraint`](#constraint) · [`effective_size`](#effective_size) · [`local_efficiency`](#local_efficiency) · [`coloring`](#coloring) · [`independent_set`](#independent_set) · [`fastrp`](#fastrp) · [`weakly_connected_component`](#weakly_connected_component) · [`strongly_connected_component`](#strongly_connected_component) · [`local_clustering_coefficient`](#local_clustering_coefficient)

### degree

Per-node degree. Every edge counts, so parallel edges each count once. For the number of distinct neighbours, count them: count(DISTINCT dst) over the edge table grouped by src, or count(*) over hop(g, seeds => [id]), which reaches each neighbour once. With normalized => true, degree centrality: the degree over the number of other nodes, a DOUBLE, which parallel edges and self-loops can take past 1.

```text
degree(graph, direction => 'out', normalized => false)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `normalized` | boolean | `false` | – | Divide by the number of other nodes (degree centrality); the column is then a DOUBLE. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `degree` (UInt32)

**NetworkX:** `G.out_degree() (in: G.in_degree(); both: U.degree() on a simple graph; normalized: nx.out_degree_centrality(G), nx.in_degree_centrality(G), nx.degree_centrality(U))`

### pagerank

PageRank (pull-based fixpoint); a dangling node spreads its score to all nodes. Scores sum to 1 over every node and isolated nodes count too: with a vertex table more keys give lower scores.

```text
pagerank(graph, damping => 0.85, max_iter => 100, tol => 1e-6, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `damping` | number | `0.85` | – | Probability of following an edge. Must be between 0 and 1. |
| `max_iter` | integer | `100` | – | Iteration cap; a run that reaches it before converging says so in a notice. Must be at least 1. |
| `tol` | number | `1e-6` | – | Converged once an iteration changes the scores by less than tol in total (L1). NetworkX stops at node count × tol instead, looser as the graph grows; for its default scores pass tol => 1e-6 * <node count>. 0 runs max_iter iterations, without a notice. Must be at least 0. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `pagerank` (Float64)

**NetworkX:** `nx.pagerank(G, alpha=damping, max_iter=max_iter, tol=tol / n) (in: nx.pagerank(G.reverse()); both: nx.pagerank(U))`

**DuckPGQ:** `pagerank(graph, vertex_table, edge_table)`, with the same name and column.

### connected_components

A component label per node: weak (ignoring direction) or strong.

```text
connected_components(graph, mode => 'weak')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `mode` | string | `'weak'` | `'weak'`, `'strong'` | 'weak' ignores edge direction; 'strong' needs a path each way. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `connected_components` (UInt32)

**NetworkX:** `nx.connected_components(U) (strong: nx.strongly_connected_components(G))`

### triangle_count

Per-node triangle count, reading edges as undirected.

```text
triangle_count(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `triangle_count` (UInt64)

**NetworkX:** `nx.triangles(U)`

### clustering_coefficient

Local clustering coefficient, derived from the triangle counts. With a weight, the weighted form (Onnela et al.): each triangle counts by the cube root of the product of its three edge weights, each over the largest weight, so a node whose neighbours trade heavily with each other scores higher. A pair joined by several rows (or one each way) weighs its smallest. mode chooses a coefficient that respects direction instead.

```text
clustering_coefficient(graph, weight => NULL, mode => 'undirected')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `mode` | string | `'undirected'` | `'undirected'`, `'graphalytics'`, `'fagiolo'` | 'undirected' ignores direction. 'graphalytics', LDBC Graphalytics' LCC: of the ordered pairs of a node's neighbours, in or out, the share joined by an edge from the first to the second. 'fagiolo', NetworkX's on a DiGraph: the directed triangles through the node over the most its edges could close. The last two take no weight. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `clustering_coefficient` (Float64)

**NetworkX:** `nx.clustering(U) (weighted: nx.clustering(U, weight=w); mode => 'fagiolo': nx.clustering(G))`

### betweenness

Betweenness centrality (Brandes): the pairs of other nodes whose shortest paths run through the node, a pair split evenly over its shortest paths. Unnormalized by default. For the paths between two sets of nodes only, use betweenness_subset().

```text
betweenness(graph, sample => NULL, sample_size => NULL, weight => NULL, seed => NULL, direction => 'out', normalized => false, endpoints => false)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `sample` | number or NULL | `NULL` | – | Estimate from this fraction of the sources; null is exact. Must be above 0 and at most 1. |
| `sample_size` | integer or NULL | `NULL` | – | Estimate from this many nodes: sample with a count in place of a fraction, so not with sample. As many as the graph has, or more, is exact, as null is. Must be at least 1. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null is unweighted. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `normalized` | boolean | `false` | – | Divide by the largest value possible in a graph of this many nodes, so that scores of graphs of different sizes compare. |
| `endpoints` | boolean | `false` | – | Count the two ends of a path as on it, so a node also scores the pairs it is one of. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `betweenness` (Float64)

**NetworkX:** `nx.betweenness_centrality(G, normalized=False, endpoints=False) (in: on G.reverse(), the same exact values; both: nx.betweenness_centrality(U, normalized=False)); normalized and endpoints as NetworkX's`

### closeness

Closeness centrality: the reachable nodes over the sum of their distances, scaled by the share of the other nodes reached (Wasserman-Faust), so a node that reaches few nodes scores low. A node that reaches nothing scores 0, and every node counts toward the share, isolated ones too: with a vertex table more keys give lower scores.

```text
closeness(graph, weight => NULL, direction => 'out', wf_improved => true, sample => NULL, sample_size => NULL, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null is unweighted. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `wf_improved` | boolean | `true` | – | Scale by the share of the other nodes reached; false gives reachable / sum of distances, under which a node that reaches one neighbour scores 1. |
| `sample` | number or NULL | `NULL` | – | Estimate from the distances to this fraction of the nodes, for a graph too large to search from every node; a notice states the error. null is exact. Must be above 0 and at most 1. |
| `sample_size` | integer or NULL | `NULL` | – | Estimate from this many nodes: sample with a count in place of a fraction, so not with sample. As many as the graph has, or more, is exact, as null is. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `closeness` (Float64)

**NetworkX:** `nx.closeness_centrality(G.reverse()) (in: on G; both: on U)`

### harmonic

Harmonic centrality: the sum of 1 / distance over the nodes reached, not normalised. An unreached node adds nothing, so it needs no correction on a disconnected graph; a node that reaches nothing scores 0.

```text
harmonic(graph, weight => NULL, direction => 'out', sample => NULL, sample_size => NULL, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null is unweighted. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `sample` | number or NULL | `NULL` | – | Estimate from the distances to this fraction of the nodes, scaled up to all of them, for a graph too large to search from every node; a notice states the error. null is exact. Must be above 0 and at most 1. |
| `sample_size` | integer or NULL | `NULL` | – | Estimate from this many nodes: sample with a count in place of a fraction, so not with sample. As many as the graph has, or more, is exact, as null is. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `harmonic` (Float64)

**NetworkX:** `nx.harmonic_centrality(G.reverse()) (in: on G; both: on U)`

### label_propagation

Community labels by label propagation: each node takes the label most of its neighbours hold, reading edges as undirected, until no label changes; a label is a node's number, and a node with no edge keeps its own. Given labels, the known labels of some nodes, it says what the network makes of the others: the column holds those labels, in their own type, NULL for a node no label reaches. With synchronous => true it is LDBC Graphalytics' CDLP, and a label is a node's id.

```text
label_propagation(graph, max_iter => 100, weight => NULL, seed => NULL, parallel => false, fixed => true, synchronous => false, labels => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `max_iter` | integer | `100` | – | Sweep cap; labels still changing when it is reached are said in a notice. Must be at least 1. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, a strength: what a neighbour's vote counts. Null counts each edge once. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `parallel` | boolean | `false` | – | Vote in parallel sub-rounds: faster on many cores, and the same labels on any thread count, but different labels from the serial default, with no NetworkX equivalent. |
| `fixed` | boolean | `true` | – | With labels: whether a node keeps the label it was given (true) or can be outvoted by its neighbours (false). Not read without labels. |
| `synchronous` | boolean | `false` | – | Every node takes, all at once, the label most of its neighbours held after the round before, the smallest id of a tie, for max_iter rounds or until none changes: LDBC Graphalytics' CDLP. A neighbour joined both ways votes twice. The column holds node ids. seed and parallel are not read, and labels cannot be given. |
| `labels` | query | `NULL` | – | A query of two columns, node ids then labels (strings, numbers, booleans, dates or times): the labels known for some nodes, at most one row each. Given, the other nodes take the labels that reach them, and the column holds these labels, NULL for a node none reaches. Ids not in the graph are skipped, with a notice. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `label_propagation` (UInt32; the labels' type when labels is given; Int64 or Utf8 when synchronous, may be NULL)

**NetworkX:** `nx.community.label_propagation_communities(U) (weight: nx.community.asyn_lpa_communities(U, weight=...)) (igraph, with labels: U.community_label_propagation(initial=..., fixed=...))`

### louvain

Community labels by Louvain modularity optimization. A node with no edges is a community of its own: count communities of more than one member with GROUP BY louvain HAVING count(*) > 1. Louvain merges communities level by level; level gives an earlier, finer one. Given initial, it starts from those communities, and each keeps its number.

```text
louvain(graph, weight => NULL, resolution => 1.0, seed => NULL, parallel => NULL, level => NULL, initial => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `resolution` | number | `1.0` | – | Modularity resolution; larger gives smaller communities. Must be above 0. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `parallel` | boolean or NULL | `NULL` | – | Move nodes in parallel sub-rounds: faster on many cores, and the same labels on any thread count, but different communities from the serial run, with no NetworkX equivalent. NULL, the default, is true for a graph of 10 million edges or more and false for a smaller one. |
| `level` | integer or NULL | `NULL` | – | Which level of the hierarchy: 0 is the first and finest, and each level's communities are unions of the one before's. NULL is the last. Past the last is the last too, with a notice that says how many there are. |
| `initial` | query | `NULL` | – | A query of two columns, node ids then communities (integers from 0, below 2^32), at most one row each: the partition to start from, such as an earlier run's. A node not in it starts alone. A community keeps the number most of its nodes came with. Ids not in the graph are skipped, with a notice. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `louvain` (UInt32)

**NetworkX:** `nx.community.louvain_communities(U) (level => n: list(nx.community.louvain_partitions(U))[n]) (GDS, initial: seedProperty)`

### leiden

Community labels by the Leiden algorithm: Louvain with a refinement phase, so every community is connected, where Louvain can leave one in pieces, and modularity is usually higher. Reads edges as undirected. A node with no edges is a community of its own, and no community spans two connected components. Score the result with modularity().

```text
leiden(graph, weight => NULL, resolution => 1.0, seed => NULL, objective => 'modularity')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `resolution` | number | `1.0` | – | Larger gives smaller communities. For objective 'cpm', the edge density a community must exceed. Must be above 0. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `objective` | string | `'modularity'` | `'modularity'`, `'cpm'` | What to maximize: 'modularity', or 'cpm', the constant Potts model, which finds small communities however large the graph; it needs a resolution of its own, such as 0.05. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `leiden` (UInt32)

**NetworkX:** `nx.community.leiden_communities(U, metric='modularity') (igraph: U.community_leiden(objective_function='modularity'); GDS: gds.leiden)`

### articulation_points

Whether removing the node splits its connected component (a cut vertex), reading edges as undirected; with pieces, how many parts the component falls into without it (0 for a node with no edge, 1 if nothing is cut off), and stranded, how many of its other nodes are left outside the largest part. A node on a component of its own cuts nothing from the others.

```text
articulation_points(graph, values => NULL, attribute => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `values` | query | `NULL` | – | A query of two columns, node ids then numbers: each node's weight (as its passengers). Given, stranded_weight is the total weight of the nodes stranded. Give this or attribute. |
| `attribute` | expression | `NULL` | – | An expression over the graph's node table, each node's weight; as values. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `articulation_point` (Boolean), `pieces` (UInt32), `stranded` (UInt32), `stranded_weight` (Float64, only with values or attribute)

**NetworkX:** `nx.articulation_points(U) (pieces: how many of nx.biconnected_components(U) hold the node)`

### bridges

The edges whose removal splits a connected component, reading edges as undirected: one (src, dst, edge) row per bridge, edge the row in the edge table of the first edge joining its two nodes, src and dst that row's, rows ordered by edge. A row each way between two nodes is one edge; two rows the same way are two edges, so neither is a bridge. A self-loop never is.

```text
bridges(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per edge it finds: `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64)

**NetworkX:** `nx.bridges(U) with no repeated row (with them: nx.bridges(nx.MultiDiGraph(rows).to_undirected()))`

### biconnected_components

The biconnected component (block) of each edge, reading edges as undirected: the largest parts of the graph that no single node's removal splits. Two edges are in one block when a cycle that repeats no node runs through both; a bridge is a block of its own. One (src, dst, edge, component) row per edge, ordered by edge. component numbers the blocks from 0 in the order of their first rows. All the rows between two nodes, either way, are in one block, and a self-loop is in none: NULL. Edges are in one block each, nodes can be in several: an articulation point is in one for each of its pieces. For the nodes of the blocks, SELECT component, src AS id FROM ... UNION SELECT component, dst FROM ....

```text
biconnected_components(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per edge it finds: `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `component` (UInt32, may be NULL)

**NetworkX:** `nx.biconnected_component_edges(U) (which edges share a component; a self-loop is NULL)`

### edge_betweenness

Edge betweenness centrality (Brandes): for each edge, the pairs of nodes whose shortest paths run along it, a pair split evenly over its shortest paths. Unnormalized by default; for the paths between two sets of nodes only, use edge_betweenness_subset(). One (src, dst, edge, edge_betweenness) row per edge, ordered by edge. Every row is its own edge, so parallel rows share a pair; a self-loop scores 0. With direction 'both', one row per pair of nodes joined either way, edge the first row joining them, as bridges names it.

```text
edge_betweenness(graph, sample => NULL, sample_size => NULL, weight => NULL, seed => NULL, direction => 'out', normalized => false)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `sample` | number or NULL | `NULL` | – | Estimate from this fraction of the sources; null is exact. Must be above 0 and at most 1. |
| `sample_size` | integer or NULL | `NULL` | – | Estimate from this many nodes: sample with a count in place of a fraction, so not with sample. As many as the graph has, or more, is exact, as null is. Must be at least 1. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null is unweighted. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `normalized` | boolean | `false` | – | Divide by the largest value possible in a graph of this many nodes, so that scores of graphs of different sizes compare. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per edge it finds: `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `edge_betweenness` (Float64)

**NetworkX:** `nx.edge_betweenness_centrality(G, normalized=False) with no repeated row (in: on G.reverse(), the same exact values; both: nx.edge_betweenness_centrality(U, normalized=False)); normalized as NetworkX's`

### spanning_tree

The minimum spanning tree: the edges of least total weight that keep every connected component connected, reading edges as undirected; with objective 'max', the maximum spanning tree, of greatest total weight. One (src, dst, edge, weight) row per edge chosen, ordered by edge. A graph in several components gets a tree for each (a spanning forest): as many edges as nodes less components. Ties go to the first row in the edge table; without a weight every edge weighs 1, so the tree is the first the table's order gives. Of parallel edges only the lightest can be chosen (max: the heaviest), and a self-loop never is.

```text
spanning_tree(graph, weight => NULL, objective => 'min')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge: what the tree adds up, a cost to keep low or, with objective 'max', a strength to keep high; null is 1 per edge. |
| `objective` | string | `'min'` | `'min'`, `'max'` | 'min' (the least total weight) or 'max' (the greatest). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per edge it finds: `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `weight` (Float64)

**NetworkX:** `nx.minimum_spanning_edges(nx.MultiGraph(rows), weight=w) (max: nx.maximum_spanning_edges); the same total weight, and the same edges where no two weights tie`

### core_number

The largest k such that the node is in the k-core, the largest subgraph in which every node has k neighbours or more; reading edges as undirected, each neighbour counted once (unlike degree) and self-loops ignored. A node with no edge is 0.

```text
core_number(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `core_number` (UInt32)

**NetworkX:** `nx.core_number(U) with self-loops removed`

### edge_support

The number of triangles each edge is in, the common neighbours of its two ends, reading edges as undirected: one (src, dst, edge, support) row per pair of nodes joined either way, edge the first row joining them, src and dst that row's, as bridges names it, rows ordered by edge. Parallel rows are one edge, and a self-loop has no row. An edge in no triangle has support 0: a tie between two people with no friend in common. For the edges that hold together in dense groups, use truss_number().

```text
edge_support(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per edge it finds: `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `support` (UInt32)

**NetworkX:** `len(set(U[u]) & set(U[v])) for each edge (u, v), with self-loops removed`

### truss_number

The largest k such that the edge is in the k-truss, the largest subgraph in which every edge is in k - 2 triangles or more, reading edges as undirected: one (src, dst, edge, truss_number) row per pair of nodes joined either way, as edge_support gives them. WHERE truss_number >= k is the k-truss, as core_number >= k is the k-core; a k-truss is inside the (k - 1)-core and is a tighter group, as its ties are backed by common neighbours. An edge in no triangle is 2.

```text
truss_number(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per edge it finds: `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `truss_number` (UInt32)

**NetworkX:** `the largest k with the edge in nx.k_truss(U, k), self-loops removed`

### local_bridges

The edges whose two ends have no common neighbour, reading edges as undirected, each with its span: the edges on a shortest path between its ends without it, at least 3. One (src, dst, edge, span) row per such edge, named and ordered as edge_support names it. The larger the span, the farther apart the two sides are without this tie. span is NULL where no other path is left: the edge is the only tie between two parts (parallel rows count as one edge, where bridges() counts two). Each edge takes a search from both its ends, so on a large graph with few triangles it is slow; edge_support() = 0 finds the edges without their spans.

```text
local_bridges(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per edge it finds: `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `span` (UInt32, may be NULL)

**NetworkX:** `nx.local_bridges(U, with_span=True), its inf NULL`

### strength

Per-node strength, the weighted degree: the total weight of the node's edge rows in the direction (both: out and in, a self-loop twice, as degree counts it). Without a weight every row weighs 1, so it is degree as a number. On a route network with passengers as the weight, it is each airport's passengers.

```text
strength(graph, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `strength` (Float64)

**NetworkX:** `G.out_degree(weight=w) (in: G.in_degree(weight=w); both: G.degree(weight=w)) with no repeated row`

### eigenvector

Eigenvector centrality: a node is central when central nodes link to it. Each round a node sums its in-neighbours' scores (times the edge weight), plus its own, and the scores are scaled to unit length (L2), from the uniform vector: NetworkX's power iteration. On a directed graph that is not strongly connected most scores tend to 0; use direction => 'both' for the undirected view. Stops as pagerank does: once a round changes the scores by less than tol in total (L1), with a notice if max_iter comes first.

```text
eigenvector(graph, max_iter => 1000, tol => 1e-6, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `max_iter` | integer | `1000` | – | Round cap; a run that reaches it before converging says so in a notice. Must be at least 1. |
| `tol` | number | `1e-6` | – | Converged once a round changes the scores by less than tol in total (L1). NetworkX's stop is node count × tol. 0 runs max_iter rounds, without a notice. Must be at least 0. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `eigenvector` (Float64)

**NetworkX:** `nx.eigenvector_centrality(G, max_iter=max_iter, tol=tol / n, weight=w) (in: on G.reverse(); both: on U)`

### katz

Katz centrality: every walk into a node counts, a walk of k edges weighted alpha^k, plus 1 for the node itself; scaled to unit length (L2). Unlike eigenvector it gives every node a score on any graph. Converges only when alpha is below 1 / the largest eigenvalue of the adjacency; above it the scores grow every round, and the call stops early with a notice. Directions and the stop as eigenvector's.

```text
katz(graph, alpha => 0.1, max_iter => 1000, tol => 1e-6, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `alpha` | number | `0.1` | – | Attenuation per step of a walk; below 1 / the largest eigenvalue. Must be above 0. |
| `max_iter` | integer | `1000` | – | Round cap; a run that reaches it before converging says so in a notice. Must be at least 1. |
| `tol` | number | `1e-6` | – | Converged once a round changes the (unscaled) scores by less than tol in total (L1). NetworkX's stop is node count × tol. 0 runs max_iter rounds, without a notice. Must be at least 0. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `katz` (Float64)

**NetworkX:** `nx.katz_centrality(G, alpha=alpha, beta=1, max_iter=max_iter, tol=tol / n, weight=w) (in: on G.reverse(); both: on U)`

### fiedler

The Fiedler vector: the unit eigenvector of the graph Laplacian's second-smallest eigenvalue, the graph's algebraic connectivity. Nodes that are near each other get near values, and the sign (fiedler > 0) splits the graph in two parts with few edges between them: spectral bisection. Reads edges as undirected; the rows between two nodes, either way, add up, and self-loops do not count. The first node, in the graph's node order, whose value is not small is positive. A graph in several connected components has a vector for each, with a notice, and a node alone has NULL. Where the second eigenvalue is repeated (a cycle, a square grid, a complete graph) the vector is one of many. The solver and its stop are algebraic_connectivity's.

```text
fiedler(graph, weight => NULL, max_iter => 1000, tol => 1e-6, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `max_iter` | integer | `1000` | – | Iteration cap; a run that reaches it before converging says so in a notice. Must be at least 1. |
| `tol` | number | `1e-6` | – | Converged once the residual \|Lx - ax\| of the unit vector x is at most tol times the eigenvalue a. Must be at least 0. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `fiedler` (Float64, may be NULL)

**NetworkX:** `nx.fiedler_vector(nx.MultiGraph(rows), weight=w), up to its sign, on a connected graph; nx.spectral_bisection(..., weight=w) is fiedler > 0, and nx.spectral_ordering(..., weight=w) is ORDER BY fiedler`

### robustness

The attack curve: nodes are removed one at a time, and after each removal the largest connected piece left is measured, reading edges as undirected. removed is the node's place in the order (from 1), largest_component the size of the largest piece once it and every node before it are gone. Orders: 'degree' (most neighbours first, counted once), 'adaptive' (counted again after each removal) and 'random' (failures, by seed); ties go to the node first in the graph. avg(largest_component) / count(*) is the robustness index R.

```text
robustness(graph, order => 'degree', seed => NULL, values => NULL, attribute => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `order` | string | `'degree'` | `'degree'`, `'adaptive'`, `'random'` | 'degree' (highest first, degrees of the whole graph), 'adaptive' (degrees counted again on what is left after each removal) or 'random'. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `values` | query | `NULL` | – | A query of two columns, node ids then numbers: each node's score (passengers, pagerank). Given, nodes are removed highest score first, and order is not read; a node with no score goes last. Give this or attribute. |
| `attribute` | expression | `NULL` | – | An expression over the graph's node table, each node's score; as values. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `removed` (UInt32), `largest_component` (UInt32)

### hits

HITS hubs and authorities: a good authority is linked to by good hubs, and a good hub links to good authorities. Each round a node's authority sums the hub scores of the nodes linking to it, and its hub score the authorities it links to (each times the edge weight); hub scores are scaled to a maximum of 1. Edges are read as stored: on a route network a hub sends traffic out, an authority takes it in. Both columns sum to 1 (all 0 with no edge). Stops once a round changes the hub scores by less than tol in total (L1), with a notice if max_iter comes first.

```text
hits(graph, max_iter => 100, tol => 1e-8, weight => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `max_iter` | integer | `100` | – | Round cap; a run that reaches it before converging says so in a notice. Must be at least 1. |
| `tol` | number | `1e-8` | – | Converged once a round changes the hub scores by less than tol in total (L1), as NetworkX's hits stops. 0 runs max_iter rounds, without a notice. Must be at least 0. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `hub` (Float64), `authority` (Float64)

**NetworkX:** `nx.hits(G, max_iter=max_iter, tol=tol) with weight attribute w`

### avg_neighbor_degree

The mean degree of a node's neighbours, in the direction: 'out' averages the out-degrees of the nodes it links to, 'in' the in-degrees of the nodes linking to it, 'both' the degrees in the undirected view. A neighbour counts once per edge row. With a weight, each neighbour's degree counts by the row's weight, over the node's strength (Barrat's weighted average nearest-neighbour degree): whether a small airport's passengers fly to hubs. 0 for a node with no neighbour.

```text
avg_neighbor_degree(graph, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `avg_neighbor_degree` (Float64)

**NetworkX:** `nx.average_neighbor_degree(G, source='out', target='out', weight=w) (in: source='in', target='in'; both: on U)`

### eccentricity

The most edges on a shortest path from a node to any node it reaches, in the direction ('both' ignores it): how far the node is from the farthest part of the network it can get to. A node that reaches nothing has 0. The largest is the diameter; the smallest, over nodes that reach something, the radius, and the nodes that have it are the centre. Unweighted, one breadth-first search per node.

```text
eccentricity(graph, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `eccentricity` (UInt32)

**NetworkX:** `nx.eccentricity(G) on a strongly connected graph (both: nx.eccentricity(U) on a connected one); elsewhere NetworkX raises, and this is igraph's g.eccentricity(mode=...)`

### node_reciprocity

The share of a node's edges, in and out, that are reciprocated: twice the neighbours it is linked with both ways, over its in-degree plus its out-degree. 1 when every node it links to links back and no other does. NULL for a node with no edge. Parallel rows are one edge, and self-loops are left out. For the whole graph in one number, use reciprocity().

```text
node_reciprocity(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `node_reciprocity` (Float64, may be NULL)

**NetworkX:** `nx.reciprocity(G, G.nodes) without self-loops`

### directed_triangles

The directed triangles each node is in: cycles counts the 3-cycles (a to b to c and back to a), feed_forward the transitive ones (a to b to c, and a to c directly). A triangle is a set of three edges, one between each two of three nodes, so two nodes linked both ways make two of every triangle they close: three nodes all linked both ways are in 2 cycles and 6 feed-forward triangles. Each counts once at each of its three nodes, so sum / 3 is the number in the graph. Parallel rows are one edge, and self-loops are left out. triangle_count() ignores direction.

```text
directed_triangles(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `cycles` (UInt64), `feed_forward` (UInt64)

**NetworkX:** `cycles: the 3-node cycles of nx.simple_cycles(G, length_bound=3) at each node`

### trophic_level

Where a node sits in a hierarchy, which need not be free of cycles: 1 for a node with no incoming edge, and otherwise 1 more than the mean level of the nodes that point at it, each counted by the edge's weight. Without cycles or shortcuts it is the node's layer. NULL, with a notice, where there is no such number: on a cycle that no path enters from a node with no incoming edge, and on every node after one. Every row is an edge, so parallel rows count each time; a self-loop is an incoming edge too, which raises the node's level, and leaves it without one if it has no other; an edge of weight 0 is none.

```text
trophic_level(graph, weight => NULL, max_iter => 1000, tol => 1e-12)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `max_iter` | integer | `1000` | – | Iteration cap for each strongly connected group of nodes; a run that reaches it before converging says so in a notice. A graph without cycles takes none. Must be at least 1. |
| `tol` | number | `1e-12` | – | Converged once every level is within tol times the largest level of the exact one, or as near as rounding allows. Must be at least 0. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `trophic_level` (Float64, may be NULL)

**NetworkX:** `nx.trophic_levels(G, weight=w), an edge weighing its rows' total; where that raises, some levels are NULL`

### reaching_centrality

The share of the other nodes that a node reaches along edges ('in': that reach it), at any distance: 1 for one that reaches them all, 0 for one that reaches none. Every node counts, isolated ones too; self-loops and parallel edges change nothing. Unweighted. Quick where one strongly connected group holds much of the graph; on a large graph with few cycles (citations) the exact count grows with the square of its size, so there the default is an estimate, with a notice.

```text
reaching_centrality(graph, sample => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `sample` | number or NULL | `NULL` | – | Estimate from which of this fraction of the nodes, evenly spaced, a node reaches; 1 is always exact. NULL (the default) is exact, but on a graph so large that it could take minutes an estimate from 4,096 nodes, with a notice. Must be above 0 and at most 1. |
| `direction` | string | `'out'` | `'out'`, `'in'` | 'out' for the nodes a node reaches, 'in' for the nodes that reach it. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`

**Returns:** One row per node: `id` (the node), `reaching_centrality` (Float64)

**NetworkX:** `nx.local_reaching_centrality(G, v) at each node v (in: on G.reverse())`

### constraint

Burt's constraint: how far a node's ties all lead back to one group. Low for a broker, whose neighbours are not tied to each other; high for a node with few neighbours, or whose neighbours are tied together. Each neighbour v adds (p_v + the sum over their common neighbours q of p_q * q's share with v) squared, p_v being the share of the node's ties that is with v. The tie between two nodes is the rows each way added up: with a weight, their total weight; without one, 1 for a pair joined one way and 2 for one joined both ways, parallel rows counting once. Self-loops are left out. NULL for a node with no tie.

```text
constraint(graph, weight => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `constraint` (Float64, may be NULL)

**NetworkX:** `nx.constraint(G, weight=w) without self-loops, each edge weighing its rows' total; its nan is NULL`

### effective_size

Burt's effective size of a node's network: its number of neighbours, less how redundant they are, being tied to each other. With all ties equal it is n - 2t / n, for n neighbours with t ties between them: n for a broker between strangers, 1 in a clique. efficiency is effective_size over n, the share of the node's ties that are not redundant. Ties are weighed as constraint() weighs them, and self-loops are left out. Both columns are NULL for a node with no tie. For the whole graph's global efficiency, a different measure, use efficiency().

```text
effective_size(graph, weight => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `effective_size` (Float64, may be NULL), `efficiency` (Float64, may be NULL)

**NetworkX:** `nx.effective_size(G, nodes=G, weight=w) without self-loops, each edge weighing its rows' total; its nan is NULL`

### local_efficiency

How well a node's neighbours reach each other without it, reading edges as undirected: the mean of 1 / distance over the pairs of its neighbours, along paths through its neighbours only, a pair with no such path counting 0. 1 when they are all tied to each other, 0 when none are, and 0 for a node of fewer than two neighbours. At least clustering_coefficient(), which counts only the pairs at distance 1. avg() of it is the graph's local efficiency. Each node takes a search from every neighbour over the edges between them, so a graph with hubs of many thousand neighbours is slow.

```text
local_efficiency(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `local_efficiency` (Float64)

**NetworkX:** `nx.global_efficiency(U.subgraph(U[v])) at each node v; avg() is nx.local_efficiency(U)`

### coloring

A graph colouring: a color per node, numbered from 0, such that no edge joins two nodes of the same color, reading edges as undirected. Exams that share a student get different time slots, tasks that clash different workers. max(color) + 1 is the number of colors used, not always the fewest possible, which is hard to find. Greedy: the nodes are taken in the strategy's order, and each gets the smallest color no neighbour has yet. Parallel rows are one edge and self-loops are ignored; a node with no edge has color 0.

```text
coloring(graph, strategy => 'largest_first')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `strategy` | string | `'largest_first'` | `'largest_first'`, `'smallest_last'`, `'dsatur'` | 'largest_first' (most neighbours first), 'smallest_last' (the last node is one with the fewest neighbours, the one before it has the fewest among the rest, and so on; at most the largest core_number + 1 colors) or 'dsatur' (next, the node with the most distinct colors around it, then the most neighbours; often the fewest colors, and 2 on a bipartite graph). Ties go to the node first in the graph. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `color` (UInt32)

**NetworkX:** `nx.greedy_color(U, strategy=strategy) with self-loops removed ('dsatur': 'saturation_largest_first'; 'smallest_last' may break ties otherwise) (igraph: vertex_coloring_greedy; GDS: gds.k1coloring)`

### independent_set

A maximal independent set: true for nodes no two of which share an edge, chosen so that no other node could be added, reading edges as undirected. Which jobs can run at once? Nodes are taken fewest neighbours first, ties by node order, or with a seed in a random order, and each joins unless a neighbour has. It is not always the largest such set, which is hard to find. The nodes left out are a vertex cover: every edge has an end among them. Parallel rows are one edge and self-loops are ignored; a node with no edge is in the set.

```text
independent_set(graph, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seed` | integer or NULL | `NULL` | – | Take the nodes in a random order drawn from this seed; null takes those with the fewest neighbours first, which tends to give a larger set. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `independent_set` (Boolean)

**NetworkX:** `nx.maximal_independent_set(U, seed=seed), another such set (igraph: maximal_independent_vertex_sets, all of them)`

### fastrp

Node embeddings by fast random projection (FastRP, Chen et al. 2019; the algorithm of Neo4j GDS's gds.fastRP): a vector of `dimensions` floats per node, close in cosine similarity for nodes with similar neighbourhoods. Each node starts from a sparse random vector, and each iteration replaces it with the average of its neighbours'; the embedding is the weighted sum of the iterations, each scaled to length 1. A node with no neighbour in `direction` gets zeros. Compare embeddings of one call only: another seed or graph gives other axes.

```text
fastrp(graph, dimensions => 128, iteration_weights => [0.0, 1.0, 1.0], normalization_strength => 0.0, weight => NULL, direction => 'both', seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `dimensions` | integer | `128` | – | The length of each embedding. More keep the graph's structure more exactly, and take proportionally more time and memory. Must be between 1 and 4096. |
| `iteration_weights` | list of numbers | `[0.0, 1.0, 1.0]` | – | One weight per iteration, 1 to 16 of them: the first is that of the average over neighbours, the second over neighbours' neighbours, and so on; the list's length is the number of iterations. |
| `normalization_strength` | number | `0.0` | – | Scales each node's random vector by its degree to this power: below 0, high-degree neighbours count for less, above 0 for more. Must be between -5 and 5. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `direction` | string | `'both'` | `'out'`, `'in'`, `'both'` | Average over out-neighbours, in-neighbours, or both (the undirected view). |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row per node: `id` (the node), `embedding` (FixedSizeList(dimensions x Float32))

### weakly_connected_component

DuckPGQ's name for connected_components(<graph>, mode => 'weak'), with DuckPGQ's column name, componentid. Values are Ursa's: A component label per node: weak (ignoring direction) or strong.

```text
weakly_connected_component(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `componentid` (UInt32)

**NetworkX:** `nx.connected_components(U) (strong: nx.strongly_connected_components(G))`

**DuckPGQ:** `weakly_connected_component(graph, vertex_table, edge_table)` is DuckPGQ's call; it runs [`connected_components`](#connected_components) with DuckPGQ's column name.

### strongly_connected_component

DuckPGQ's name for connected_components(<graph>, mode => 'strong'), with DuckPGQ's column name, componentid. Values are Ursa's: A component label per node: weak (ignoring direction) or strong.

```text
strongly_connected_component(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `componentid` (UInt32)

**NetworkX:** `nx.connected_components(U) (strong: nx.strongly_connected_components(G))`

**DuckPGQ:** `strongly_connected_component(graph, vertex_table, edge_table)` is DuckPGQ's call; it runs [`connected_components`](#connected_components) with DuckPGQ's column name.

### local_clustering_coefficient

DuckPGQ's name for clustering_coefficient(<graph>), with DuckPGQ's column name, local_clustering_coefficient. Values are Ursa's: Local clustering coefficient, derived from the triangle counts. With a weight, the weighted form (Onnela et al.): each triangle counts by the cube root of the product of its three edge weights, each over the largest weight, so a node whose neighbours trade heavily with each other scores higher. A pair joined by several rows (or one each way) weighs its smallest. mode chooses a coefficient that respects direction instead.

```text
local_clustering_coefficient(graph, weight => NULL, mode => 'undirected')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `mode` | string | `'undirected'` | `'undirected'`, `'graphalytics'`, `'fagiolo'` | 'undirected' ignores direction. 'graphalytics', LDBC Graphalytics' LCC: of the ordered pairs of a node's neighbours, in or out, the share joined by an edge from the first to the second. 'fagiolo', NetworkX's on a DiGraph: the directed triangles through the node over the most its edges could close. The last two take no weight. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `local_clustering_coefficient` (Float64)

**NetworkX:** `nx.clustering(U) (weighted: nx.clustering(U, weight=w); mode => 'fagiolo': nx.clustering(G))`

**DuckPGQ:** `local_clustering_coefficient(graph, vertex_table, edge_table)` is DuckPGQ's call; it runs [`clustering_coefficient`](#clustering_coefficient) with DuckPGQ's column name.

## Statistics

[`density`](#density) · [`avg_path_length`](#avg_path_length) · [`diameter`](#diameter) · [`transitivity`](#transitivity) · [`assortativity`](#assortativity) · [`algebraic_connectivity`](#algebraic_connectivity) · [`efficiency`](#efficiency) · [`reciprocity`](#reciprocity) · [`trophic_incoherence`](#trophic_incoherence) · [`flow_hierarchy`](#flow_hierarchy) · [`global_reaching_centrality`](#global_reaching_centrality) · [`describe`](#describe)

### density

Edges present over edges possible.

```text
density(graph, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row: `density` (Float64)

**NetworkX:** `nx.density(G) on a simple graph (both: nx.density(U))`

### avg_path_length

Mean shortest-path length over reachable ordered pairs.

```text
avg_path_length(graph, sample => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `sample` | number or NULL | `NULL` | – | Estimate from this fraction of the sources; null is exact. Must be above 0 and at most 1. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row: `avg_path_length` (Float64)

**NetworkX:** `nx.average_shortest_path_length(U) on a connected graph (both)`

### diameter

The longest shortest path over reachable ordered pairs. Exact by default when that takes at most 2^30 node and edge visits (every graph of up to 4,096 nodes and 258,000 edges); above that, a lower bound from 128 sources, with a notice. approximate => false is always exact, at the cost of a search from every node; approximate => true is always the bound.

```text
diameter(graph, approximate => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `approximate` | boolean or NULL | `NULL` | – | NULL (the default): exact when the graph is small enough, otherwise a lower bound, with a notice; false: always exact; true: always a lower bound from a bounded sample of sources, which may be below the true diameter. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row: `diameter` (Int64)

**NetworkX:** `nx.diameter(U) on a connected graph (both)`

### transitivity

The global clustering coefficient and the triangle count, reading edges as undirected: transitivity is three times the triangles over the connected triples (paths of two edges), 0 with no triangle; triangles counts each triangle once.

```text
transitivity(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row: `transitivity` (Float64), `triangles` (Int64)

**NetworkX:** `nx.transitivity(U) and sum(nx.triangles(U).values()) // 3`

### assortativity

Whether nodes link to nodes like themselves, from -1 to 1. On its own, by degree: the correlation of the degrees at the two ends of an edge. Positive when hubs link to hubs (social networks), negative when hubs link to small nodes (route and technological networks). Given a value per node (values or attribute), by that value: for numbers the correlation of the two ends' values, for categories (a country, a club) Newman's coefficient, 1 when every edge is inside a category and 0 when as many are as chance would put there. An edge with an end that has no value is left out, and a notice says how many were. 'out' pairs each row's source (its out-degree) with its target (its in-degree); 'both' reads the graph as undirected. NULL when undefined: no edge, or every end of the same degree or value.

```text
assortativity(graph, direction => 'out', kind => 'auto', values => NULL, attribute => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `direction` | string | `'out'` | `'out'`, `'both'` | 'out': source out-degree (or value) against target in-degree (or value); 'both': the undirected view. |
| `kind` | string | `'auto'` | `'auto'`, `'numeric'`, `'categorical'` | What the node values are: 'numeric', 'categorical', or 'auto', numeric for a column of numbers and categorical for any other. Numbers that name a category (a department code) need 'categorical'. |
| `values` | query | `NULL` | – | A query of two columns, node ids then values: what to compare across each edge in place of the degrees, a number or a category (see kind). Give this or attribute. |
| `attribute` | expression | `NULL` | – | An expression over the graph's node table, each node's value; as values. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'both'`

**Returns:** One row: `assortativity` (Float64, may be NULL)

**NetworkX:** `nx.degree_assortativity_coefficient(G) with no repeated row (both: nx.degree_assortativity_coefficient(U)); with values, nx.numeric_assortativity_coefficient(G, attribute) or nx.attribute_assortativity_coefficient(G, attribute)`

### algebraic_connectivity

How well the graph holds together: the second-smallest eigenvalue of its Laplacian L = D - A. 0 exactly when the graph is not connected, small when a few edges hold two large parts together, the number of nodes on a complete graph. Reads edges as undirected; the rows between two nodes, either way, add up, and self-loops do not count. fiedler is its eigenvector. Found by iteration (LOBPCG), which stops once the residual |Lx - ax| is at most tol times the eigenvalue a; a notice says so if max_iter comes first, and the value is then too large. NULL for a graph of fewer than two nodes.

```text
algebraic_connectivity(graph, weight => NULL, max_iter => 1000, tol => 1e-6, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `max_iter` | integer | `1000` | – | Iteration cap; a run that reaches it before converging says so in a notice. Must be at least 1. |
| `tol` | number | `1e-6` | – | Converged once the residual \|Lx - ax\| of the unit vector x is at most tol times the eigenvalue a. Must be at least 0. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row: `algebraic_connectivity` (Float64, may be NULL)

**NetworkX:** `nx.algebraic_connectivity(nx.MultiGraph(rows), weight=w)`

### efficiency

Global efficiency: the mean of 1 / (shortest-path length) over every ordered pair of distinct nodes, an unreachable pair counting 0. 1 on a complete graph, 0 with no edge. Unlike avg_path_length it is defined on a graph in pieces, so it measures what a closure costs: compare it with exclude => and without.

```text
efficiency(graph, sample => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `sample` | number or NULL | `NULL` | – | Estimate from this fraction of the sources; null is exact. Must be above 0 and at most 1. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row: `efficiency` (Float64)

**NetworkX:** `nx.global_efficiency(U) (both)`

### reciprocity

The share of the edges whose reverse is an edge too: 1 when every link is returned, 0 when none is. An edge and its reverse both count, so of three edges with one pair among them it is 2/3. Parallel rows are one edge, and self-loops are left out. NULL with no edge. For each node, use node_reciprocity(); for the pairs behind the number, dyad_census().

```text
reciprocity(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row: `reciprocity` (Float64, may be NULL)

**NetworkX:** `nx.overall_reciprocity(G) without self-loops`

### trophic_incoherence

How far a directed graph is from clean layers: the standard deviation, over its edges, of how many trophic levels an edge climbs. 0 when every edge climbs exactly one. Self-loops are left out before the levels are found; every other row counts once, its weight affecting only the levels. NULL when no edge is left, and, with a notice, when a node has no level (see trophic_level).

```text
trophic_incoherence(graph, weight => NULL, max_iter => 1000, tol => 1e-12)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `max_iter` | integer | `1000` | – | Iteration cap for each strongly connected group of nodes; a run that reaches it before converging says so in a notice. A graph without cycles takes none. Must be at least 1. |
| `tol` | number | `1e-12` | – | Converged once every level is within tol times the largest level of the exact one, or as near as rounding allows. Must be at least 0. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row: `trophic_incoherence` (Float64, may be NULL)

**NetworkX:** `nx.trophic_incoherence_parameter(G, weight=w, cannibalism=False) with no repeated row`

### flow_hierarchy

The share of the edges, or of their weight, that are on no cycle: 1 for a graph without cycles, 0 when every edge is on one. An edge is on a cycle when its two ends are in one strongly connected component, so a self-loop is, and parallel rows count each time. NULL when the graph has no edge, or none with a weight above 0.

```text
flow_hierarchy(graph, weight => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge; null is unweighted. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row: `flow_hierarchy` (Float64, may be NULL)

**NetworkX:** `nx.flow_hierarchy(G, weight=w), G an nx.MultiDiGraph if rows repeat`

### global_reaching_centrality

How unequal the nodes are in what they reach (Mones et al. 2012): the sum, over the nodes, of how far each one's reaching_centrality is below the largest, over the number of other nodes. 1 for a star whose centre points at every other node, 0 when all reach as many. Its cost and its sample are reaching_centrality's.

```text
global_reaching_centrality(graph, sample => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `sample` | number or NULL | `NULL` | – | Estimate from which of this fraction of the nodes, evenly spaced, a node reaches; 1 is always exact. NULL (the default) is exact, but on a graph so large that it could take minutes an estimate from 4,096 nodes, with a notice. Must be above 0 and at most 1. |
| `direction` | string | `'out'` | `'out'`, `'in'` | 'out' for the nodes a node reaches, 'in' for the nodes that reach it. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`

**Returns:** One row: `global_reaching_centrality` (Float64)

**NetworkX:** `nx.global_reaching_centrality(G) (in: on G.reverse())`

### describe

A one-row summary: nodes, edges, density, mean degree, components.

```text
describe(graph, full => true, direction => 'out', nodes => 'all')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `full` | boolean | `true` | – | Count the weak components. false leaves n_components null, which saves the count on a very large graph. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `nodes` | string | `'all'` | `'all'`, `'touched'` | Describe every node, or only those at an end of a kept edge. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** One row: `n_nodes` (Int64), `n_edges` (Int64), `density` (Float64), `avg_degree` (Float64), `n_components` (Int64, may be NULL), `n_dropped_edges` (Int64), `result_cache_bytes` (Int64)

**NetworkX:** `U.number_of_edges(), nx.density(U) and the mean degree (both)`

## Neighbour aggregation

[`neighbors_agg`](#neighbors_agg)

### neighbors_agg

A node attribute aggregated over each node's neighbours.

```text
neighbors_agg(graph, values => NULL, direction => 'out', attribute => NULL, agg => 'mean')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `values` | query | `NULL` | – | A query of two columns, node ids then values: the value of each node. Give this or attribute. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `attribute` | expression | `NULL` | – | An expression over the graph's node table, the value of each node. Give this or values. |
| `agg` | string | `'mean'` | `'mean'`, `'sum'`, `'min'`, `'max'`, `'count'`, `'n_unique'` | The aggregation; mean and sum need numbers, and min and max take numbers, strings, dates or times. count and n_unique return integers. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `neighbors_agg` (Float64; UInt32 for count and n_unique; the values' type for min and max of strings, dates or times, may be NULL)

## Layouts

[`layout_fa2`](#layout_fa2) · [`layout_fr`](#layout_fr)

### layout_fa2

ForceAtlas2 force-directed layout, coarse to fine by default: a coarsened graph first, then each finer level from its shape, in far fewer iterations of the graph itself. Positions are the same bits on any thread count.

```text
layout_fa2(graph, multilevel => true, iterations => NULL, k => 1.0, gravity => 1.0, strong_gravity => false, lin_log => false, theta => NULL, jitter_tolerance => 1.0, compact => false, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `multilevel` | boolean | `true` | – | Lay out coarse to fine; false runs flat ForceAtlas2. |
| `iterations` | integer or NULL | `NULL` | – | Flat: iterations to run (null is 300). Coarse to fine: iterations of the graph itself, coarser levels more (null schedules them by the graph's size). |
| `k` | number | `1.0` | – | Repulsion strength; scales the drawing rather than changing its shape. Must be above 0. |
| `gravity` | number | `1.0` | – | Pull toward the origin, which keeps components in one picture. Must be at least 0. |
| `strong_gravity` | boolean | `false` | – | Gravity grows with distance, pulling a sprawling periphery in. |
| `lin_log` | boolean | `false` | – | LinLog attraction, ln(1 + d), for more distinct clusters; the same on one machine, not bit-identical across platforms. |
| `theta` | number or NULL | `NULL` | – | Barnes-Hut opening angle, smaller more exact and slower; null is 1.0 coarse to fine, 0.5 flat. Must be at least 0. |
| `jitter_tolerance` | number | `1.0` | – | Swinging tolerated before the step size is cut; larger converges faster and shakes more. Must be above 0. |
| `compact` | boolean | `false` | – | Draw in what lies far out, as the graph view's live drawing does: every node keeps its direction from the middle. A graph of under 200 nodes stays as it is. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `x` (Float32), `y` (Float32)

### layout_fr

Fruchterman-Reingold force-directed layout.

```text
layout_fr(graph, iterations => 300, k => 1.0, gravity => 0.02, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `iterations` | integer | `300` | – | Simulation steps. |
| `k` | number | `1.0` | – | Ideal edge length; sets the units of the positions. Must be above 0. |
| `gravity` | number | `0.02` | – | Pull toward the origin, which keeps components together. Must be at least 0. |
| `seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

**Returns:** One row per node: `id` (the node), `x` (Float32), `y` (Float32)

## Traversals

[`hop`](#hop) · [`shortest_path`](#shortest_path) · [`distances`](#distances) · [`random_walk`](#random_walk) · [`induced_edges`](#induced_edges) · [`max_flow`](#max_flow) · [`max_flow_edges`](#max_flow_edges) · [`min_cut`](#min_cut) · [`node_connectivity`](#node_connectivity) · [`min_node_cut`](#min_node_cut) · [`global_min_cut`](#global_min_cut) · [`personalized_pagerank`](#personalized_pagerank) · [`topological_sort`](#topological_sort) · [`find_cycle`](#find_cycle) · [`longest_path`](#longest_path) · [`node_similarity`](#node_similarity) · [`k_shortest_paths`](#k_shortest_paths) · [`all_shortest_paths`](#all_shortest_paths) · [`bipartite_projection`](#bipartite_projection) · [`bipartite_sets`](#bipartite_sets) · [`max_matching`](#max_matching) · [`modularity`](#modularity) · [`community_stats`](#community_stats) · [`mixing_matrix`](#mixing_matrix) · [`rich_club`](#rich_club) · [`dyad_census`](#dyad_census) · [`triad_census`](#triad_census) · [`betweenness_subset`](#betweenness_subset) · [`edge_betweenness_subset`](#edge_betweenness_subset) · [`group_betweenness`](#group_betweenness) · [`maximal_cliques`](#maximal_cliques) · [`rewire`](#rewire) · [`temporal_reach`](#temporal_reach) · [`earliest_arrival`](#earliest_arrival) · [`cascade`](#cascade) · [`cascade_size`](#cascade_size) · [`sir`](#sir) · [`influence_maximization`](#influence_maximization) · [`voterank`](#voterank) · [`closeness_top_k`](#closeness_top_k) · [`harmonic_top_k`](#harmonic_top_k) · [`brokerage_roles`](#brokerage_roles)

### hop

The nodes within steps of each seed: one (seed, id, distance) row per seed and node reached, distance the fewest steps from the seed to it. A seed is not its own row, and a repeated seed counts once. With per_seed => false the seeds act as one source, in one search however many they are: one row per node reached, distance the fewest steps from any seed and seed the nearest one (of several, the first in the graph's node order); no seed is a row, not even one another seed reaches. The rows come in no particular order; use ORDER BY for one.

```text
hop(graph, seeds => …, steps => 1, direction => 'out', per_seed => true)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `required` | – | The nodes to start from: a list, a query of one column, or one id. |
| `steps` | integer | `1` | – | How many steps to take. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `per_seed` | boolean | `true` | – | Whether each seed is searched from on its own; false reads the seeds as one source, one row per node reached. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `seed` (Int64 or Utf8), `id` (Int64 or Utf8), `distance` (Int64)

**NetworkX:** `nx.single_source_shortest_path_length(G, seed, cutoff=steps), the seed left out (in: on G.reverse(); both: on U); per_seed => false: nx.multi_source_dijkstra_path_length(G, seeds, cutoff=steps, weight=None), the seeds left out`

### shortest_path

One shortest path from source to target: one row per edge, in order, with its 0-based position (step) and the cost from source to its end. No path, no rows; nor when source is target, as a path of no edges has no edge rows (to ask whether a path exists, use GRAPH_TABLE and path_length(p)).

```text
shortest_path(graph, source => …, target => …, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node id | `required` | – | The node the path starts at: an id, or a query of one value. |
| `target` | node id | `required` | – | The node the path ends at: an id, or a query of one value. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge for the least-cost path; null is the fewest edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `step` (Int64), `cost` (Float64)

**NetworkX:** `nx.shortest_path(G, source, target) (weighted: nx.dijkstra_path(G, source, target, weight=...))`

### distances

The distance from source to every node it reaches: one (id, distance, hops, predecessor) row per node, the source included at distance 0. distance is the least total weight of a path, or without a weight its number of edges; hops is the number of edges on the path chosen and predecessor the node before the last (NULL for the source). Of several shortest paths, the one of fewest edges, then the one whose predecessor comes first in the graph's node order. Several sources act as one: each is a row at distance 0 and every other node is measured from the nearest, which its predecessors lead back to. A node not reached, or farther than max_distance, has no row. Rows are ordered by distance, then hops.

```text
distances(graph, source => …, weight => NULL, direction => 'out', max_distance => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The node to measure from: an id, or several (a list or a query of one column) read as one source, each node measured from the nearest. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, summed along a path; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `max_distance` | number or NULL | `NULL` | – | The farthest distance to return, inclusive; null is no limit. Must be at least 0. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `id` (Int64 or Utf8), `distance` (Float64), `hops` (Int64), `predecessor` (Int64 or Utf8, may be NULL)

**NetworkX:** `nx.single_source_dijkstra_path_length(G, source, cutoff=max_distance, weight=...) (unweighted: nx.single_source_shortest_path_length; several sources: nx.multi_source_dijkstra_path_length)`

### random_walk

Random walks from each seed: one (walk_id, step, id, start) row per step, step 0 the seed and start the seed its walk began at. A repeated seed counts once: walks_per_node is how many walks start at each. Each step follows one of the node's edges, an out-edge unless direction says otherwise, all as likely, or with a weight in proportion to it; parallel edges add up and an edge of weight 0 is never taken. return_factor and in_out_factor are node2vec's p and q: from node v, reached from t, a step to x weighs the edge's weight times 1 / return_factor if x is t, 1 if x is a neighbour of t (one the walk could step to from t: t -> x for 'out', x -> t for 'in', either for 'both', whatever its weight), and 1 / in_out_factor otherwise. With restart, each step jumps back to the seed with that probability instead: a row like any other, whose id is the seed, after which the walk has no previous node. A walk stops early at a node with no edge to follow. For GDS's gds.randomWalk, igraph's random_walk(weights=, mode=) and node2vec.

```text
random_walk(graph, seeds => …, steps => …, walks_per_node => 1, random_seed => NULL, weight => NULL, direction => 'out', return_factor => 1.0, in_out_factor => 1.0, restart => 0.0)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `required` | – | The nodes to start walks at: a list, a query of one column, or one id. |
| `steps` | integer | `required` | – | How many steps each walk takes at most. |
| `walks_per_node` | integer | `1` | – | How many walks start at each seed. |
| `random_seed` | integer or NULL | `NULL` | – | Seed for the deterministic random stream; null is a fixed default. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge: a step takes an edge with probability in proportion to it; null makes every edge as likely. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `return_factor` | number | `1.0` | – | node2vec's p: above 1, a walk steps straight back to the node it came from less often; below 1, more often. Must be above 0. |
| `in_out_factor` | number | `1.0` | – | node2vec's q: above 1, a walk stays nearer the node it came from; below 1, it moves away, to nodes that are not its neighbours, more often. Must be above 0. |
| `restart` | number | `0.0` | – | Probability that a step jumps back to the walk's seed instead of following an edge. Must be at least 0 and below 1. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `walk_id` (Int64), `step` (Int64), `id` (Int64 or Utf8), `start` (Int64 or Utf8)

### induced_edges

The graph's edges whose two ends are both in nodes: one (src, dst, edge) row per edge, in the direction the graph stores it, edge its row in the edge table. Read from the index, in time proportional to the nodes' degrees. Parallel edges are separate rows; rows are ordered by edge.

```text
induced_edges(graph, nodes => …)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `nodes` | node ids | `required` | – | The nodes whose edges to return: a list, a query of one column, or one id. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64)

**NetworkX:** `G.subgraph(nodes).edges()`

### max_flow

The maximum flow from source to target: one row, max_flow, the most that can be sent when every edge carries at most its capacity. Without a capacity each edge carries 1, so the flow is the number of paths that share no edge. Parallel edges add their capacities; a self-loop carries nothing. min_cut gives the edges that limit it, max_flow_edges the flow on each edge. With direction 'both' an edge carries up to its capacity either way. No row if source or target is not in the graph. Several sources or targets act as one: the flow may leave any source and reach any target. With max_steps, only paths of at most that many edges carry flow (1: direct edges; 2: also through one other node; 3: through two). From 4 on that is a linear program, solved exactly, and the flow can be a fraction when every capacity is whole; one too large to solve is an error.

```text
max_flow(graph, source => …, target => …, capacity => NULL, direction => 'out', max_steps => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The node the flow leaves: an id, or several (a list or a query of one column), any of which the flow may leave. |
| `target` | node ids | `required` | – | The node the flow reaches: an id, or several (a list or a query of one column), any of which the flow may reach. None may be a source. |
| `capacity` | expression | `NULL` | – | A non-negative capacity per edge; null is 1 per edge. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `max_steps` | integer or NULL | `NULL` | – | Only paths of at most this many edges carry flow: 1 is the direct edges, 2 adds the paths through one other node (nonstop and one-stop), 3 those through two (two-stop), and so on; min_cut takes at most 3. Null, the default, allows any length, and so does a limit of the number of nodes less 1 or more. Must be at least 1. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `max_flow` (Float64)

**NetworkX:** `nx.maximum_flow_value(G, source, target, capacity=...) (both: on U, a row each way between two nodes adding up)`

### max_flow_edges

A maximum flow from source to target, edge by edge: one (src, dst, edge, capacity, flow) row per edge that carries flow, edge its row in the edge table, ordered by edge. src and dst are the edge's ends the way the flow runs: as stored for direction 'out', reversed for 'in', and for 'both' whichever way the edge's net flow goes. Each flow is above 0 and at most the capacity; what enters a node leaves it, except at source and target; the flows out of source sum to max_flow. No edge carries flow both ways and no cycle of edges carries flow, so every row is on a route from source to target. Many flows are maximum; this is one, the same every run. Takes several sources or targets and max_steps as max_flow does; within max_steps, each path's edges carry its flow, filled in edge order. From max_steps => 4 on, flows can be fractions, a cycle can carry flow, and for 'both' an edge used each way is two rows, together within its capacity.

```text
max_flow_edges(graph, source => …, target => …, capacity => NULL, direction => 'out', max_steps => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The node the flow leaves: an id, or several (a list or a query of one column), any of which the flow may leave. |
| `target` | node ids | `required` | – | The node the flow reaches: an id, or several (a list or a query of one column), any of which the flow may reach. None may be a source. |
| `capacity` | expression | `NULL` | – | A non-negative capacity per edge; null is 1 per edge. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `max_steps` | integer or NULL | `NULL` | – | Only paths of at most this many edges carry flow: 1 is the direct edges, 2 adds the paths through one other node (nonstop and one-stop), 3 those through two (two-stop), and so on; min_cut takes at most 3. Null, the default, allows any length, and so does a limit of the number of nodes less 1 or more. Must be at least 1. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `capacity` (Float64), `flow` (Float64)

**NetworkX:** `nx.maximum_flow(G, source, target, capacity=...)[1]: its positive entries (the flow is maximum, the split among edges may differ)`

### min_cut

A minimum cut between source and target: the edges whose removal leaves no path from source to target, of least total capacity. One (src, dst, edge, capacity) row per edge, in the direction the graph stores it, edge its row in the edge table; rows are ordered by edge, and their capacities sum to max_flow. Of the minimum cuts, the one nearest the target, as NetworkX picks it: its edges enter the nodes that still reach the target once the maximum flow is sent. Edges of capacity 0 that cross it are rows too. Takes several sources or targets and max_steps as max_flow does; within max_steps => 2, the cut is the direct edges and, for each node in between, the edges on its lighter side (the side nearer the target on a tie); within 3, the cut nearest the target of the flow over paths of at most three edges. From 4 on the edges that break every such path are a different, NP-hard problem: an error.

```text
min_cut(graph, source => …, target => …, capacity => NULL, direction => 'out', max_steps => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The node the flow leaves: an id, or several (a list or a query of one column), any of which the flow may leave. |
| `target` | node ids | `required` | – | The node the flow reaches: an id, or several (a list or a query of one column), any of which the flow may reach. None may be a source. |
| `capacity` | expression | `NULL` | – | A non-negative capacity per edge; null is 1 per edge. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `max_steps` | integer or NULL | `NULL` | – | Only paths of at most this many edges carry flow: 1 is the direct edges, 2 adds the paths through one other node (nonstop and one-stop), 3 those through two (two-stop), and so on; min_cut takes at most 3. Null, the default, allows any length, and so does a limit of the number of nodes less 1 or more. Must be at least 1. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `capacity` (Float64)

**NetworkX:** `nx.minimum_cut(G, source, target, capacity=...): the edges from its first set to its second`

### node_connectivity

How many nodes must go to cut source off from target: one row, node_connectivity, the fewest nodes other than source and target whose removal leaves no path from source to target. It is also the number of paths from source to target that share no node in between, as max_flow without a capacity is the number that share no edge; min_node_cut gives the nodes. 0 if there is no path. Takes several sources or targets, which act as one: the cut separates every source from every target. An edge from a source straight to a target is an error, as no node is in between. No row if source or target is not in the graph.

```text
node_connectivity(graph, source => …, target => …, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The node to cut off: an id, or several (a list or a query of one column). |
| `target` | node ids | `required` | – | The node to cut it off from: an id, or several (a list or a query of one column). None may be a source. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `node_connectivity` (Int64)

**NetworkX:** `nx.node_connectivity(G, source, target) where no edge joins them (both: on U)`

### min_node_cut

A minimum node cut between source and target: the fewest nodes, other than source and target, whose removal leaves no path from source to target. One (id) row per node, in the graph's node order; as many as node_connectivity, and none if there is no path. Of the minimum cuts, the one nearest the target, as for min_cut. Takes several sources or targets, which act as one: the cut separates every source from every target, and none of them is in it. An edge from a source straight to a target is an error, as no node is in between.

```text
min_node_cut(graph, source => …, target => …, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The node to cut off: an id, or several (a list or a query of one column). |
| `target` | node ids | `required` | – | The node to cut it off from: an id, or several (a list or a query of one column). None may be a source. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `id` (Int64 or Utf8)

**NetworkX:** `nx.minimum_node_cut(G, source, target): the same size, which nodes may differ (both: on U; empty where an edge joins them)`

### global_min_cut

The minimum cut of the whole graph, reading edges as undirected: the lightest set of edges whose removal splits it in two (Stoer-Wagner). One (id, side, cut_weight) row per node, in the graph's node order: side is 0 for the first node and the nodes on its side, 1 for the others, and cut_weight, the same in every row, the total weight of the edges between the sides. Without a weight that is their number, the graph's edge connectivity: how many edges must fail before it falls apart. Every row is an edge, so parallel and reciprocal rows add up, as in min_cut with direction 'both'; a self-loop is in no cut. A graph in several components has a cut of 0, the first node's component against the rest. Several cuts can be minimum; this is one, the same every run. A graph of one node has no cut: cut_weight is NULL. A very large graph with no lightly connected part can take too long, and is an error.

```text
global_min_cut(graph, weight => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge: what cutting it costs; null is 1 per edge. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `id` (Int64 or Utf8), `side` (Int64), `cut_weight` (Float64, may be NULL)

**NetworkX:** `nx.stoer_wagner(U, weight=...), each edge of U weighing the sum of the rows between its ends: the same weight, the sides may differ (NetworkX raises on a graph in several components)`

### personalized_pagerank

PageRank whose random jumps land only on the seeds: one (id, personalized_pagerank) row per node, in the graph's node order, the scores summing to 1. A node's score is how much of a random walk from the seeds ends up there, so it ranks the nodes by how close they are to the seeds in the network: the airports most in reach of Denver, the accounts nearest a set of known ones. Each seed weighs the same, a repeated one once, unless seeds is a query of two columns, ids then weights: the jumps then land on each seed in proportion to its weight. A dangling node's score goes back to the seeds, shared the same way. With a weight, an edge carries its share of its source's out-strength. 'both' reads the graph as undirected (a pair joined by several rows weighs the least of them). Stops once an iteration changes the scores by less than tol in total, or at max_iter with a notice. Seeds not in the graph give every node 0. With per_seed => true each seed is a run of its own, as if it were the only one: a seed column comes first, and there is one row per seed and node, the seeds in the order given and each one's scores summing to 1.

```text
personalized_pagerank(graph, seeds => …, damping => 0.85, max_iter => 100, tol => 1e-6, weight => NULL, direction => 'out', per_seed => false)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `required` | – | The nodes the walk restarts from: a list, a query of one column, or one id; or a query of two columns, node ids then a non-negative weight for each, such as (SELECT id, weight FROM ...). A repeated seed's weights add up. |
| `damping` | number | `0.85` | – | Probability of following an edge rather than jumping back to a seed. Must be between 0 and 1. |
| `max_iter` | integer | `100` | – | Iteration cap; a run that reaches it before converging says so in a notice. Must be at least 1. |
| `tol` | number | `1e-6` | – | Converged once an iteration changes the scores by less than tol in total (L1), as pagerank's tol. 0 runs max_iter iterations, without a notice. Must be at least 0. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge: an edge's share of its source's score is its share of the source's out-strength; null counts each edge once. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `per_seed` | boolean | `false` | – | Whether each seed has a result of its own, the one it has as the only seed; the columns are then seed, id and personalized_pagerank, with a row for every node for each seed. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `seed` (Int64 or Utf8, only with per_seed => true), `id` (Int64 or Utf8), `personalized_pagerank` (Float64)

**NetworkX:** `nx.pagerank(G, alpha=damping, personalization={s: 1 for s in seeds}, max_iter=max_iter, tol=tol / n, weight=...) (in: on G.reverse(); both: on U; weighted seeds: personalization={s: w for s, w in seeds})`

### topological_sort

The nodes of a directed acyclic graph in dependency order: one (id, position, layer) row per node, ordered by position (from 0), every edge running from an earlier node to a later one. layer is 0 for a node no edge enters, else one more than the largest layer among the nodes with an edge into it, so the nodes of a layer do not depend on each other. Nodes go by layer, then by the graph's node order. With direction 'in' edges are read as 'depends on': an edge's destination comes before its source. A graph with a cycle, a self-loop included, has no such order and is an error; find_cycle gives a cycle.

```text
topological_sort(graph, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `direction` | string | `'out'` | `'out'`, `'in'` | 'out': an edge's source comes before its destination (source is needed by destination). 'in': its destination comes first (source depends on destination). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`

**Returns:** `id` (Int64 or Utf8), `position` (Int64), `layer` (Int64)

**NetworkX:** `nx.topological_generations(G): layer; nx.topological_sort(G) is a valid order too, ties aside (in: on G.reverse())`

### find_cycle

One cycle of directed edges: one (src, dst, edge, step) row per edge, in order, each edge starting where the one before ends and the last ending where the first starts; edge is its row in the edge table and step its 0-based position. No rows if the graph has none, that is, if it is a directed acyclic graph. A self-loop is a cycle of one edge, and a -> b with b -> a one of two. A graph can have many cycles; this is one, the same every run, and no shorter one passes through the node it starts at. With a source, only a cycle source reaches: through source itself if there is one.

```text
find_cycle(graph, source => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node id | `NULL` | – | Look only for a cycle that can be reached from this node: an id, or a query of one value. Null looks in the whole graph. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `step` (Int64)

**NetworkX:** `nx.find_cycle(G, source) (a cycle, not always the same one; NetworkX raises NetworkXNoCycle where this has no rows); no rows: nx.is_directed_acyclic_graph(G)`

### longest_path

The longest path of a directed acyclic graph (its critical path): one row per edge, in order, with its 0-based position (step) and the cost from the path's start to its end, as shortest_path's. The longest is the one of greatest total weight, or without a weight of the most edges. Of several, one of the most edges, then the one whose end, and each predecessor back from it, comes first in the graph's node order. Of parallel edges the heaviest counts. No rows if the graph has no edges. With direction 'in' the path runs against the edges. A graph with a cycle is an error; find_cycle gives a cycle.

```text
longest_path(graph, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `weight` | expression | `NULL` | – | A non-negative weight per edge, summed along a path; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'` | 'out': an edge's source comes before its destination (source is needed by destination). 'in': its destination comes first (source depends on destination). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `step` (Int64), `cost` (Float64)

**NetworkX:** `nx.dag_longest_path(G, weight=...) (unweighted: weight=None); the last cost is nx.dag_longest_path_length`

### node_similarity

How alike two nodes are by the neighbours they share: one (id, other, similarity, shared) row per pair, shared the number of neighbours in common. For each node (or each of seeds) the others it shares a neighbour with, the most similar first, ties in the graph's node order; or with pairs, one row per pair given, whatever it scores. metric is the score: 'jaccard' (shared over the neighbours of either), 'overlap' (over the fewer neighbours of the two), 'cosine' (over the square root of the product of the two numbers of neighbours), 'common_neighbors' (shared itself), 'adamic_adar' and 'resource_allocation' (the sum over the shared neighbours of 1 / ln(degree) and of 1 / degree, the degree being the number of nodes that have it as a neighbour), or 'preferential_attachment' (the product of the two numbers of neighbours). Two nodes without neighbours score 0. A neighbour counts once however many rows join it, and a self-loop is none. Every pair can be a row, so a call needs top_k, a min_similarity above 0, seeds or pairs. A pair is a row from each of its ends.

```text
node_similarity(graph, seeds => NULL, pairs => NULL, metric => 'jaccard', top_k => NULL, min_similarity => NULL, degree_cutoff => NULL, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `NULL` | – | The nodes to find similar nodes for: a list, a query of one column, or one id; null is every node. |
| `pairs` | query | `NULL` | – | The pairs to score: a query of two columns of node ids. Not with seeds, top_k, min_similarity or degree_cutoff. |
| `metric` | string | `'jaccard'` | `'jaccard'`, `'overlap'`, `'cosine'`, `'common_neighbors'`, `'adamic_adar'`, `'resource_allocation'`, `'preferential_attachment'` | The score. |
| `top_k` | integer or NULL | `NULL` | – | At most this many others per node, the most similar first; null is no limit. Must be at least 1. |
| `min_similarity` | number or NULL | `NULL` | – | Only pairs that score at least this; null is every pair that scores above 0. Must be at least 0. |
| `degree_cutoff` | integer or NULL | `NULL` | – | Leave out the pairs that share only hubs, neighbours that more than this many nodes have, and save the time spent on them. The other pairs keep their full score. Null cuts none. Must be at least 1. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, for 'jaccard' (the lesser weights over the greater), 'overlap' and 'cosine'; null counts each neighbour once. Parallel rows add up; for 'both' the least of a pair's rows counts. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Compare the nodes by the nodes they point to, by the nodes that point to them, or by both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `id` (Int64 or Utf8), `other` (Int64 or Utf8), `similarity` (Float64), `shared` (Int64)

**NetworkX:** `nx.jaccard_coefficient(U, pairs), nx.adamic_adar_index, nx.resource_allocation_index, nx.preferential_attachment and len(nx.common_neighbors(U, a, b)) (both; NetworkX has no directed form)`

### k_shortest_paths

The k shortest paths from source to target that repeat no node, best first: one row per edge, path the path's 0-based rank, step the edge's 0-based position on it and cost the cost from source to the edge's end, as shortest_path's. Rows are ordered by path, then step. The shortest is the one of least total weight, or without a weight of the fewest edges; of equal ones, the one of fewest edges, then the one whose nodes come first in the graph's node order, compared from the source on. A path is its nodes: parallel edges are one step, at the least of their weights. Fewer than k paths if there are fewer; no rows if there is none, or if source is target.

```text
k_shortest_paths(graph, source => …, target => …, k => 3, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node id | `required` | – | The node the paths start at: an id, or a query of one value. |
| `target` | node id | `required` | – | The node the paths end at: an id, or a query of one value. |
| `k` | integer | `3` | – | How many paths to return, at most. Must be at least 1. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, summed along a path; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `path` (Int64), `step` (Int64), `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `cost` (Float64)

**NetworkX:** `itertools.islice(nx.shortest_simple_paths(G, source, target, weight=...), k) (in: on G.reverse(); both: on U; equal paths may come in another order)`

### all_shortest_paths

Every shortest path from source to target: all those of the least total weight, or without a weight of the fewest edges, in k_shortest_paths' rows and order; count(DISTINCT path) is how many there are. Weights are summed from the source on, and two paths are equally short when their sums are exactly equal as floating-point numbers. There can be very many: at max_paths it stops, with a notice that says how many there are. No rows if there is no path, or if source is target.

```text
all_shortest_paths(graph, source => …, target => …, weight => NULL, direction => 'out', max_paths => 1000)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node id | `required` | – | The node the paths start at: an id, or a query of one value. |
| `target` | node id | `required` | – | The node the paths end at: an id, or a query of one value. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, summed along a path; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `max_paths` | integer | `1000` | – | The most paths to return; a result that leaves some out says so in a notice. Must be at least 1. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `path` (Int64), `step` (Int64), `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `cost` (Float64)

**NetworkX:** `nx.all_shortest_paths(G, source, target, weight=...) (in: on G.reverse(); both: on U)`

### bipartite_projection

A two-mode graph (authors and papers, customers and products) projected onto one side: one (src, dst, weight, shared) row per pair of nodes that share a neighbour, shared the number they share, so the result is an edge table to create a graph over. direction chooses the side: for edges stored left -> right, 'out' joins the sources that point to the same destination (the left side) and 'in' the destinations the same source points to (the right side). In a graph whose edges go between two vertex tables, naming one of them chooses it: bipartite_projection(<graph>, <vertex table>, <edge table>). metric is the weight: 'count' (shared itself), 'jaccard' (shared over the neighbours of either), 'overlap' (over the fewer neighbours of the two) or 'newman' (the sum over the shared neighbours of 1 / (degree - 1), so a paper by many authors ties each pair of them less). Each pair is one row, src before dst in the graph's node order, ordered by src, then dst. A neighbour of degree d makes d * (d - 1) / 2 pairs, so on a graph with hubs set min_shared or degree_cutoff. A neighbour counts once however many rows join it, and a self-loop is none.

```text
bipartite_projection(graph, metric => 'count', min_shared => 1, degree_cutoff => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `metric` | string | `'count'` | `'count'`, `'jaccard'`, `'overlap'`, `'newman'` | The weight of a pair. |
| `min_shared` | integer | `1` | – | Only pairs that share at least this many neighbours. Must be at least 1. |
| `degree_cutoff` | integer or NULL | `NULL` | – | Leave out the pairs that share only hubs, neighbours joined to more than this many nodes, and save the time spent on them. The other pairs keep their full weight. Null cuts none. Must be at least 1. |
| `direction` | string | `'out'` | `'out'`, `'in'` | 'out' joins the nodes that point to the same node (the sources' side); 'in' those the same node points to (the destinations' side). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `weight` (Float64), `shared` (Int64)

**NetworkX:** `nx.bipartite.weighted_projected_graph(B, nodes) (jaccard: nx.bipartite.overlap_weighted_projected_graph; overlap: the same with jaccard=False; newman: nx.bipartite.collaboration_weighted_projected_graph): its edges, nodes being one side`

### bipartite_sets

The two sides of a bipartite graph: one (id, side) row per node, in the graph's node order, side 0 or 1, every edge joining a node of side 0 and one of side 1; reading edges as undirected. The first node of each connected component in node order is on side 0, so a node without edges is too, and in a graph of several components the same side of two of them can have different numbers. A graph with a cycle of an odd number of edges, a self-loop included, has no two sides and is an error that names a node on one. Where the edges go between two vertex tables, those are the sides: 0 for every row of the source's, 1 for every row of the destination's.

```text
bipartite_sets(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `id` (Int64 or Utf8), `side` (Int64)

**NetworkX:** `nx.bipartite.color(U) (which side is 0 may differ in each component); nx.bipartite.sets(U) when U is connected; the error: not nx.is_bipartite(U)`

### max_matching

A maximum matching of a bipartite graph: as many edges as possible, no two of which share a node, so each node is paired with at most one other; reading edges as undirected (Hopcroft-Karp). One (src, dst, edge) row per edge, as the graph stores it, edge its row in the edge table (the first, of several between two nodes), ordered by edge. Many matchings can be maximum; this is one, the same every run. Every edge counts the same: a matching of least or greatest total weight (the assignment problem) is not supported. A graph that is not bipartite is an error, as for bipartite_sets.

```text
max_matching(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64)

**NetworkX:** `nx.bipartite.hopcroft_karp_matching(U, top_nodes): the same size, which edges may differ`

### modularity

How good a division of the nodes into communities is, wherever it came from: one (modularity, n_communities, coverage) row. modularity is the share of the edge weight inside communities, less resolution times the share expected if the edges were placed at random between nodes of the same degrees: 0 is no better than chance, and 1 the limit. coverage is the share inside, unadjusted. Reads edges as undirected: every row counts, and rows both ways add up. A node without a label (not in the query, or NULL) is a community of its own, counted in n_communities; a label for an id not in the graph is skipped. Both scores are NULL for a graph without edge weight.

```text
modularity(graph, communities => …, weight => NULL, resolution => 1.0)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `communities` | query | `required` | – | Each node's community: a query of two columns, node ids then labels of any type, at most one row per node, such as (SELECT id, louvain FROM louvain(g)). |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, a strength; null counts each edge once. |
| `resolution` | number | `1.0` | – | Weight of the share expected by chance: give the resolution the communities were found with to score what the algorithm maximized. Must be at least 0. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `modularity` (Float64, may be NULL), `n_communities` (Int64), `coverage` (Float64, may be NULL)

**NetworkX:** `nx.community.modularity(nx.MultiGraph(rows), communities, weight=..., resolution=...) (coverage: nx.community.partition_quality(...)[0], unweighted)`

### community_stats

The communities of a division of the nodes, wherever it came from: one (community, size, internal_weight, cut_weight, conductance) row per label, in the graph's order of their first nodes. size is the number of nodes, internal_weight the weight of the edges with both ends inside, cut_weight of those with one end inside, and conductance cut_weight over the summed degrees of the community or of the rest of the graph, whichever is less: 0 is cut off from the rest, 1 has no edge inside. Reads edges as undirected: every row counts, and rows both ways add up. A node without a label (not in the query, or NULL) is in no row, and its edges to a community count as cut; a label for an id not in the graph is skipped. conductance is NULL for a community without edges, or when no edge leaves room for a rest.

```text
community_stats(graph, communities => …, weight => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `communities` | query | `required` | – | Each node's community: a query of two columns, node ids then labels of any type, at most one row per node, such as (SELECT id, louvain FROM louvain(g)). |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, a strength; null counts each edge once. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `community` (the labels' type), `size` (Int64), `internal_weight` (Float64), `cut_weight` (Float64), `conductance` (Float64, may be NULL)

**NetworkX:** `nx.conductance(nx.MultiGraph(rows), S, weight=...), nx.cut_size(..., S) and G.subgraph(S).size(weight=...) for each community S`

### mixing_matrix

Who links to whom, by a value of the nodes (a country, a club, an age band): one (source_value, target_value, edges, share) row per ordered pair of values that an edge joins, ordered by the two values. share is the pair's part of all the edges counted, and sums to 1. 'out' counts every edge row, from its source's value to its target's. 'both' reads the graph as undirected and each edge from both ends, so the matrix is symmetric and an edge between two nodes of one value counts twice, as in NetworkX. An edge with an end that has no value (not in the query, or NULL) is left out, and a notice says how many were. assortativity sums the matrix up in one number.

```text
mixing_matrix(graph, values => NULL, attribute => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `values` | query | `NULL` | – | A query of two columns, node ids then values of any type, at most one row per node: the value of each node. Give this or attribute. |
| `attribute` | expression | `NULL` | – | An expression over the graph's node table, the value of each node. Give this or values. |
| `direction` | string | `'out'` | `'out'`, `'both'` | 'out': each edge row, from source to target; 'both': the undirected view, each edge from both ends. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'both'`

**Returns:** `source_value` (the values' type), `target_value` (the values' type), `edges` (Int64), `share` (Float64)

**NetworkX:** `nx.attribute_mixing_matrix(G, attribute) (both: U); share: with normalized=True`

### rich_club

Whether the best-connected nodes are connected to each other: one (degree, nodes, edges, rich_club) row per degree from 0. nodes is how many nodes have more neighbours than degree, edges how many edges join two of them, and rich_club the share of their pairs that are joined, 2 * edges / (nodes * (nodes - 1)): 1 when they all know each other. The rows end where fewer than two nodes are left. Reads the graph as undirected: one edge per pair of nodes, self-loops dropped. Not normalized: it rises with degree in a random graph too, so compare it with a graph of the same degrees before calling it a club.

```text
rich_club(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `degree` (Int64), `nodes` (Int64), `edges` (Int64), `rich_club` (Float64)

**NetworkX:** `nx.rich_club_coefficient(U, normalized=False)`

### dyad_census

How the pairs of nodes are linked: three (dyad, pairs) rows, 'mutual' for the pairs with an edge each way, 'asymmetric' for those with an edge one way only and 'null' for those with none, always in that order. They sum to n * (n - 1) / 2, every pair of the graph's nodes, isolated ones too. Parallel rows are one edge, and self-loops are left out. reciprocity() is the same as one number, 2 * mutual / (2 * mutual + asymmetric). As igraph's g.dyad_census(); NetworkX has none.

```text
dyad_census(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `dyad` (Utf8), `pairs` (Int64)

### triad_census

How the triples of nodes are linked: one (triad, triads) row for each of the 16 ways three nodes can be, always all of them and in the standard order. triad is the type's MAN name: how many of the three pairs are mutual, asymmetric (an edge one way) and null, then D (down), U (up), T (transitive) or C (cyclic) where that leaves a choice. '030C' is a 3-cycle, '030T' a feed-forward triangle, '003' three nodes with no edge. triads sums to every triple of the graph's nodes, isolated ones too. Parallel rows are one edge, and self-loops are left out. A count too large for an Int64 is NULL, with a notice that says it: that of '003' on a sparse graph of 3.8 million nodes or more.

```text
triad_census(graph)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `triad` (Utf8), `triads` (Int64, may be NULL)

**NetworkX:** `nx.triadic_census(G)`

### betweenness_subset

Betweenness centrality of the shortest paths from one set of nodes to another: one (id, betweenness_subset) row per node, in the graph's node order, the number of (source, target) pairs whose shortest paths run through the node, a pair split evenly over its shortest paths. It answers which nodes lie between two groups, such as the airports between Europe and South America, with one search per source, where betweenness makes one per node. A path's own ends do not count, but a source or target inside another pair's path does. A repeated id counts once, and a node may be in both sets. With direction 'both' a pair counts one half, as NetworkX has it: with every node in both sets that is betweenness, and with two sets that share no node, twice the score is the number of pairs.

```text
betweenness_subset(graph, source => …, target => …, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The nodes the paths start at: a list, a query of one column, or one id. |
| `target` | node ids | `required` | – | The nodes the paths end at: a list, a query of one column, or one id. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `id` (Int64 or Utf8), `betweenness_subset` (Float64)

**NetworkX:** `nx.betweenness_centrality_subset(G, sources, targets, normalized=False, weight=...) (in: on G.reverse(); both: on U)`

### edge_betweenness_subset

Edge betweenness centrality of the shortest paths from one set of nodes to another: one (src, dst, edge, edge_betweenness_subset) row per edge, ordered by edge, the number of (source, target) pairs whose shortest paths run along it, a pair split evenly over its shortest paths. One search per source. Rows are as edge_betweenness gives them: parallel rows share a pair, a self-loop scores 0, and with direction 'both' there is one row per pair of nodes joined either way, and a pair counts one half, as in betweenness_subset.

```text
edge_betweenness_subset(graph, source => …, target => …, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node ids | `required` | – | The nodes the paths start at: a list, a query of one column, or one id. |
| `target` | node ids | `required` | – | The nodes the paths end at: a list, a query of one column, or one id. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `edge_betweenness_subset` (Float64)

**NetworkX:** `nx.edge_betweenness_centrality_subset(G, sources, targets, normalized=False, weight=...) (in: on G.reverse(); both: on U) where the edges into a node carry equally many shortest paths; elsewhere NetworkX splits a path that goes on past the node evenly over those edges, not over the paths`

### group_betweenness

Betweenness centrality of a set of nodes taken as one: one (group_betweenness) row, the number of pairs of nodes outside the set whose shortest paths run through any node of it, a pair counting the share of its shortest paths that do. A path through two of the set counts once, so it is not the sum of their betweenness. With normalized => true, the share of all pairs outside the set. One search per node outside the set. 0 for an empty set.

```text
group_betweenness(graph, nodes => …, weight => NULL, direction => 'out', normalized => false)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `nodes` | node ids | `required` | – | The set: a list, a query of one column, or one id. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `normalized` | boolean | `false` | – | Divide by the number of pairs of nodes outside the set. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `group_betweenness` (Float64)

**NetworkX:** `nx.group_betweenness_centrality(G, nodes, normalized=False, weight=...) (in: on G.reverse(), the same values; both: on U)`

### maximal_cliques

The maximal cliques: the groups of nodes that are all joined to each other and that no other node is joined to all of. One (clique, size, id) row per member, clique numbering the cliques from 0 and size its number of members, for cliques of min_size nodes or more. Cliques overlap, so a node can be in many. They are numbered in the graph's node order: by first member, then by second, and so on; the members of one are in that order too. Reads the graph as undirected: one edge per pair of nodes, self-loops dropped. There can be exponentially many in a dense graph, so more than max_cliques is an error, never a part of the list. For dense groups that need not be complete, use truss_number() or core_number().

```text
maximal_cliques(graph, min_size => 3, max_cliques => 1000000)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `min_size` | integer | `3` | – | The fewest nodes a clique has: 2 adds the edges in no triangle, 1 the nodes with no edge. Must be at least 1. |
| `max_cliques` | integer | `1000000` | – | The most cliques to return; a graph with more is an error. Must be at least 1. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `clique` (Int64), `size` (Int64), `id` (Int64 or Utf8)

**NetworkX:** `nx.find_cliques(U) (igraph: U.maximal_cliques(min=min_size))`

### rewire

The graph's edges with their ends swapped at random, every node keeping its degree: a null model, to ask whether a statistic is more than the degrees alone would give. One (src, dst) row per edge of the new graph; with copies => N, one (copy, src, dst) row per edge of each of N new graphs. Each attempt picks two edges a - b and c - d and makes them a - d and c - b, unless that would make a self-loop or an edge there is already. It starts from the simple graph: parallel rows are one edge and self-loops are left out, so the result has neither. Nodes with no edge have no row; define the new graph over the same vertex table to keep them.

```text
rewire(graph, swaps => NULL, direction => 'out', keep_reciprocal => false, shuffle_reciprocal => false, copies => NULL, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `swaps` | integer or NULL | `NULL` | – | How many swaps to try, refused ones included; null is 10 for each edge, igraph's default. 0 changes nothing. |
| `direction` | string | `'out'` | `'out'`, `'both'` | 'out': edges are directed, and each node keeps its out-degree and its in-degree. 'both': edges are undirected, one for each pair of nodes joined either way, and each node keeps its number of neighbours. |
| `keep_reciprocal` | boolean | `false` | – | Leave two nodes with an edge each way as they are, and make no other such pair, so that reciprocity stays the same. Only the other edges are swapped, and counted by swaps. Needs direction 'out'. |
| `shuffle_reciprocal` | boolean | `false` | – | Swap pairs of nodes with an edge each way as wholes, with each other, and the                  other edges with each other: each node keeps its number of such pairs, its                  other out-edges and its other in-edges, but not whom they join. a - b and                  c - d are swapped only if a and d, and c and b, are not joined either way. One                  attempt in four at the other edges turns the middle of a path of three round                  instead, a -> b -> c -> d into a -> c -> b -> d, or a cycle of three. swaps                  counts all these attempts, picked in proportion to the edges and the pairs,                  a pair once: null is 10 for each. Needs direction 'out', and not                  keep_reciprocal, which leaves the pairs where they are. |
| `copies` | integer or NULL | `NULL` | – | How many graphs to make, in parallel, each with its number, from 1, in a first column copy. Copy i is the graph that seed + i - 1 gives. Null is one graph and no such column. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same edges on any number of threads. Null draws a new seed each time the statement is planned, which EXPLAIN shows. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'both'`

**Returns:** `copy` (Int64, only with copies), `src` (Int64 or Utf8), `dst` (Int64 or Utf8)

**NetworkX:** `nx.directed_edge_swap(G, nswap) (both: nx.double_edge_swap(U, nswap)), which count the swaps made, not tried, and make other draws; igraph's Graph.rewire(n) counts as Ursa does`

### temporal_reach

The nodes a path that respects time reaches from the seeds: each edge has a time, and a path takes its edges in an order whose times never decrease (two edges at the same time can follow each other). One (id, arrival, hops, predecessor) row per node: arrival is the earliest time a path reaches it, of the type of time, hops the number of edges on that path and predecessor the node before the last. Each seed is a row too, at arrival start (NULL without one) with 0 hops and a NULL predecessor; several act as one source. The path chosen reaches every node on its way at that node's own arrival, so the predecessors trace it; of several, the one of fewest edges, then the one whose predecessor comes first in the graph's node order. A node no such path reaches has no row. Rows are ordered by arrival, then hops.

```text
temporal_reach(graph, seeds => …, time => …, start => NULL, end => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `required` | – | The nodes to start from: a list, a query of one column, or one id. |
| `time` | expression | `required` | – | Each edge's time: an expression over the edge table that gives a number, a date, a timestamp or a time of day, never NULL. |
| `start` | time or NULL | `NULL` | – | Take only edges that depart at this time or later: a value of the times' type, a string that reads as one, or a query of one value. NULL is no bound. |
| `end` | time or NULL | `NULL` | – | Take only edges that arrive at this time or earlier, as start. NULL is no bound. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Take edges from their source to their destination, the other way ('in'), or either way ('both', the undirected view). Times never decrease along the path in any of them. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `id` (Int64 or Utf8), `arrival` (the times' type, may be NULL), `hops` (Int64), `predecessor` (Int64 or Utf8, may be NULL)

### earliest_arrival

The path that reaches target from source earliest, over edges with times: one (src, dst, edge, step, departure, arrival) row per edge, in order. An edge leaves at departs and arrives at arrives, or does both at time; each edge after the first departs at least min_transfer after the one before arrives. edge is the edge's row in the edge table, step its 0-based position, and departure and arrival its times, in their own type. Of several such paths, the one temporal_reach's predecessors would trace, and of parallel edges the first row. No rows if no path respects the times, nor when source is target. A path may wait at a node for as long as it needs.

```text
earliest_arrival(graph, source => …, target => …, time => NULL, departs => NULL, arrives => NULL, min_transfer => 0, start => NULL, end => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `source` | node id | `required` | – | The node the path starts at: an id, or a query of one value. |
| `target` | node id | `required` | – | The node the path ends at: an id, or a query of one value. |
| `time` | expression | `NULL` | – | Each edge's time, if an edge takes none to cross: an expression over the edge table that gives a number, a date, a timestamp or a time of day, never NULL. Give this, or departs and arrives. |
| `departs` | expression | `NULL` | – | When each edge leaves its start, as time. |
| `arrives` | expression | `NULL` | – | When each edge reaches its end, as time; never before it departs. |
| `min_transfer` | number or interval | `0` | – | The least wait at a node between one edge's arrival and the next one's departure: a number, or an INTERVAL where the times are dates or timestamps; or a query of one value. None is needed at the source. |
| `start` | time or NULL | `NULL` | – | Take only edges that depart at this time or later: a value of the times' type, a string that reads as one, or a query of one value. NULL is no bound. |
| `end` | time or NULL | `NULL` | – | Take only edges that arrive at this time or earlier, as start. NULL is no bound. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Take edges from their source to their destination, the other way ('in'), or either way ('both', the undirected view). Times never decrease along the path in any of them. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `src` (Int64 or Utf8), `dst` (Int64 or Utf8), `edge` (Int64), `step` (Int64), `departure` (the times' type), `arrival` (the times' type)

### cascade

What spreads from the seeds under the independent cascade model, simulated: one (id, reached_share, mean_step) row per node, in the graph's node order. The seeds are active at step 0; a node that became active tries each of its edges once, in the next step, and each succeeds with probability, or with the edge's own weight. reached_share is the share of the runs in which the node became active, mean_step the mean step at which it did, over those runs: 0 and NULL for a node no run reached, 1 and 0 for a seed. Parallel edges are a chance each; self-loops do nothing. With direction 'both' an edge carries either way. cascade_size() returns how many nodes the same runs reach.

```text
cascade(graph, seeds => …, probability => 0.1, weight => NULL, direction => 'out', runs => 1000, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `required` | – | The nodes it starts from, all at once: a list, a query of one column, or one id. |
| `probability` | number | `0.1` | – | Probability that an active node activates a neighbour, the same along every edge; not used with a weight. Must be between 0 and 1. |
| `weight` | expression | `NULL` | – | A probability per edge, in place of probability; one outside 0 to 1 is an error. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `runs` | integer | `1000` | – | How many times to simulate it. The error of a mean falls with the square root. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same result on any number of threads; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `id` (Int64 or Utf8), `reached_share` (Float64), `mean_step` (Float64, may be NULL)

### cascade_size

How many nodes the runs of cascade() reach, seeds included: one (mean_size, stddev_size, min_size, max_size) row. The runs are cascade()'s for the same arguments, so mean_size is the sum of its reached_share. stddev_size is the sample standard deviation over the runs, NULL for one run; the standard error of mean_size is stddev_size / sqrt(runs).

```text
cascade_size(graph, seeds => …, probability => 0.1, weight => NULL, direction => 'out', runs => 1000, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `required` | – | The nodes it starts from, all at once: a list, a query of one column, or one id. |
| `probability` | number | `0.1` | – | Probability that an active node activates a neighbour, the same along every edge; not used with a weight. Must be between 0 and 1. |
| `weight` | expression | `NULL` | – | A probability per edge, in place of probability; one outside 0 to 1 is an error. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `runs` | integer | `1000` | – | How many times to simulate it. The error of a mean falls with the square root. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same result on any number of threads; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `mean_size` (Float64), `stddev_size` (Float64, may be NULL), `min_size` (Int64), `max_size` (Int64)

### sir

An SIR epidemic from the seeds in discrete time, simulated: one (step, susceptible, infected, recovered) row per step from 0 to steps, the number of nodes in each state after the step, averaged over the runs. The seeds are infected at step 0 and every other node susceptible. In a step, each node that was infected when it began tries each of its edges to a susceptible node, infecting it with probability beta; then each of those same nodes recovers with probability gamma, for good. A node infected in a step neither infects nor recovers before the next. Parallel edges are a chance each; self-loops do nothing. With direction 'both' an edge carries either way.

```text
sir(graph, seeds => …, beta => …, gamma => …, steps => …, direction => 'out', runs => 1000, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `seeds` | node ids | `required` | – | The nodes it starts from, all at once: a list, a query of one column, or one id. |
| `beta` | number | `required` | – | Probability that an infected node infects a susceptible neighbour in a step, along each edge between them. Must be between 0 and 1. |
| `gamma` | number | `required` | – | Probability that an infected node recovers in a step: it is infected for 1 / gamma steps on average. 0 is the SI model, with no recovery. Must be between 0 and 1. |
| `steps` | integer | `required` | – | How many steps to simulate. Must be between 0 and 1000000. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `runs` | integer | `1000` | – | How many times to simulate it. The error of a mean falls with the square root. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same result on any number of threads; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `step` (Int64), `susceptible` (Float64), `infected` (Float64), `recovered` (Float64)

### influence_maximization

The k nodes to seed so that an independent cascade reaches the most nodes: one (rank, id, marginal_gain, expected_spread) row per node chosen, ordered by rank, from 1. Greedy, by CELF: each node is the one that adds the most to those before it, marginal_gain the nodes it adds and expected_spread the nodes they all reach together, themselves included. That is at least 63% of what the best k nodes reach. Spread is measured on the runs of cascade() with the same seed, drawn once for every choice, so a gain never exceeds the one before and expected_spread is the mean_size of cascade_size() from those nodes. A tie goes to the first in the graph's node order. Fewer than k rows when the graph has fewer nodes.

```text
influence_maximization(graph, k => 10, probability => 0.1, weight => NULL, direction => 'out', runs => 1000, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `k` | integer | `10` | – | How many nodes to choose. Must be at least 1. |
| `probability` | number | `0.1` | – | Probability that an active node activates a neighbour, the same along every edge; not used with a weight. Must be between 0 and 1. |
| `weight` | expression | `NULL` | – | A probability per edge, in place of probability; one outside 0 to 1 is an error. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `runs` | integer | `1000` | – | How many times to simulate it. The error of a mean falls with the square root. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same result on any number of threads; null is a fixed default. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `rank` (Int64), `id` (Int64 or Utf8), `marginal_gain` (Float64), `expected_spread` (Float64)

### voterank

Spreaders far apart from each other, by the VoteRank election: one (rank, id) row per node elected, ordered by rank, from 1. In each round every node votes for its neighbours with its voting ability, 1 at first; the node with the most votes is elected, votes no more, and lowers the ability of the nodes that voted for it by 1 / the average degree. A tie goes to the first in the graph's node order. With direction 'out' the nodes a node points at vote for it, with 'in' those that point at it. Parallel edges are one; a self-loop is a vote for oneself, two with 'both'. Ends early, with fewer than k rows, when no node gets a vote. No simulation and no random draws.

```text
voterank(graph, k => 10, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `k` | integer or NULL | `10` | – | How many nodes to elect; null is as many as get a vote. Must be at least 1. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `rank` (Int64), `id` (Int64 or Utf8)

**NetworkX:** `nx.voterank(G, number_of_nodes=k) (in: on G.reverse(); both: on U)`

### closeness_top_k

The k nodes of highest closeness centrality and their exact scores, without scoring every node: one (rank, id, closeness) row per node, ordered by rank, from 1. The rows are the first k of closeness() with the same options, ordered by score: the same values to the bit, a tie going to the first in the graph's node order. A node's search stops as soon as its score cannot be among the k best. Fewer than k rows when the graph has fewer nodes; a node that reaches nothing scores 0 and comes last.

```text
closeness_top_k(graph, k => 10, weight => NULL, direction => 'out', wf_improved => true)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `k` | integer | `10` | – | How many nodes to return. Must be at least 1. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `wf_improved` | boolean | `true` | – | Scale by the share of the other nodes reached; false gives reachable / sum of distances, under which a node that reaches one neighbour scores 1. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `rank` (Int64), `id` (Int64 or Utf8), `closeness` (Float64)

**NetworkX:** `nx.closeness_centrality(G.reverse()) (in: on G; both: on U), the k largest`

### harmonic_top_k

The k nodes of highest harmonic centrality and their exact scores, without scoring every node: one (rank, id, harmonic) row per node, ordered by rank, from 1. The rows are the first k of harmonic() with the same options, ordered by score, as closeness_top_k()'s are of closeness().

```text
harmonic_top_k(graph, k => 10, weight => NULL, direction => 'out')
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `k` | integer | `10` | – | How many nodes to return. Must be at least 1. |
| `weight` | expression | `NULL` | – | A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie strength (more is closer), pass 1.0 / w; null counts the edges. |
| `direction` | string | `'out'` | `'out'`, `'in'`, `'both'` | Follow out-edges, in-edges, or both (the undirected view). |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Directions:** `'out'`, `'in'`, `'both'`

**Returns:** `rank` (Int64), `id` (Int64 or Utf8), `harmonic` (Float64)

**NetworkX:** `nx.harmonic_centrality(G.reverse()) (in: on G; both: on U), the k largest`

### brokerage_roles

Gould and Fernandez's brokerage roles: what kind of go-between each node is, given a group per node (a department, a country). One (id, coordinator, itinerant, gatekeeper, representative, liaison, total) row per node, the counts of the open paths a -> b -> c it is the middle b of: three different nodes, with no edge a -> c. coordinator: all three in one group; itinerant (or consultant): a and c in one, b in another; gatekeeper: b and c in one, a in another; representative: a and b in one, c in another; liaison: three groups. total is their sum. Edges are read with their direction; parallel rows are one edge, and self-loops are left out. A node without a group (not in the query, or NULL) has NULL counts and is on no path counted, and a notice says how many there are. With expected => true, ten columns more: <role>_expected, the count to expect if the other nodes' groups were dealt out again at random, and <role>_z, how many standard deviations of that the count is above it (NULL where it cannot vary). NetworkX has none.

```text
brokerage_roles(graph, groups => …, expected => false)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `groups` | query | `required` | – | Each node's group: a query of two columns, node ids then groups of any type, at most one row per node, such as (SELECT id, department FROM people). |
| `expected` | boolean | `false` | – | Also give what chance would: each role's expected count and the z-score of the count, over every way to deal the groups out among the other nodes. The graph, the size of each group and the broker's own group stay as they are. |
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |

**Returns:** `id` (Int64 or Utf8), `coordinator` (Int64, may be NULL), `itinerant` (Int64, may be NULL), `gatekeeper` (Int64, may be NULL), `representative` (Int64, may be NULL), `liaison` (Int64, may be NULL), `total` (Int64, may be NULL), `coordinator_expected` (Float64, may be NULL, only with expected => true), `itinerant_expected` (Float64, may be NULL, only with expected => true), `gatekeeper_expected` (Float64, may be NULL, only with expected => true), `representative_expected` (Float64, may be NULL, only with expected => true), `liaison_expected` (Float64, may be NULL, only with expected => true), `coordinator_z` (Float64, may be NULL, only with expected => true), `itinerant_z` (Float64, may be NULL, only with expected => true), `gatekeeper_z` (Float64, may be NULL, only with expected => true), `representative_z` (Float64, may be NULL, only with expected => true), `liaison_z` (Float64, may be NULL, only with expected => true)

## Combining functions

[`algorithms`](#algorithms)

### algorithms

Several per-node functions over one index, one row per node: algorithms(g, degree(direction => 'both'), community => louvain(seed => 1)). Each argument is a call with named parameters; its column is named by its key or after the function.

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `exclude` | node ids | `NULL` | – | Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out. |
| `exclude_edges` | query | `NULL` | – | Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out. |
| `partition` | expression | `NULL` | – | An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph. |

## Generators

[`erdos_renyi`](#erdos_renyi) · [`barabasi_albert`](#barabasi_albert) · [`watts_strogatz`](#watts_strogatz) · [`rmat`](#rmat) · [`stochastic_block_model`](#stochastic_block_model)

### erdos_renyi

The edges of a random graph where every pair of nodes is as likely to be joined: with p, each pair is an edge with that probability (G(n, p)); with m, exactly m of the pairs are, every such set as likely (G(n, m)). Give one of the two. No self-loops or repeated edges. Undirected unless directed => true: one row per edge, src below dst. Time grows with the edges, not the pairs.

```text
erdos_renyi(n => …, p => NULL, m => NULL, directed => false, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `n` | integer | `required` | – | How many nodes: their ids are 0 to n - 1. |
| `p` | number or NULL | `NULL` | – | The probability of each edge. Give this or m. Must be between 0 and 1. |
| `m` | integer or NULL | `NULL` | – | How many edges. Give this or p. |
| `directed` | boolean | `false` | – | Draw from the ordered pairs: an edge each way is two edges. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same edges in the same order on any number of threads. Null draws a new seed each time the statement is planned, which EXPLAIN shows. |

**Returns:** `src` (Int64), `dst` (Int64)

**NetworkX:** `nx.fast_gnp_random_graph(n, p, seed, directed) and nx.gnm_random_graph(n, m, seed, directed): the same model, other draws`

### barabasi_albert

The edges of a random graph with a few hubs and many nodes of low degree, grown by preferential attachment: nodes 0 to m start as a star around node 0, then each further node joins m different earlier ones, a node with twice the edges being twice as likely to be chosen. m * (n - m) undirected edges, one row each: src is the new node and dst the one it joined (in the star, src is 0). Connected, with no self-loops or repeated edges.

```text
barabasi_albert(n => …, m => …, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `n` | integer | `required` | – | How many nodes: their ids are 0 to n - 1. |
| `m` | integer | `required` | – | How many edges each new node brings; below n. Must be at least 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same edges in the same order on any number of threads. Null draws a new seed each time the statement is planned, which EXPLAIN shows. |

**Returns:** `src` (Int64), `dst` (Int64)

**NetworkX:** `nx.barabasi_albert_graph(n, m, seed): the same model, other draws`

### watts_strogatz

The edges of a small-world graph: a ring where each node is joined to its k nearest neighbours (k - 1 if k is odd), then each edge is, with probability p, moved to a random node at its far end. p => 0 is the ring, highly clustered with long paths; a small p keeps the clustering and shortens the paths; p => 1 is close to a random graph. n * floor(k / 2) undirected edges, one row each, with no self-loops or repeated edges. k => n gives the complete graph.

```text
watts_strogatz(n => …, k => …, p => …, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `n` | integer | `required` | – | How many nodes: their ids are 0 to n - 1. |
| `k` | integer | `required` | – | How many nearest neighbours each node starts joined to, half on each side; at most n. |
| `p` | number | `required` | – | The probability that an edge is moved. Must be between 0 and 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same edges in the same order on any number of threads. Null draws a new seed each time the statement is planned, which EXPLAIN shows. |

**Returns:** `src` (Int64), `dst` (Int64)

**NetworkX:** `nx.watts_strogatz_graph(n, k, p, seed): the same model, other draws`

### rmat

The edges of an R-MAT (Kronecker) graph, Graph500's benchmark graph: 2^scale nodes and edge_factor * 2^scale directed edges with heavily skewed degrees. Each edge picks one quadrant of the adjacency matrix with probability a, b, c or the rest, then a quadrant of that, scale times. As in Graph500, repeated edges and self-loops are kept, and many nodes have no edge. Ids are not shuffled: low ids are the hubs.

```text
rmat(scale => …, edge_factor => 16, a => 0.57, b => 0.19, c => 0.19, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `scale` | integer | `required` | – | The base-2 logarithm of the number of nodes. Must be between 1 and 32. |
| `edge_factor` | integer | `16` | – | Edges per node, repeats included. Must be at least 1. |
| `a` | number | `0.57` | – | The probability that both ends fall in the lower half of the ids. Must be between 0 and 1. |
| `b` | number | `0.19` | – | The probability that src falls in the lower half and dst in the upper. Must be between 0 and 1. |
| `c` | number | `0.19` | – | The probability that src falls in the upper half and dst in the lower. What a, b and c leave of 1 is for both in the upper. Must be between 0 and 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same edges in the same order on any number of threads. Null draws a new seed each time the statement is planned, which EXPLAIN shows. |

**Returns:** `src` (Int64), `dst` (Int64)

### stochastic_block_model

The edges of a random graph with known communities (the planted partition model): blocks of nodes of the given sizes, each pair an edge with probability p_in inside a block and p_out between two. Ids go block by block: with sizes => [100, 50], nodes 0 to 99 are the first block and 100 to 149 the second. Undirected, one row per edge, src below dst, with no self-loops or repeated edges.

```text
stochastic_block_model(sizes => …, p_in => …, p_out => …, seed => NULL)
```

| Parameter | Type | Default | Choices | Description |
|---|---|---|---|---|
| `sizes` | list of integers | `required` | – | How many nodes each block has: a list, such as [100, 100, 50]. |
| `p_in` | number | `required` | – | The probability of an edge between two nodes of one block. Must be between 0 and 1. |
| `p_out` | number | `required` | – | The probability of an edge between nodes of different blocks. Must be between 0 and 1. |
| `seed` | integer or NULL | `NULL` | – | Seed of the random draws: one seed gives the same edges in the same order on any number of threads. Null draws a new seed each time the statement is planned, which EXPLAIN shows. |

**Returns:** `src` (Int64), `dst` (Int64)

**NetworkX:** `nx.stochastic_block_model(sizes, P, seed=seed), P being p_in on the diagonal and p_out elsewhere: the same model, other draws`
