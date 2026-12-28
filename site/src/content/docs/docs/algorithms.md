---
title: Algorithms
description: Run graph algorithms and traversals as SQL table functions, with direction, weights and several algorithms in one call.
---

The algorithms, statistics and traversals are table functions. They go in `FROM`, take the graph as the first argument, and take named parameters with `=>`. An algorithm returns one row per node: the node's `id`, and a column named after the algorithm. `SELECT name, summary FROM ursa_functions()` lists every function (with `SELECT *`, each row carries every parameter, which is a lot to read), and the [function reference](/docs/reference/functions/) describes each one.

The examples on this page share one session. They use the karate club graph from [Get started](/docs/get-started/#a-first-query):

```sql
CREATE VIEW members AS SELECT * FROM 'karate_nodes.csv';
CREATE VIEW ties    AS SELECT * FROM 'karate_edges.csv';
CREATE PROPERTY GRAPH karate
  VERTEX TABLES (members KEY (id))
  EDGE TABLES (
    ties SOURCE KEY (src) REFERENCES members (id)
         DESTINATION KEY (dst) REFERENCES members (id)
  );
```

## Run an algorithm

```sql
SELECT * FROM degree(karate, direction => 'both') ORDER BY degree DESC LIMIT 1;
```

```text
┌───────┬────────┐
│  id   │ degree │
│ Int64 │ UInt32 │
├───────┼────────┤
│    33 │     17 │
└───────┴────────┘
```

Parameters are named, and every one has a default: `pagerank(karate, damping => 0.9)`, `louvain(karate, seed => 1)`. A number outside a parameter's range is an error that says the range. In the shell, `.functions pagerank` lists a function's parameters.

What there is:

- **Centrality:** `pagerank`, `degree`, `strength` (weighted degree), `betweenness`, `closeness`, `harmonic`, `eigenvector`, `katz`, `hits` (hubs and authorities), and `edge_betweenness` for edges (below). `closeness_top_k` and `harmonic_top_k` find only the highest scores, on graphs too large to score every node ([below](#the-most-central-nodes-of-a-large-graph)). `betweenness_subset` and `edge_betweenness_subset` count only the paths between two sets of nodes, and `group_betweenness` scores a set as one ([below](#betweenness-between-two-sets)). [Normalized scores](#normalized-scores) compare across graphs.
- **Communities and components:** `leiden`, `louvain`, `label_propagation` and `connected_components`, and two that score communities from anywhere, `modularity` and `community_stats` ([below](#communities)).
- **Structure:** `triangle_count`, `clustering_coefficient` (weighted too, and [with direction](#clustering-that-reads-direction)) and `avg_neighbor_degree`.
- **Dense groups:** `edge_support` and `truss_number` for edges, `core_number` for nodes, and `maximal_cliques` ([below](#dense-groups)).
- **Brokers and gaps:** `constraint`, `effective_size` and `local_efficiency` for nodes, and `local_bridges` for edges ([below](#structural-holes-and-local-bridges)); `brokerage_roles`, what kind of go-between each node is among groups you give ([below](#brokerage-roles-between-groups)).
- **Scheduling:** `coloring`, a colour (a time slot, a worker) for each node such that no two joined nodes share one, and `independent_set`, nodes no two of which are joined ([below](#colouring-and-independent-sets)).
- **Backbone:** `spanning_tree`, the lightest or heaviest edges that keep the graph connected (below).
- **Weak points:** `articulation_points`, `bridges`, `biconnected_components` (the parts no single node can split), `core_number`, `robustness`, the network's attack curve, and `global_min_cut`, the lightest set of edges that holds the whole graph together (below).
- **Spectral:** `algebraic_connectivity`, one number for how well the whole graph holds together, and `fiedler`, a value per node that splits it in two ([below](#algebraic_connectivity-and-fiedler-the-graphs-weakest-direction)).
- **Statistics** of the whole graph, one row: `density`, `avg_path_length`, `diameter`, `efficiency`, `transitivity`, `assortativity` and `describe`. `describe` counts the components only with `full => true`; otherwise its `n_components` is NULL.
- **Who links to whom:** `assortativity` by a value of the nodes, `mixing_matrix` and `rich_club` ([below](#do-nodes-link-to-nodes-like-themselves)).
- **Directed patterns:** `reciprocity`, `node_reciprocity`, `directed_triangles`, `dyad_census` and `triad_census` ([below](#directed-patterns-reciprocity-dyads-and-triads)).
- **Hierarchy:** `trophic_level` and `reaching_centrality` for nodes, and `flow_hierarchy`, `trophic_incoherence` and `global_reaching_centrality` for the whole graph ([below](#how-hierarchical-is-it)).
- **Neighbour aggregation:** `neighbors_agg`, a value of each node aggregated over its neighbours.
- **Layouts:** `layout_fa2` and `layout_fr`, a position (`x`, `y`) for each node.
- **Traversals:** `hop`, `random_walk`, `shortest_path`, `distances` and `induced_edges` (below).
- **Paths in time:** `temporal_reach` and `earliest_arrival`, over edges with a date or a time, taken only in an order that could have happened ([below](#temporal_reach-and-earliest_arrival)).
- **Similarity:** `node_similarity`, the nodes that share the most neighbours, and the score of any pair (below).
- **Embeddings:** `fastrp`, a vector for each node, near in cosine similarity for nodes with similar neighbourhoods ([below](#node-embeddings)).
- **Two-mode graphs:** `bipartite_projection`, `bipartite_sets` and `max_matching`, for authors and papers or customers and products (below).
- **Flow:** `max_flow`, `max_flow_edges` and `min_cut`, how much can get from one node to another, which edges carry it, and which limit it; `node_connectivity` and `min_node_cut`, how many nodes must go to separate the two, and which (below).
- **Spread:** `cascade`, `cascade_size` and `sir`, what a rumour, a failure or an infection reaches from some nodes, simulated; `influence_maximization` and `voterank`, which nodes to start from ([below](#spread-on-a-network)).
- **Random graphs:** `erdos_renyi`, `barabasi_albert`, `watts_strogatz`, `rmat` and `stochastic_block_model` make one from nothing, and `rewire` makes one with the degrees of yours ([below](#random-graphs-and-null-models)).

Every algorithm and statistic can leave nodes or edges out of the graph for one call, `exclude => …` and `exclude_edges => …` ([below](#what-if-a-node-or-an-edge-closed)), and run once per value of an edge column, such as a month, with `partition => …` ([below](#one-run-per-month-partition)).

## Direction

Every edge is stored from `src` to `dst`. Algorithms that walk edges take a `direction`:

| Value                 | Follows                   |
| --------------------- | ------------------------- |
| `'out'` (the default) | edges from a node         |
| `'in'`                | edges into a node         |
| `'both'`              | edges in either direction |

The karate edges are stored once per friendship, so `direction => 'both'` gives the undirected answer. Leave the direction out and you get the directed one: the default is `'out'` for every function that takes a direction but `fastrp`, the statistics `density`, `avg_path_length`, `diameter`, `assortativity` and `describe` included. On the karate club, `diameter(karate)` is 3 and `diameter(karate, direction => 'both')` is 5. When a call leaves its direction out and no edge of the graph is stored both ways, as here, Ursa says so on stderr:

```text
ursa: diameter() followed out-edges, the default direction, and no edge of karate is stored both ways; if its edges are undirected, pass direction => 'both'
```

Pass `direction => 'out'` to keep the directed answer without the notice.

Some algorithms only make sense one way and take no `direction`: `triangle_count`, `clustering_coefficient`, `transitivity`, `louvain`, `leiden`, `label_propagation`, `modularity`, `community_stats`, `articulation_points`, `bridges`, `biconnected_components`, `global_min_cut`, `algebraic_connectivity`, `fiedler`, `spanning_tree`, `core_number`, `edge_support`, `truss_number`, `maximal_cliques`, `constraint`, `effective_size`, `local_efficiency`, `local_bridges`, `coloring`, `independent_set`, `robustness` and `rich_club` read the graph as undirected (`clustering_coefficient` has a `mode` that does not, [below](#clustering-that-reads-direction)). `hits`, `reciprocity`, `node_reciprocity`, `directed_triangles`, `dyad_census`, `triad_census`, `brokerage_roles`, `trophic_level`, `trophic_incoherence` and `flow_hierarchy` read each edge the way it is stored. `reaching_centrality` and `global_reaching_centrality` take `'out'` or `'in'`, not `'both'`.

## Weights

A weight is a column of the edge table, or an expression over its columns. Les Misérables has a `weight` column counting how often two characters appear together (download [`lesmis_edges.csv`](https://raw.githubusercontent.com/cldixon/ursa/main/datasets/lesmis_edges.csv) as you did the karate files):

```sql
CREATE VIEW lesmis_edges AS SELECT * FROM 'lesmis_edges.csv';
CREATE PROPERTY GRAPH lesmis
  EDGE TABLES (lesmis_edges SOURCE KEY (src) DESTINATION KEY (dst));

SELECT id, round(pagerank, 4) AS pagerank
FROM pagerank(lesmis, weight => weight, direction => 'both')
ORDER BY pagerank DESC
LIMIT 3;
```

```text
┌─────────┬──────────┐
│   id    │ pagerank │
│  Utf8   │ Float64  │
├─────────┼──────────┤
│ Valjean │   0.0996 │
│ Marius  │   0.0517 │
│ Myriel  │   0.0392 │
└─────────┴──────────┘
```

The weight can be any expression over the edge columns, such as `weight => log10(1 + weight)`. Weights must be non-negative and not null. The graph index does not depend on the weight, so trying several weightings reuses one index.

What a weight means depends on the function. PageRank, `strength`, `eigenvector`, `katz`, `louvain`, `leiden`, `label_propagation`, `constraint`, `effective_size`, `algebraic_connectivity`, `fiedler`, `trophic_level`, `trophic_incoherence`, `modularity`, `community_stats` and `fastrp` read it as a strength: a heavier edge is a stronger tie. The functions that add weights up along paths read it as a distance: a heavier edge is a longer one. These are `betweenness`, `edge_betweenness`, `betweenness_subset`, `edge_betweenness_subset`, `group_betweenness`, `closeness`, `harmonic`, `closeness_top_k`, `harmonic_top_k`, `shortest_path`, `k_shortest_paths`, `all_shortest_paths` and `distances`. `flow_hierarchy` adds up what flows along the edges on no cycle. `cascade`, `cascade_size` and `influence_maximization` read it as a probability, between 0 and 1. `spanning_tree` adds its edges' weights up: a cost to keep low, or with `objective => 'max'` a strength to keep high. A co-appearance count is a strength, so for betweenness turn it into a distance with `1.0 / weight`:

```sql
SELECT id, round(betweenness, 1) AS betweenness
FROM betweenness(lesmis, weight => 1.0 / weight, direction => 'both')
ORDER BY betweenness DESC
LIMIT 3;
```

```text
┌─────────┬─────────────┐
│   id    │ betweenness │
│  Utf8   │   Float64   │
├─────────┼─────────────┤
│ Valjean │      2264.8 │
│ Marius  │      1422.0 │
│ Myriel  │       638.0 │
└─────────┴─────────────┘
```

Write `1.0 / weight`, not `1 / weight`: on an integer column, `1 / weight` is integer division, and every weight above 1 becomes 0.

## Several algorithms at once

`algorithms` runs several algorithms over one graph and returns one row per node with a column for each. Name a column with `name =>`; otherwise it is named after the algorithm. Join it to the node table on `id` for the attributes. The five best-connected members, with their club, how many triangles they are part of, and their community:

```sql
WITH top AS (
    SELECT * FROM algorithms(karate,
                             degree(direction => 'both'),
                             triangles => triangle_count(),
                             community => louvain(seed => 1))
    ORDER BY degree DESC
    LIMIT 5
)
SELECT id, club, degree, triangles, community
FROM top JOIN karate.nodes USING (id)
ORDER BY degree DESC;
```

```text
┌───────┬─────────┬────────┬───────────┬───────────┐
│  id   │  club   │ degree │ triangles │ community │
│ Int64 │  Utf8   │ UInt32 │  UInt64   │  UInt32   │
├───────┼─────────┼────────┼───────────┼───────────┤
│    33 │ Officer │     17 │        15 │         2 │
│     0 │ Mr. Hi  │     16 │        18 │         0 │
│    32 │ Officer │     12 │        13 │         2 │
│     2 │ Mr. Hi  │     10 │        11 │         0 │
│     1 │ Mr. Hi  │      9 │        12 │         0 │
└───────┴─────────┴────────┴───────────┴───────────┘
```

All three run over one index of the graph. The query takes the five rows it wants first, and joins the club to those five: on a graph of millions of nodes, that carries far less through the sort than joining every node first.

### The same call twice

A session keeps the results of recent algorithm calls in memory, so a query that asks for `pagerank(g)` again, or reads it twice, does not compute it again. The numbers are kept, not the ids, and the rows are the same as if they were computed. The same call means the same graph, function and arguments, the `weight` and the `seed` included, and a data file that changes drops the results of its graph. `describe` says how many bytes are kept for a graph:

```sql
SELECT * FROM pagerank(karate, direction => 'both') ORDER BY pagerank DESC LIMIT 5;
SELECT result_cache_bytes FROM describe(karate);
```

Together the results take at most `ursa.result_cache_limit`, 512 MiB unless you `SET` it, and the least recently used go first. `SET ursa.result_cache = false` keeps none. These are always computed:

- `degree`, `strength`, `density` and `describe`, which take one pass over the edges.
- Functions with a row per edge (`edge_betweenness`, `edge_support`, `truss_number`, `local_bridges`, `biconnected_components`), and `fastrp`.
- Calls that read the rows of a query: `neighbors_agg`, `exclude`, `exclude_edges`, and node values or labels.
- Traversals, `random_walk` included, and pattern matching.
- Every call over a table in memory, whose graph is indexed again for each query.

## Communities

A community is a group of nodes with more edges among themselves than to the rest. `louvain`, `leiden` and `label_propagation` each return one label per node, reading edges as undirected. Reach for `leiden` first. It is Louvain with one more phase, so every community it returns is connected, where Louvain can leave one label on two groups with no edge between them, and its communities usually score higher. `label_propagation` is the fastest and the roughest. `leiden` moves its nodes on one core, and takes about three times as long as `louvain`: 13 s against 5 on a graph of 10 million edges. From that size up `louvain` runs in parallel, so with many cores the gap is wider.

`modularity` says how good the communities are, from any of them or from a column of your own. Its `communities` is a query of each node's id and its label, of any type. Here are the two sides the karate club split into, against the four groups Leiden finds from the ties alone:

```sql
SELECT 'club' AS split, round(modularity, 4) AS modularity, n_communities, round(coverage, 4) AS coverage
FROM modularity(karate, communities => (SELECT id, club FROM members))
UNION ALL
SELECT 'leiden', round(modularity, 4), n_communities, round(coverage, 4)
FROM modularity(karate, communities => (SELECT id, leiden FROM leiden(karate, seed => 1)))
ORDER BY modularity;
```

```text
┌────────┬────────────┬───────────────┬──────────┐
│ split  │ modularity │ n_communities │ coverage │
│  Utf8  │  Float64   │     Int64     │ Float64  │
├────────┼────────────┼───────────────┼──────────┤
│ club   │     0.3582 │             2 │    0.859 │
│ leiden │     0.4198 │             4 │   0.7308 │
└────────┴────────────┴───────────────┴──────────┘
```

`coverage` is the share of the edges that are inside a community. One community of everything has it all, so on its own it says little. Modularity takes off the share that would fall inside if the same degrees were joined at random: 0 is no better than chance. It is NetworkX's `modularity`, on a graph where every row is an edge, and takes the same `weight` and `resolution`. Give it those the communities were found with, to score what the algorithm maximized.

A larger `resolution` gives smaller communities. Modularity cannot see small communities in a large graph, whatever their shape: it merges neighbouring ones once each is a small enough share of the edges. `leiden(g, objective => 'cpm', resolution => 0.05)` maximizes the constant Potts model instead, which has no such limit: its `resolution` is a density, the share of a community's pairs of nodes that must be joined. The default of 1.0 would keep only cliques together, so always set it.

`community_stats` returns one row per community: its size, the weight of the edges inside it and across its border, and its conductance, the share of its edge ends that leave (of the rest of the graph's, if the rest has fewer). Low is well separated:

```sql
SELECT community, size, internal_weight, cut_weight, round(conductance, 3) AS conductance
FROM community_stats(karate, communities => (SELECT id, leiden FROM leiden(karate, seed => 1)))
ORDER BY conductance;
```

```text
┌───────────┬───────┬─────────────────┬────────────┬─────────────┐
│ community │ size  │ internal_weight │ cut_weight │ conductance │
│  UInt32   │ Int64 │     Float64     │  Float64   │   Float64   │
├───────────┼───────┼─────────────────┼────────────┼─────────────┤
│         0 │    11 │            23.0 │       14.0 │       0.233 │
│         1 │     5 │             6.0 │        4.0 │        0.25 │
│         2 │    12 │            21.0 │       14.0 │        0.25 │
│         3 │     6 │             7.0 │       10.0 │       0.417 │
└───────────┴───────┴─────────────────┴────────────┴─────────────┘
```

### Start from labels you know

Often some nodes are known already: these accounts are fraud, those are fine, and the question is what the network says about the rest. `label_propagation` takes the known ones as `labels`, a query of each node's id and its label. Here only the two leaders of the karate club have a side, and the ties give one to everyone else:

```sql
SELECT club, label_propagation AS side, count(*) AS members
FROM label_propagation(karate, labels => (SELECT id, club FROM members WHERE id IN (0, 33)), seed => 1)
JOIN members USING (id)
GROUP BY club, side
ORDER BY club, side;
```

```text
┌─────────┬─────────┬─────────┐
│  club   │  side   │ members │
│  Utf8   │  Utf8   │  Int64  │
├─────────┼─────────┼─────────┤
│ Mr. Hi  │ Mr. Hi  │      16 │
│ Mr. Hi  │ Officer │       1 │
│ Officer │ Mr. Hi  │       4 │
│ Officer │ Officer │      13 │
└─────────┴─────────┴─────────┘
```

The column holds your labels, in their own type: strings, numbers, booleans, dates or times. First the labels spread outward one edge at a time, so a node starts from the known nodes nearest to it. Then the nodes vote in sweeps, as without `labels`: each takes the label most of its neighbours hold, until a sweep changes nothing. Where labels tie, a node keeps the one it has, and a node with none yet takes the first in sorted order.

- **Known labels stay.** A node keeps the label you gave it. With `fixed => false` its neighbours can outvote it, for labels that may be wrong.
- **A node no label reaches is NULL.** That is a node with no edge, or on a component where nothing is known. (igraph gives such nodes new labels of their own.)
- **`weight`** makes a neighbour's vote count the weight of its edge, with or without `labels`. An edge of weight 0 casts no vote. Parallel edges vote once each, and a self-loop is two votes for the node's own label.

### Labels in rounds, as LDBC Graphalytics defines them

`label_propagation` moves the nodes one after another, in an order drawn from the seed, so another library's labels will not equal Ursa's. `synchronous => true` runs the version with one right answer, the CDLP of the LDBC Graphalytics benchmark. Every node starts with its own id as its label. In each round all nodes at once take the label most of their neighbours had after the round before, and of several tied the smallest:

```sql
SELECT label_propagation AS label, count(*) AS characters
FROM label_propagation(lesmis, synchronous => true, max_iter => 10)
GROUP BY label
ORDER BY characters DESC, label;
```

```text
┌──────────────┬────────────┐
│    label     │ characters │
│     Utf8     │   Int64    │
├──────────────┼────────────┤
│ Babet        │         41 │
│ Bahorel      │         14 │
│ Blacheville  │          7 │
│ Champtercier │          7 │
│ Bamatabois   │          6 │
│ Anzelma      │          1 │
│ Myriel       │          1 │
└──────────────┴────────────┘
```

- **The column holds node ids**, in the ids' own type, where the default's holds a `UInt32` number. The smallest label is the smallest id: numbers by value, strings in the order `ORDER BY id` gives.
- **Pass `max_iter`.** The labels depend on the number of rounds, and Graphalytics sets one for each graph. The rounds need not settle: two nodes joined only to each other swap labels for ever. The default is 100, or the first round that changes nothing, and a run still changing then says so in a notice.
- **Every row votes at both its ends**, so a neighbour joined both ways votes twice, as Graphalytics has it on a directed graph, and so does each of two parallel rows. A self-loop is two votes for the node's own label. For Graphalytics' undirected graphs, storing each edge once or both ways gives the same labels.
- **A node with no edge keeps its own id**, and labels never leave a component.
- **`weight`** counts votes by the edge's weight, which Graphalytics does not do. `labels` cannot be given with `synchronous => true`, and `seed`, `parallel` and `fixed` change nothing: there is no order to draw.

To group nodes, prefer `leiden`; use this one to compare with another system, or to get the same labels from any engine.

### Finer communities, and yesterday's

`louvain` works in levels: it groups the nodes, then groups the groups, until nothing gains. It returns the last level. `level => 0` returns the first and finest, `level => 1` the next, and each level's communities are unions of the one before's, so together they are a hierarchy:

```sql
SELECT count(DISTINCT fine) AS fine, count(DISTINCT final) AS final
FROM algorithms(karate, fine => louvain(level => 0, seed => 1), final => louvain(seed => 1));
```

```text
┌───────┬───────┐
│ fine  │ final │
│ Int64 │ Int64 │
├───────┼───────┤
│     8 │     4 │
└───────┴───────┘
```

A level past the last returns the last, with a notice that says how many there are. So `level => 99` is the way to ask:

```text
ursa: louvain(level => 99): there are 2 levels, 0 to 1, so this is the last
```

Run on a graph that changes a little every day, `louvain` can group it quite differently each time, and it numbers the communities afresh. `initial` starts from a partition instead of single nodes, such as yesterday's result:

<!-- skip -->
```sql
SELECT id, louvain FROM louvain(today, initial => (SELECT id, louvain FROM yesterday));
```

Nodes move from there only where that raises modularity, so the result scores no lower than the partition you gave. A community keeps the number most of its nodes came with. If one splits, the larger part keeps it, and new communities get numbers above the largest you gave. A node missing from the query, or with a NULL, starts alone. The numbers must be integers from 0, below 2^32, as `louvain`'s own are. Nodes leave a community one at a time, so a start that lumps much of the graph together may stay lumped: run without `initial` from time to time, and compare the two with `modularity`.

`labels` and `initial` belong to one call, so neither goes inside `algorithms()`.

### What to expect at the edges

- **A graph in several pieces.** No community of `leiden` spans two connected components, whatever the resolution, and a node with no edge is a community of its own. Count those with more than one member with `GROUP BY leiden HAVING count(*) > 1`.
- **A node without a label**, missing from the query or with a NULL one, is a community of its own to `modularity`, counted in `n_communities`. In `community_stats` it has no row, and its edges to a community count as leaving it. So one set of nodes, all with one label, gives that set's conductance against the rest.
- **A label for an id not in the graph** is skipped, with a notice. A node with two rows is an error.
- **No edge weight at all** leaves modularity and coverage NULL. Conductance is NULL for a community without edges, or with nothing outside it.

## Closeness on a graph that is not connected

`closeness` is the number of nodes a node reaches over the sum of their distances, scaled by the share of the other nodes it reaches, `reached / (n - 1)` (the Wasserman–Faust correction, as NetworkX's `closeness_centrality` does by default). Without the scaling, `wf_improved => false`, a node that reaches only one neighbour scores 1, above any hub. A node that reaches nothing scores 0, and every node of the graph counts toward `n`, so with a vertex table, more keys give lower scores. `harmonic` sums `1 / distance` over the nodes a node reaches (NetworkX's `harmonic_centrality`, not normalised): an unreached node adds nothing, so it needs no correction. Both take `weight` and `direction`; `'out'` measures distance from the node, `'in'` to it, which is NetworkX's directed convention.

The karate edges are stored from the lower id, so following out-edges, most members reach only part of the club:

```sql
SELECT id, round(closeness, 3) AS closeness, round(unscaled, 3) AS unscaled,
       round(harmonic, 3) AS harmonic
FROM algorithms(karate, closeness(), unscaled => closeness(wf_improved => false), harmonic())
ORDER BY unscaled DESC, id
LIMIT 3;
```

```text
┌───────┬───────────┬──────────┬──────────┐
│  id   │ closeness │ unscaled │ harmonic │
│ Int64 │  Float64  │ Float64  │ Float64  │
├───────┼───────────┼──────────┼──────────┤
│     5 │     0.091 │      1.0 │      3.0 │
│     6 │      0.03 │      1.0 │      1.0 │
│     8 │     0.091 │      1.0 │      3.0 │
└───────┴───────────┴──────────┴──────────┘
```

Unscaled, every member that reaches only its own contacts (all at distance 1) scores 1, whether it reaches three members or one; scaled, each scores by how much of the club it reaches.

## Closeness on a large graph

`closeness` searches from every node, which on a graph of millions of nodes takes hours. `sample => 0.001` searches from one node in a thousand instead, and estimates every node's score from its distances to those. `sample` and `seed` are as in `betweenness`: a fraction above 0 and at most 1, and the same `seed` picks the same nodes. On a large graph a number of nodes is easier to reason about: `sample_size => 1000` searches from 1,000 nodes, and is exact where the graph has no more than that. `betweenness`, `edge_betweenness`, `closeness` and `harmonic` take either one, not both. Here is the estimate from half of the characters of Les Misérables beside the exact score:

```sql
SELECT e.id, round(e.closeness, 3) AS exact, round(s.closeness, 3) AS estimate
FROM closeness(lesmis, direction => 'both') AS e
JOIN closeness(lesmis, direction => 'both', sample => 0.5, seed => 1) AS s ON s.id = e.id
ORDER BY exact DESC, e.id
LIMIT 4;
```

```text
┌────────────┬─────────┬──────────┐
│     id     │  exact  │ estimate │
│    Utf8    │ Float64 │ Float64  │
├────────────┼─────────┼──────────┤
│ Valjean    │   0.644 │    0.667 │
│ Marius     │   0.531 │    0.521 │
│ Javert     │   0.517 │    0.534 │
│ Thenardier │   0.517 │    0.514 │
└────────────┴─────────┴──────────┘
```

A notice states the error:

```text
ursa: closeness() is an estimate from 39 of 77 nodes: at 95% confidence, a node that reaches all 39 has its average distance within 1.69 of the exact one (33.9% of 5, the longest distance found), one that reaches a quarter of them within twice that, and the share of the nodes each reaches is within 33.9 points; a larger sample is closer
```

- **The error follows the number of nodes sampled**, hardly the size of the graph, so give a number of nodes on a large one: `sample_size => 1000` does as well on 300 million nodes as on 3 million. Four times the sample halves the error. The bound covers every node at once and most are much closer (Hoeffding's inequality, as in Eppstein and Wang, *Fast Approximation of Centrality*, 2004). It takes the longest distance found for the longest in the graph.
- **On a graph that is not connected**, or along the direction of its edges, a node may reach only some of the sampled nodes. Its score then rests on fewer distances, and a node that reaches only a handful of the graph can be far off: 0 if none of them was sampled, many times too high if one was. Its score is low either way, far below the most central.
- **Close scores can swap places.** On a network where most of the leading scores are within a percent or two of each other, a sample of 1,000 finds about two thirds of the exact top 100. To rank the most central nodes, take more candidates from the estimate than you need.

`sample => 1.0` is the exact score, without a notice.

`harmonic` takes `sample`, `sample_size` and `seed` too, and draws the same nodes for them. Its estimate is the sum of `1 / distance` over the sampled nodes, times the number of nodes over the number sampled:

```sql
SELECT e.id, round(e.harmonic, 1) AS exact, round(s.harmonic, 1) AS estimate
FROM harmonic(lesmis, direction => 'both') AS e
JOIN harmonic(lesmis, direction => 'both', sample_size => 40, seed => 1) AS s ON s.id = e.id
ORDER BY exact DESC, e.id
LIMIT 4;
```

```text
┌──────────┬─────────┬──────────┐
│    id    │  exact  │ estimate │
│   Utf8   │ Float64 │ Float64  │
├──────────┼─────────┼──────────┤
│ Valjean  │    55.7 │     56.5 │
│ Gavroche │    46.0 │     46.2 │
│ Marius   │    45.8 │     44.6 │
│ Javert   │    44.5 │     47.8 │
└──────────┴─────────┴──────────┘
```

```text
ursa: harmonic() is an estimate from 40 of 77 nodes: at 95% confidence, every score is within 24.4 of the exact one (31.7% of 77, the number of nodes); a larger sample is closer
```

- **It is right on average for every node**: over many seeds the mean of the estimates is the exact score, whatever the graph's pieces and whichever way its edges run. An isolated node, or one whose edges all run the wrong way, scores 0, as it does exactly.
- **The bound is one number for all the nodes**, a share of the largest score there could be: every node at distance 1, or with a weight at the shortest distance found. So it says much about the central nodes and little about those with low scores: a node that reaches a handful of others is 0 when none of them is drawn, and too high when one is.
- **All the scores share the scale.** When by chance the sample holds more isolated nodes than its share, every score is low by the same factor, and the ranking is not affected.

### The most central nodes of a large graph

`closeness` searches the graph from every node, which on millions of nodes takes hours. Often only the top of the list matters. `closeness_top_k` returns the `k` nodes of highest closeness with their exact scores, and gives up on a node as soon as its score cannot be among the `k` best:

```sql
SELECT rank, id, round(closeness, 4) AS closeness
FROM closeness_top_k(karate, k => 5, direction => 'both')
ORDER BY rank;
```

```text
┌───────┬───────┬───────────┐
│ rank  │  id   │ closeness │
│ Int64 │ Int64 │  Float64  │
├───────┼───────┼───────────┤
│     1 │     0 │     0.569 │
│     2 │     2 │    0.5593 │
│     3 │    33 │      0.55 │
│     4 │    31 │     0.541 │
│     5 │     8 │    0.5156 │
└───────┴───────┴───────────┘
```

These are the rows of `closeness(karate, direction => 'both')` ordered by score, down to the last bit of each. A tie goes to the first in the graph's node order, so the rows are the same on every run and any number of threads. `harmonic_top_k` does the same for `harmonic`. Both take their function's `weight`, `direction` and, for closeness, `wf_improved`.

- **When to use which.** For the most central nodes, use `closeness_top_k`: it is exact. For a score for every node of a large graph, to join, average or plot, use `closeness(g, sample => ...)` (above): it is an estimate, and near the top, where scores are close together, its order can be wrong. On a graph of up to some ten thousand nodes, plain `closeness` is quick enough for both.
- **How much it saves** depends on the graph. Where a few nodes stand out, as in most social and web networks, nearly every node is ruled out by its neighbourhood alone: on a random graph with hubs (R-MAT, 1 million nodes, 10 million edges, read both ways) the top 10 take 15 seconds on 4 cores and the top 100 take 16, where `closeness` takes 47 minutes. Where most nodes score about the same, much less is ruled out, and it can take minutes or, at worst, about as long as `closeness`: a grid, a road network, or a large directed graph with edges placed evenly at random. With a `weight` less is ruled out too.
- **A disconnected graph:** the scores are `closeness`' own, so with the default scaling a node of a small component ranks low. With `wf_improved => false` it can come first.
- **Isolated nodes** score 0 and come last: they appear only when `k` is larger than the number of nodes that reach another. With `k` at the number of nodes or above, every node has a row.
- **Self-loops and parallel edges** change nothing. With a weight, the lightest of parallel edges counts.

## Strength, eigenvector and Katz

`strength` is the weighted degree: the total weight of a node's edges, in the direction asked (NetworkX's `G.degree(weight=...)`). On a route network weighted by passengers it is the passengers through each airport; without a weight it is `degree`, as a number. The characters of Les Misérables who share the most scenes:

```sql
SELECT id, strength
FROM strength(lesmis, weight => weight, direction => 'both')
ORDER BY strength DESC
LIMIT 3;
```

```text
┌──────────┬──────────┐
│    id    │ strength │
│   Utf8   │ Float64  │
├──────────┼──────────┤
│ Valjean  │    158.0 │
│ Marius   │    104.0 │
│ Enjolras │     91.0 │
└──────────┴──────────┘
```

`eigenvector` scores a node by the scores of the nodes that link to it: central when central nodes point to it. `katz` counts every walk into a node, a walk of `k` edges weighted `alpha^k`, plus 1 for the node itself, so every node scores, where `eigenvector` gives most nodes of a directed graph that is not strongly connected a score near 0. Both follow NetworkX (`eigenvector_centrality` and `katz_centrality` with `beta = 1`): a node sums over its in-edges, times the weight, and the scores are scaled to unit length. `direction => 'in'` sums over the out-edges instead, and `'both'` reads the graph as undirected, which is what most questions about a network of ties want:

```sql
SELECT id, round(eigenvector, 4) AS eigenvector, round(katz, 4) AS katz,
       round(pagerank, 4) AS pagerank
FROM algorithms(karate, eigenvector(direction => 'both'), katz(direction => 'both'),
                pagerank(direction => 'both'))
ORDER BY eigenvector DESC
LIMIT 4;
```

```text
┌───────┬─────────────┬─────────┬──────────┐
│  id   │ eigenvector │  katz   │ pagerank │
│ Int64 │   Float64   │ Float64 │ Float64  │
├───────┼─────────────┼─────────┼──────────┤
│    33 │      0.3734 │  0.3314 │   0.1009 │
│     0 │      0.3555 │  0.3213 │    0.097 │
│     2 │      0.3172 │  0.2658 │   0.0571 │
│    32 │      0.3086 │  0.2751 │   0.0717 │
└───────┴─────────────┴─────────┴──────────┘
```

Both stop as `pagerank` does (see below). `katz` converges only when `alpha` (0.1 by default) is below 1 over the largest eigenvalue of the adjacency; with a larger one the scores grow without bound, and the call stops after a few rounds with a notice that says so.

## Normalized scores

A raw betweenness or degree grows with the graph, so scores of two graphs do not compare. `normalized => true` divides by the most the score could be among as many nodes, with NetworkX's factors, for a graph of `n` nodes:

| Function | Divided by | With `direction => 'both'` |
| --- | --- | --- |
| `degree` | `n - 1` | `n - 1` |
| `betweenness` | `(n - 1)(n - 2)` | `(n - 1)(n - 2) / 2` |
| `betweenness`, `endpoints => true` | `n(n - 1)` | `n(n - 1) / 2` |
| `edge_betweenness` | `n(n - 1)` | `n(n - 1) / 2` |

Every node of the graph counts in `n`, isolated ones and other components too; a node left out with `exclude` does not. `degree(g, normalized => true)` is degree centrality, a `DOUBLE` rather than an integer. Parallel edges and self-loops each count in a degree, so they can take it past 1. The default is `normalized => false`.

`endpoints => true` counts the two ends of each shortest path as on it, so a node of `betweenness` also scores the pairs it is one of: one for each node it reaches and each node that reaches it (half that with `'both'`, where the two are the same pairs). An isolated node still scores 0.

```sql
SELECT id, degree, round(betweenness, 3) AS betweenness
FROM degree(karate, direction => 'both', normalized => true)
JOIN betweenness(karate, direction => 'both', normalized => true) USING (id)
ORDER BY betweenness DESC
LIMIT 3;
```

```text
┌───────┬─────────────────────┬─────────────┐
│  id   │       degree        │ betweenness │
│ Int64 │       Float64       │   Float64   │
├───────┼─────────────────────┼─────────────┤
│     0 │ 0.48484848484848486 │       0.438 │
│    33 │  0.5151515151515151 │       0.304 │
│    32 │ 0.36363636363636365 │       0.145 │
└───────┴─────────────────────┴─────────────┘
```

## Eccentricity, radius and centre

`eccentricity` gives each node the most edges on a shortest path from it to any node it reaches: how far it is from the farthest part of the network. The largest is the diameter, the smallest the radius, and the nodes at the radius are the centre, the places from which everywhere is quickest to reach:

```sql
SELECT min(eccentricity) AS radius, max(eccentricity) AS diameter, count(*) FILTER (WHERE eccentricity = 3) AS central
FROM eccentricity(karate, direction => 'both');
```

```text
┌────────┬──────────┬─────────┐
│ radius │ diameter │ central │
│ UInt32 │  UInt32  │  Int64  │
├────────┼──────────┼─────────┤
│      3 │        5 │       8 │
└────────┴──────────┴─────────┘
```

NetworkX's `eccentricity` refuses a graph that is not (strongly) connected. Here, as in igraph, a node counts only the nodes it reaches, so with `direction => 'out'` a node with no way out has 0. It is one breadth-first search per node, in parallel, without weights.

## Hubs and authorities

`hits` gives every node two scores (Kleinberg's HITS, NetworkX's `hits`). A good *authority* is linked to by good hubs, and a good *hub* links to good authorities. Each round, a node's authority is the sum of the hub scores of the nodes linking to it, and its hub score the sum of the authorities it links to, each times the edge weight. Edges are read as stored, so on a network of flows a hub is where traffic goes out to the places that matter, and an authority where it comes in from them. Both columns sum to 1.

A few routes by month, with made-up passenger counts, serve here and in the [partition](#one-run-per-month-partition) section below:

```sql
CREATE VIEW routes AS SELECT * FROM (VALUES
  (202601, 'DEN', 'ORD', 900), (202601, 'ORD', 'DEN', 850), (202601, 'DEN', 'SFO', 700),
  (202601, 'SFO', 'DEN', 650), (202601, 'ORD', 'JFK', 800), (202601, 'JFK', 'ORD', 820),
  (202601, 'GUC', 'DEN', 120), (202601, 'DEN', 'GUC', 110), (202601, 'JFK', 'PBI', 600),
  (202601, 'PBI', 'JFK', 580), (202601, 'ORD', 'PBI', 300),
  (202607, 'DEN', 'ORD', 950), (202607, 'ORD', 'DEN', 940), (202607, 'DEN', 'SFO', 800),
  (202607, 'SFO', 'DEN', 790), (202607, 'ORD', 'JFK', 850), (202607, 'JFK', 'ORD', 860),
  (202607, 'GUC', 'DEN', 40), (202607, 'DEN', 'GUC', 30), (202607, 'JFK', 'PBI', 150),
  (202607, 'PBI', 'JFK', 160), (202607, 'SFO', 'ANC', 400), (202607, 'ANC', 'SFO', 380)
) AS t(ym, src, dst, passengers);
CREATE PROPERTY GRAPH flights EDGE TABLES (routes SOURCE KEY (src) DESTINATION KEY (dst));
```

```sql
SELECT id, round(hub, 3) AS hub, round(authority, 3) AS authority
FROM hits(flights, weight => passengers)
ORDER BY hub DESC;
```

```text
┌──────┬─────────┬───────────┐
│  id  │   hub   │ authority │
│ Utf8 │ Float64 │  Float64  │
├──────┼─────────┼───────────┤
│ DEN  │   0.435 │     0.115 │
│ JFK  │   0.305 │     0.083 │
│ ORD  │   0.137 │     0.452 │
│ SFO  │   0.062 │     0.228 │
│ ANC  │   0.032 │     0.009 │
│ PBI  │   0.023 │     0.093 │
│ GUC  │   0.007 │     0.021 │
└──────┴─────────┴───────────┘
```

Denver is the strongest hub: it sends the most passengers to the airports that take in the most. Chicago O'Hare is the strongest authority. `max_iter` (100) and `tol` (1e-8) are NetworkX's, and so is the stop: once a round changes the hub scores by less than `tol` in total. A run that reaches `max_iter` first says so in a notice.

## Converged and exact answers

A function whose default gives an answer that is not final says so in a notice: a line on stderr starting `ursa: `, beside the result, whether the function runs alone or in `algorithms(...)`. `SET ursa.notices = 'off'` silences them.

- **`pagerank`** iterates until an iteration changes the scores by less than `tol` in total (the L1 change, the scores summing to 1), or `max_iter` iterations. The defaults, `max_iter => 100` and `tol => 1e-6`, are NetworkX's values, and the stop is the one most graph engines use (cuGraph, graph-tool, the GAP benchmark), which leaves the scores within about 1e-5 of converged in total, on a graph of any size. NetworkX stops at node count × `tol` instead, which loosens as the graph grows: on a graph of a few thousand nodes its default scores can be a percent short of converged. To match NetworkX's default scores exactly, pass `tol => 1e-6 * <node count>`; to compare converged scores, give NetworkX `tol=1e-6 / <node count>`. A run that reaches `max_iter` first returns the scores it has, with a notice:

  ```text
  ursa: pagerank() did not converge in 100 iterations (max_iter => 100), so its scores are approximate; pass a larger max_iter, such as max_iter => 1000
  ```

- **`personalized_pagerank`** stops as `pagerank` does, with the same notice (one, however many seeds, with `per_seed => true`).
- **`hits`** stops once a round changes the hub scores by less than `tol` (1e-8) in total, NetworkX's own stop, or at `max_iter => 100` rounds, with the same notice.
- **`eigenvector`** and **`katz`** stop as `pagerank` does, once a round changes the scores by less than `tol` (1e-6) in total, or at `max_iter => 1000` rounds, with the same notice. NetworkX's stop is again node count × `tol`.
- **`trophic_level`** and **`trophic_incoherence`** stop once every level is within `tol` (1e-12) times the largest of the exact one, or at `max_iter => 1000` iterations, with the same notice. They also say how many nodes have no level ([below](#how-hierarchical-is-it)).
- **`algebraic_connectivity`** and **`fiedler`** stop once the residual `|Lx - ax|` is at most `tol` (1e-6) times the eigenvalue `a`, or at `max_iter => 1000` iterations, with the same notice. Stopped early, the value is too large, never too small.
- **`label_propagation`** sweeps until a sweep changes no label, or `max_iter => 100` sweeps, with the same notice if labels are still changing. With `synchronous => true` more rounds may never settle it ([above](#labels-in-rounds-as-ldbc-graphalytics-defines-them)). The first spread of known `labels` is not a sweep, and always finishes.
- **`diameter`** is exact by default when a breadth-first search from every node takes at most 2^30 node and edge visits (every graph of up to 4,096 nodes and 258,000 edges, more nodes on sparser graphs). On a larger graph it is a lower bound from 128 sources, with a notice that says so; `approximate => false` gives the exact diameter on any graph, and `approximate => true` always gives the bound, without a notice.
- **`reaching_centrality`** and **`global_reaching_centrality`** are exact by default unless that could take more than 2^36 node and edge visits; then they are an estimate from 4,096 nodes, with a notice. `sample => 1.0` is always exact.

**A fixed number of iterations**, such as the ten rounds of LDBC Graphalytics' PageRank, is `tol => 0`: `pagerank(g, max_iter => 10, tol => 0)`. No change is below 0, so the run always does `max_iter` rounds, and as that is what you asked for it has no notice. The same goes for `personalized_pagerank`, `hits`, `eigenvector` and `katz` (which still says when its scores grow without bound). It does not for `trophic_level`, `trophic_incoherence`, `algebraic_connectivity` and `fiedler`: with `tol => 0` they stop once rounding allows no better, so one that reaches `max_iter` first is not done, and says so.

An answer that is approximate because you asked for it, such as `betweenness(sample => 0.1)` or `avg_path_length(sample => 0.1)`, has no notice. `closeness` and `harmonic` with a `sample` or a `sample_size` are the exception: the notice states [how far off they may be](#closeness-on-a-large-graph).

## Aggregate over neighbours

`neighbors_agg` aggregates a value of each node over its neighbours, one row per node. `attribute =>` takes an expression over the node table, and `agg =>` is `mean` (the default), `sum`, `min`, `max`, `count` or `n_unique`. Some members have friends in both clubs; this counts them, by club:

```sql
SELECT club, count(*) AS members
FROM karate.nodes
JOIN neighbors_agg(karate, attribute => club, agg => 'n_unique', direction => 'both') USING (id)
WHERE neighbors_agg = 2
GROUP BY club
ORDER BY club;
```

```text
┌─────────┬─────────┐
│  club   │ members │
│  Utf8   │  Int64  │
├─────────┼─────────┤
│ Mr. Hi  │       6 │
│ Officer │       7 │
└─────────┴─────────┘
```

`values =>` takes any query of two columns, node ids then values, so the values can come from another algorithm.

## Dense groups

Three functions find the parts of a graph where everyone knows everyone, or nearly. All read the graph as undirected and simple, as `triangle_count` does: one edge for each pair of nodes joined either way, however many rows join them, and no self-loops. Each connected component is read on its own.

`edge_support` counts the triangles each edge is in: how many neighbours its two ends have in common. A friendship of high support is inside a group; one of support 0 joins two people with no friend in common. It returns one row per edge, `src`, `dst` and `edge` as `bridges` does, then `support`, in edge-table order. An edge stored both ways or more than once is one row, named by its first row in the edge table, and a self-loop has none. The most embedded friendship in the karate club is between the president, node 33, and node 32:

```sql
SELECT * FROM edge_support(karate)
ORDER BY support DESC, edge
LIMIT 3;
```

```text
┌───────┬───────┬───────┬─────────┐
│  src  │  dst  │ edge  │ support │
│ Int64 │ Int64 │ Int64 │ UInt32  │
├───────┼───────┼───────┼─────────┤
│    32 │    33 │    77 │      10 │
│     0 │     1 │     0 │       7 │
│     0 │     2 │     1 │       5 │
└───────┴───────┴───────┴─────────┘
```

`truss_number` is the largest `k` such that the edge is in the k-truss: the largest part of the graph in which every edge is in at least `k - 2` triangles of that part. It is to edges what `core_number` is to nodes, and stricter: a k-core only asks that each node has `k` neighbours in it, a k-truss that each tie is backed by common neighbours, so a k-truss is always inside the (k - 1)-core. An edge in no triangle has truss number 2, and a clique of `k` nodes is in the k-truss. `WHERE truss_number >= k` gives the k-truss, as `WHERE core_number >= k` gives the k-core. The rows are `edge_support`'s. The club's 5-truss, the group around the instructor:

```sql
SELECT src, dst, truss_number
FROM truss_number(karate)
WHERE truss_number >= 5
ORDER BY edge;
```

```text
┌───────┬───────┬──────────────┐
│  src  │  dst  │ truss_number │
│ Int64 │ Int64 │    UInt32    │
├───────┼───────┼──────────────┤
│     0 │     1 │            5 │
│     0 │     2 │            5 │
│     0 │     3 │            5 │
│     0 │     7 │            5 │
│     0 │    13 │            5 │
│     1 │     2 │            5 │
│     1 │     3 │            5 │
│     1 │     7 │            5 │
│     1 │    13 │            5 │
│     2 │     3 │            5 │
│     2 │     7 │            5 │
│     2 │    13 │            5 │
│     3 │     7 │            5 │
│     3 │    13 │            5 │
└───────┴───────┴──────────────┘
```

`maximal_cliques` lists the groups whose members are all joined to each other, and that no other node could be added to. Each clique has one row per member: `clique`, its number from 0, `size`, how many members it has, and `id`, the member. `min_size` leaves out those of fewer nodes; the default is 3, 2 adds the edges in no triangle, and 1 the isolated nodes. Cliques overlap, so a node can be in several. The club's largest:

```sql
SELECT clique, size, array_agg(id ORDER BY id) AS members
FROM maximal_cliques(karate, min_size => 4)
GROUP BY clique, size
ORDER BY clique;
```

```text
┌────────┬───────┬──────────────────┐
│ clique │ size  │     members      │
│ Int64  │ Int64 │   List(Int64)    │
├────────┼───────┼──────────────────┤
│      0 │     5 │ [0, 1, 2, 3, 7]  │
│      1 │     5 │ [0, 1, 2, 3, 13] │
│      2 │     4 │ [8, 30, 32, 33]  │
│      3 │     4 │ [23, 29, 32, 33] │
└────────┴───────┴──────────────────┘
```

The cliques are numbered in the graph's node order (the node table's, or without one, the order the edges first name the nodes): by their first member, then by their second, and so on. The numbers are the same on every run, but not with another `min_size` or `exclude`.

A dense graph can have exponentially many maximal cliques. `max_cliques`, 1,000,000 by default, is the most the call returns; if there are more it stops with an error and returns none of them, as a part of the list could miss the largest. Raise `min_size` for fewer, or `max_cliques` for them all. Where groups are dense but not complete, `truss_number` finds them at a predictable cost.

NetworkX has these as `nx.k_truss(U, k)`, one `k` at a time, and `nx.find_cliques(U)`. The first two run on their own, not inside `algorithms`, as their rows are edges.

## Structural holes and local bridges

Who stands between groups that are not joined otherwise? A gap between two groups is a structural hole (Burt 1992), and a node with ties on both sides of one is a broker: what one group knows reaches the other through it. Three functions score the nodes, and one finds the edges that span the gaps.

`constraint` says how far a node's ties all lead back to the same people. It is low for a broker, whose neighbours are strangers to each other, and high for a node with few ties or whose neighbours are tied together. `effective_size` is the number of a node's neighbours less how redundant they are, being tied to each other: 10 for a node with 10 neighbours who are strangers, 1 for a member of a clique of any size. Its second column, `efficiency`, is `effective_size` over the number of neighbours. The club's least constrained members are its brokers:

```sql
SELECT c.id, round(c.constraint, 3) AS constraint, round(e.effective_size, 2) AS effective_size,
       round(e.efficiency, 2) AS efficiency
FROM constraint(karate) c
JOIN effective_size(karate) e USING (id)
ORDER BY c.constraint
LIMIT 4;
```

```text
┌───────┬────────────┬────────────────┬────────────┐
│  id   │ constraint │ effective_size │ efficiency │
│ Int64 │  Float64   │    Float64     │  Float64   │
├───────┼────────────┼────────────────┼────────────┤
│     0 │      0.155 │          13.75 │       0.86 │
│    33 │      0.156 │          15.24 │        0.9 │
│     2 │      0.185 │            7.8 │       0.78 │
│    31 │      0.245 │            5.0 │       0.83 │
└───────┴────────────┴────────────────┴────────────┘
```

Both weigh a tie by the rows between its two nodes, whichever way they run. Without a weight, a pair joined one way is a tie of 1 and a pair joined both ways a tie of 2, however many rows run each way; so store an undirected edge once, or every edge both ways, but do not mix the two. With `weight => ...`, a strength, a tie is the total weight of its rows, and a total of 0 is no tie. Self-loops are left out. A node with no tie has NULL in every column.

They are NetworkX's `constraint(G, weight=...)` and `effective_size(G, nodes=G, weight=...)`, on a graph without self-loops whose edges weigh their rows' total. Pass NetworkX the `nodes`: without them, NetworkX 3.7 with a recent SciPy divides each tie by the strongest tie of the wrong node, and its effective sizes are off wherever ties differ in weight.

`local_efficiency` asks how well a node's neighbours would reach each other if it were gone: the mean, over the pairs of its neighbours, of 1 over the distance between them along paths through its neighbours only (Latora and Marchiori 2001). It is 1 when they are all tied to each other and 0 when none are, and is never below `clustering_coefficient`, which counts only the pairs tied directly. A node of fewer than two neighbours, an isolated one included, has 0. The mean over the nodes is the graph's local efficiency, NetworkX's `local_efficiency(U)`:

```sql
SELECT round(avg(local_efficiency), 3) AS local_efficiency
FROM local_efficiency(karate);
```

```text
┌──────────────────┐
│ local_efficiency │
│     Float64      │
├──────────────────┤
│            0.645 │
└──────────────────┘
```

`local_bridges` returns the edges whose two ends have no neighbour in common, one row per edge in `edge_support`'s rows, each with its `span`: how many steps apart the ends would be without the edge, at least 3. A tie of long span is a shortcut between distant parts of the graph (Granovetter's weak tie). Where no other path is left `span` is NULL (NetworkX's infinity): the edge is the only tie between two parts. In the club all but one are short detours:

```sql
SELECT span, count(*) AS edges
FROM local_bridges(karate)
GROUP BY span
ORDER BY span;
```

```text
┌────────┬───────┐
│  span  │ edges │
│ UInt32 │ Int64 │
├────────┼───────┤
│      3 │    10 │
│   NULL │     1 │
└────────┴───────┘
```

`local_efficiency` and `local_bridges` read the graph as undirected and simple: one edge for each pair of nodes, however many rows join them, and no self-loops. So two rows the same way between two parts are one local bridge of NULL span, where `bridges` counts two edges and neither a bridge. Every measure looks only around a node or an edge, so a graph in several components needs no care: each gets the values it would have alone.

`constraint`, `effective_size` and `local_efficiency` run inside `algorithms`; `local_bridges`, whose rows are edges, runs on its own. The first two read every triangle from each of its corners, both ways round, so on a large graph with big hubs they take many times as long as `triangle_count`. `local_efficiency` searches among the neighbours of every node, which is slow at a hub of many thousands, and `local_bridges` searches the graph around every edge it returns, which is slow on a large graph with few triangles; `edge_support(g)` with `WHERE support = 0` gives the same edges without their spans.

## Brokerage roles between groups

A department, a country, a party: when the nodes are in groups you know, a go-between can be named by whom it stands between. `brokerage_roles` counts, for each node `b`, the chains `a -> b -> c` in which `a` has no edge to `c`, so that what passes between them passes through someone like `b` (Gould and Fernandez 1989). Each chain counts once, in one of five columns, by the groups of the three:

| Column           | `a -> b -> c`                                                                                  |
| ---------------- | ---------------------------------------------------------------------------------------------- |
| `coordinator`    | all three in one group                                                                         |
| `itinerant`      | `a` and `c` in one group, `b` in another (also called a consultant)                            |
| `gatekeeper`     | `b` and `c` in one group, `a` in another: `b` decides what comes in                            |
| `representative` | `a` and `b` in one group, `c` in another: `b` speaks for the group                             |
| `liaison`        | three different groups                                                                         |

`total` is their sum. `groups` is a query of each node's id and its group, of any type. Here requests go from person to person, in three teams:

```sql
CREATE VIEW staff AS SELECT * FROM (VALUES
  ('ana', 'sales'), ('ben', 'sales'), ('cho', 'legal'),
  ('dev', 'legal'), ('eli', 'build'), ('fay', 'build')
) AS t(name, team);
CREATE VIEW requests AS SELECT * FROM (VALUES
  ('ana', 'ben'), ('ben', 'cho'), ('cho', 'dev'), ('cho', 'eli'),
  ('dev', 'eli'), ('eli', 'fay'), ('cho', 'ana')
) AS t(asker, asked);
CREATE PROPERTY GRAPH office
  VERTEX TABLES (staff KEY (name))
  EDGE TABLES (requests SOURCE KEY (asker) DESTINATION KEY (asked));

SELECT id, team, coordinator, itinerant, gatekeeper, representative, liaison, total
FROM brokerage_roles(office, groups => (SELECT name, team FROM staff)) r
JOIN staff ON name = id
ORDER BY total DESC, id;
```

```text
┌──────┬───────┬─────────────┬───────────┬────────────┬────────────────┬─────────┬───────┐
│  id  │ team  │ coordinator │ itinerant │ gatekeeper │ representative │ liaison │ total │
│ Utf8 │ Utf8  │    Int64    │   Int64   │   Int64    │     Int64      │  Int64  │ Int64 │
├──────┼───────┼─────────────┼───────────┼────────────┼────────────────┼─────────┼───────┤
│ cho  │ legal │           0 │         1 │          1 │              0 │       1 │     3 │
│ eli  │ build │           0 │         0 │          2 │              0 │       0 │     2 │
│ ana  │ sales │           0 │         0 │          1 │              0 │       0 │     1 │
│ ben  │ sales │           0 │         0 │          0 │              1 │       0 │     1 │
│ dev  │ legal │           0 │         0 │          0 │              0 │       0 │     0 │
│ fay  │ build │           0 │         0 │          0 │              0 │       0 │     0 │
└──────┴───────┴─────────────┴───────────┴────────────┴────────────────┴─────────┴───────┘
```

`cho` passes sales' requests on, to a colleague (gatekeeper), to the builders (liaison) and back to sales (itinerant). That `cho` asks both `dev` and `eli` is why `dev` brokers nothing: `cho` reaches `eli` without `dev`.

- **It reads each edge the way it is stored**, and counts chains of three different nodes. An edge back, from `c` to `a`, closes nothing. For an undirected graph, store every edge both ways: each chain then counts once from either end, so `gatekeeper` equals `representative`, and `total` is twice the number of pairs of neighbours not joined to each other.
- **It is unweighted.** Rows that repeat an edge are one edge, and self-loops are left out.
- **A node without a group**, one the query leaves out or gives NULL, has NULL in every column, and no chain with it at either end is counted for anyone. A notice says how many nodes have none.
- **A node that brokers nothing has 0**, an isolated one included. A chain lies within one component, so a graph in several gives each node what it would have alone.

The counts grow with a node's in-degree times its out-degree, so compare roles as shares of `total`, or nodes of like degree. `brokerage_roles` runs on its own, not inside `algorithms`.

### More than chance would give

A count says nothing about chance: a large group makes more coordinators, whoever is in it. `expected => true` adds what chance would give, ten columns after `total`. `<role>_expected` is the count to expect if the groups were dealt out again at random among the other nodes, and `<role>_z` is how many standard deviations the count is above that. Divide the two counts for a ratio:

```sql
SELECT id, gatekeeper, round(gatekeeper_expected, 2) AS expected,
       round(gatekeeper / gatekeeper_expected, 2) AS ratio, round(gatekeeper_z, 2) AS z
FROM brokerage_roles(office, groups => (SELECT name, team FROM staff), expected => true)
WHERE total > 0
ORDER BY z DESC, id;
```

```text
┌──────┬────────────┬──────────┬─────────┬─────────┐
│  id  │ gatekeeper │ expected │  ratio  │    z    │
│ Utf8 │   Int64    │ Float64  │ Float64 │ Float64 │
├──────┼────────────┼──────────┼─────────┼─────────┤
│ ana  │          1 │      0.2 │     5.0 │     2.0 │
│ eli  │          2 │      0.4 │     5.0 │     2.0 │
│ cho  │          1 │      0.6 │    1.67 │    0.82 │
│ ben  │          0 │      0.2 │     0.0 │    -0.5 │
└──────┴────────────┴──────────┴─────────┴─────────┘
```

- **What is random.** The graph stays as it is, and so do the size of every group and the broker's own group. Every way to deal the groups out among the other nodes is as likely. The mean and the standard deviation are exact, over all those ways, not a simulation. The five expected counts add up to `total`, which the groups do not change.
- **NULL.** A `_z` is NULL where the count is the same however the groups fall: for a node that brokers nothing, for a role it cannot have (nobody is a coordinator in a group of two), or when all are in one group. A node without a group has NULL in all ten, and is dealt none.
- **Reading a z.** The counts are far from a normal distribution when a node has few chains or a group is small, so take a `_z` as a scale to rank by, not as a p-value.
- **R's `sna::brokerage` asks another question.** It too keeps the broker's own group, but it compares with a random graph of the same number of nodes and edges, so its `exp.nli` also depends on how dense the graph is, and is the same for every node of a group. Its shares are the same: `<role>_expected / total` is the role's `exp.nli` over the one for `t`. Its `z.nli` therefore differs from `_z`: a node with many edges has high ones in every role.
- **Cost.** It goes over the triangles a second time and counts more at each, so a call takes about three times as long.

## Colouring and independent sets

What is the fewest time slots so that no student has two exams at once? Which jobs can run together? Both start from a conflict graph, whose edges join the things that clash. `coloring` gives each node a colour, a number from 0, such that no edge joins two nodes of the same one: each colour is a slot. `independent_set` picks nodes no two of which are joined.

Two exams clash when a student takes both:

```sql
CREATE VIEW enrolments AS SELECT * FROM (VALUES
  ('ana', 'algebra'), ('ana', 'biology'), ('ana', 'chemistry'),
  ('ben', 'algebra'), ('ben', 'drama'),
  ('cal', 'biology'), ('cal', 'economics'),
  ('dee', 'drama'), ('dee', 'economics'),
  ('eli', 'french')) AS t(student, exam);
CREATE VIEW exams AS SELECT DISTINCT exam FROM enrolments ORDER BY exam;
CREATE VIEW clashes AS
SELECT DISTINCT a.exam AS src, b.exam AS dst
FROM enrolments a JOIN enrolments b ON a.student = b.student AND a.exam < b.exam;
CREATE PROPERTY GRAPH timetable
  VERTEX TABLES (exams KEY (exam))
  EDGE TABLES (clashes SOURCE KEY (src) REFERENCES exams (exam)
                       DESTINATION KEY (dst) REFERENCES exams (exam));

SELECT color AS slot, array_agg(id ORDER BY id) AS exams
FROM coloring(timetable, strategy => 'dsatur')
GROUP BY color
ORDER BY color;
```

```text
┌────────┬──────────────────────────────┐
│  slot  │            exams             │
│ UInt32 │          List(Utf8)          │
├────────┼──────────────────────────────┤
│      0 │ [algebra, economics, french] │
│      1 │ [biology, drama]             │
│      2 │ [chemistry]                  │
└────────┴──────────────────────────────┘
```

`max(color) + 1` is the number of colours used. It is not always the fewest possible, which is hard to find on a large graph: `coloring` takes the nodes one at a time and gives each the smallest colour none of its neighbours has yet. How many it uses depends on the order, the `strategy`. Every tie goes to the node first in the graph's node order (the node table's, or without one, the order the edges first name the nodes):

- **`'largest_first'`**, the default: most neighbours first. The fastest.
- **`'smallest_last'`**: the last node is one with the fewest neighbours, the one before it has the fewest among the rest, and so on. It never uses more than the largest `core_number` plus 1.
- **`'dsatur'`**: next, the node whose neighbours have the most different colours already, then the one with the most neighbours. It often uses the fewest, and never more than 2 on a bipartite graph, one that two colours are enough for.

A clique needs a colour for each member, so the largest `size` in `maximal_cliques` is a lower bound: when it equals `max(color) + 1`, no colouring has fewer. Above, algebra, biology and chemistry all clash, so three slots are the fewest.

`independent_set` returns one row per node, true for the nodes chosen: no two share an edge, and no other node could be added. Which exams can be held at the same time?

```sql
SELECT id FROM independent_set(timetable)
WHERE independent_set
ORDER BY id;
```

```text
┌───────────┐
│    id     │
│   Utf8    │
├───────────┤
│ chemistry │
│ drama     │
│ french    │
└───────────┘
```

It takes the nodes with the fewest neighbours first, ties by node order, and each joins unless a neighbour has. The set is maximal, not always the largest there is, which is as hard to find as the fewest colours. `seed => n` takes the nodes in a random order instead: another seed, another set. A random set is usually a little smaller, but the largest of many can beat the default.

The nodes left out are a vertex cover: every edge has at least one end among them. So this is a set of exams such that moving them all would end every clash:

```sql
SELECT id FROM independent_set(timetable) WHERE NOT independent_set ORDER BY id;
```

```text
┌───────────┐
│    id     │
│   Utf8    │
├───────────┤
│ algebra   │
│ biology   │
│ economics │
└───────────┘
```

Both read the graph as undirected and simple: rows either way between two nodes are one edge, and self-loops are ignored, though a node joined to itself could strictly have no colour. A node with no edge has colour 0 and is always in the set. Components do not affect each other's validity, and each starts from colour 0. Both run inside `algorithms`, and each node depends on those before it, so they use one thread once the graph is read; the result is the same on any number.

They are NetworkX's `greedy_color(U, strategy=...)`, where `'dsatur'` is `'saturation_largest_first'`, and `maximal_independent_set(U)`; igraph's `vertex_coloring_greedy` and Neo4j GDS's `gds.k1coloring` answer the first question too.

## Weak points

Which single node or edge, if it closed, would cut part of the network off? `articulation_points` answers for nodes, `bridges` for edges, and `core_number` says how deep inside the network's dense core each node sits. All three read the edges as undirected, whatever their direction, and work on each connected component on its own: on a graph of several components, a node can only cut off part of its own.

`articulation_points` returns one row per node. `articulation_point` is true when removing the node splits its component; `pieces` is how many parts the component falls into without it (1 when nothing is cut off, 0 for a node on no edge); `stranded` is how many of the component's other nodes end up outside the largest of those parts. In the karate club, one member holds part of the club together:

```sql
SELECT id, pieces, stranded
FROM articulation_points(karate)
WHERE articulation_point;
```

```text
┌───────┬────────┬──────────┐
│  id   │ pieces │ stranded │
│ Int64 │ UInt32 │  UInt32  │
├───────┼────────┼──────────┤
│     0 │      3 │        6 │
└───────┴────────┴──────────┘
```

Give `articulation_points` a weight per node and it also returns `stranded_weight`, the total weight of the nodes `stranded` counts: passengers stranded, not just airports. The weights are `values => (SELECT id, value FROM ...)`, a query of node ids and numbers, or `attribute => <expr>`, an expression over the graph's node table, as `neighbors_agg` takes its values. A node with no value weighs nothing. Of several parts of the same size, the heaviest counts as the largest. Weighing each member by its number of ties:

```sql
SELECT id, stranded, stranded_weight
FROM articulation_points(karate, values => (SELECT id, degree FROM degree(karate, direction => 'both')))
WHERE articulation_point;
```

```text
┌───────┬──────────┬─────────────────┐
│  id   │ stranded │ stranded_weight │
│ Int64 │  UInt32  │     Float64     │
├───────┼──────────┼─────────────────┤
│     0 │        6 │            17.0 │
└───────┴──────────┴─────────────────┘
```

`bridges` returns one row per edge whose removal splits a component: its ends, `src` and `dst`, and `edge`, its row in the edge table (counting from 0), so it joins back to the edge table's columns. Rows between the same two nodes are one edge when they run opposite ways (a two-way road stored as two rows), and two when they run the same way, which is then no bridge, as losing one leaves the other. A self-loop is never a bridge. The rows are in edge-table order, and `src` and `dst` are the first such row's:

```sql
SELECT * FROM bridges(karate);
```

```text
┌───────┬───────┬───────┐
│  src  │  dst  │ edge  │
│ Int64 │ Int64 │ Int64 │
├───────┼───────┼───────┤
│     0 │    11 │     9 │
└───────┴───────┴───────┘
```

`core_number` is the largest `k` such that the node is in the k-core: the largest part of the graph in which every node has at least `k` neighbours. Unlike `degree`, it counts each neighbour once, and ignores self-loops. Peripheral members have low core numbers, the club's tightly knit centre high ones:

```sql
SELECT core_number, count(*) AS members
FROM core_number(karate)
GROUP BY core_number
ORDER BY core_number DESC;
```

```text
┌─────────────┬─────────┐
│ core_number │ members │
│   UInt32    │  Int64  │
├─────────────┼─────────┤
│           4 │      10 │
│           3 │      12 │
│           2 │      11 │
│           1 │       1 │
└─────────────┴─────────┘
```

`articulation_points` and `core_number` run inside `algorithms` like any per-node function; `bridges`, whose rows are edges, runs on its own.

### biconnected_components: the parts no single node can split

A biconnected component, or block, is a part of the graph that stays in one piece whichever one of its nodes goes: between any two of its nodes there are two routes that share no node in between. `biconnected_components` returns one row per edge, `src`, `dst` and `edge` as `bridges` does, then `component`, the block the edge is in. Two edges are in one block when a cycle that repeats no node runs through both, and a bridge is a block of its own. The blocks are numbered from 0 in the order of their first rows in the edge table, so the numbers are the same on every run and any number of threads. The karate club is one large block, one of the five members that only node 0 joins to the rest, and the club's one bridge:

```sql
SELECT component, count(*) AS ties, min(edge) AS first_edge
FROM biconnected_components(karate)
GROUP BY component
ORDER BY component;
```

```text
┌───────────┬───────┬────────────┐
│ component │ ties  │ first_edge │
│  UInt32   │ Int64 │   Int64    │
├───────────┼───────┼────────────┤
│         0 │    67 │          0 │
│         1 │    10 │          3 │
│         2 │     1 │          9 │
└───────────┴───────┴────────────┘
```

Every edge is in exactly one block, but a node can be in several: an articulation point is in as many as its `pieces`. That is why the rows are edges. For the nodes of each block, take both ends of its edges:

```sql
SELECT component, count(*) AS members, bool_or(id = 0) AS has_node_0
FROM (
  SELECT component, src AS id FROM biconnected_components(karate)
  UNION
  SELECT component, dst FROM biconnected_components(karate)
)
GROUP BY component
ORDER BY component;
```

```text
┌───────────┬─────────┬────────────┐
│ component │ members │ has_node_0 │
│  UInt32   │  Int64  │  Boolean   │
├───────────┼─────────┼────────────┤
│         0 │      28 │ true       │
│         1 │       6 │ true       │
│         2 │       2 │ true       │
└───────────┴─────────┴────────────┘
```

Edges are read as undirected, and all the rows between the same two nodes, whichever way they run, are in one block. (Two rows the same way on their own are a block of two rows, though not a bridge.) A self-loop is in no block, and its `component` is NULL: leave it out with `WHERE component IS NOT NULL`. A node with no edge is in no row. On a graph of several connected components each has blocks of its own. These are NetworkX's `biconnected_component_edges`.

### global_min_cut: how much holds the whole graph together

`bridges` finds the single edges that hold a part on. `global_min_cut` finds the lightest set of edges, of any size, whose removal splits the whole graph in two, reading edges as undirected (NetworkX's `stoer_wagner`). It returns one row per node: its `side`, 0 for the graph's first node and the nodes left with it, 1 for the others, and `cut_weight`, the total weight of the edges between the two sides, the same in every row. Without a `weight` that is their number, the graph's edge connectivity: how many edges must fail before it falls apart. In the club that is 1, the bridge; without member 11, who hangs on it, 2:

```sql
SELECT cut_weight, side, count(*) AS members
FROM global_min_cut(karate, exclude => 11)
GROUP BY cut_weight, side
ORDER BY side;
```

```text
┌────────────┬───────┬─────────┐
│ cut_weight │ side  │ members │
│  Float64   │ Int64 │  Int64  │
├────────────┼───────┼─────────┤
│        2.0 │     0 │      32 │
│        2.0 │     1 │       1 │
└────────────┴───────┴─────────┘
```

The edges cut are those with an end on each side:

```sql
WITH cut AS (SELECT * FROM global_min_cut(karate, exclude => 11))
SELECT e.src, e.dst
FROM ties e
JOIN cut a ON a.id = e.src
JOIN cut b ON b.id = e.dst
WHERE a.side <> b.side
ORDER BY e.src, e.dst;
```

```text
┌───────┬───────┐
│  src  │  dst  │
│ Int64 │ Int64 │
├───────┼───────┤
│     2 │     9 │
│     9 │    33 │
└───────┴───────┘
```

`weight => <expr>` is what cutting each edge costs, a finite number of 0 or more. Every row is an edge: parallel rows, and the two rows of a two-way road, add up, as in [`min_cut`](#max_flow-max_flow_edges-and-min_cut) with `direction => 'both'`, and the result is the least `min_cut` between any two nodes. A self-loop is in no cut. A graph already in several components has a cut of weight 0, the first node's component against all the rest, and a node with no edge is a component. A graph of one node has no cut, and its `cut_weight` is NULL. When several cuts are the lightest, it is one of them, the same one on every run.

Most graphs, of millions of edges too, take seconds. A large graph with no lightly connected part whose weights are not whole numbers, such as a grid of a hundred thousand nodes that wraps round at its edges with every edge weighing 0.1, can take a pass over its edges for each few nodes; the search stops with an error once it has read 10 billion edge ends, rather than run for hours. A graph of 20,000 nodes and 200,000 edges is always within the limit.

### algebraic_connectivity and fiedler: the graph's weakest direction

`global_min_cut` often finds one node hanging by a thread. `algebraic_connectivity` weighs the edges a cut takes against the size of the parts it leaves. It returns one row: the second-smallest eigenvalue of the graph's Laplacian, the matrix with each node's degree on the diagonal and -1 for each edge. It is 0 for a graph that is not connected, small when a few edges hold a part of any size on, and the number of nodes, the most possible for simple edges, on a complete graph. It is NetworkX's `algebraic_connectivity`:

```sql
SELECT round(algebraic_connectivity, 4) AS algebraic_connectivity
FROM algebraic_connectivity(karate);
```

```text
┌────────────────────────┐
│ algebraic_connectivity │
│        Float64         │
├────────────────────────┤
│                 0.4685 │
└────────────────────────┘
```

The number depends on the size of the graph as well as its shape: a longer path has a lower one. So compare it on one graph as edges come and go, with `exclude`, `exclude_edges` or `partition`, or against a [rewired](#rewire-is-it-more-than-the-degrees) copy.

`fiedler` returns the eigenvector that belongs to it, one value per node, named after Miroslav Fiedler. Nodes near each other get near values, and the sign splits the graph in two parts with few edges between them, called spectral bisection. On the karate club it finds the two sides of the split that later happened, but for two members:

```sql
SELECT fiedler > 0 AS side, club, count(*) AS members
FROM fiedler(karate) JOIN members USING (id)
GROUP BY side, club
ORDER BY side, club;
```

```text
┌─────────┬─────────┬─────────┐
│  side   │  club   │ members │
│ Boolean │  Utf8   │  Int64  │
├─────────┼─────────┼─────────┤
│ false   │ Mr. Hi  │       2 │
│ false   │ Officer │      17 │
│ true    │ Mr. Hi  │      15 │
└─────────┴─────────┴─────────┘
```

The two are members 2 and 8, who had friends on both sides. Beside the other ways to divide the club, by the friendships each one cuts and the size of its smallest part:

```sql
WITH parts AS (
  SELECT 'fiedler' AS split, id, CAST(fiedler > 0 AS INTEGER) AS part FROM fiedler(karate)
  UNION ALL SELECT 'global_min_cut', id, side FROM global_min_cut(karate)
  UNION ALL SELECT 'louvain', id, louvain FROM louvain(karate, seed => 1)
),
sizes AS (SELECT split, part, count(*) AS members FROM parts GROUP BY split, part),
cuts AS (
  SELECT a.split, count(*) AS cut
  FROM ties e
  JOIN parts a ON a.id = e.src
  JOIN parts b ON b.id = e.dst AND b.split = a.split
  WHERE a.part <> b.part
  GROUP BY a.split
)
SELECT split, count(*) AS parts, min(members) AS smallest, min(cut) AS edges_cut
FROM sizes JOIN cuts USING (split)
GROUP BY split
ORDER BY split;
```

```text
┌────────────────┬───────┬──────────┬───────────┐
│     split      │ parts │ smallest │ edges_cut │
│      Utf8      │ Int64 │  Int64   │   Int64   │
├────────────────┼───────┼──────────┼───────────┤
│ fiedler        │     2 │       15 │        10 │
│ global_min_cut │     2 │        1 │         1 │
│ louvain        │     4 │        5 │        21 │
└────────────────┴───────┴──────────┴───────────┘
```

`global_min_cut` cuts the fewest edges, wherever they are. `fiedler` weighs the edges cut against the size of the parts, always two. `louvain` chooses how many parts there are. To split further, run `fiedler` again on one side, with the other as `exclude => (SELECT id ...)`.

`ORDER BY fiedler` puts the nodes in a line with neighbours close together, NetworkX's `spectral_ordering`, for a matrix plot, or for storing neighbours near each other. The cut need not be at 0: a gap in the ordered values is often a better place.

What to know:

- **The two parts need not be alike in size.** Where a small group hangs on by an edge or two, as in most large social networks, that group is the graph's weakest direction, and `fiedler > 0` may split off a few dozen nodes of thousands. Leave the fringe out first, such as `exclude => (SELECT id FROM core_number(g) WHERE core_number < 3)`, or use `louvain`.
- **Edges** are read as undirected, and every row counts: the rows between two nodes, whichever way they run, add up, as in `louvain`. So a graph that stores each friendship twice has twice the value of one that stores it once, and the same vector. Self-loops do not count.
- **`weight => <expr>`** is a strength: a heavier edge is harder to cut. An edge of weight 0 is no edge.
- **A graph in several components** has an `algebraic_connectivity` of exactly 0. NetworkX's `fiedler_vector` then raises an error. `fiedler` gives each component of two nodes or more a vector of its own, and says so in a notice, since the signs then split each component and not the graph. A node with no edge has NULL. An excluded node leaves the graph, but one that only lost its edges to `exclude_edges` stays, as a component.
- **The values** of a component have a mean of 0 and squares that sum to 1. An eigenvector has no sign of its own, so in each component the first node, in the graph's node order (the vertex table's), whose value is not close to 0 (above a thousandth of the largest) is positive.
- **A repeated eigenvalue** leaves the vector open. On a cycle, a square grid, a star or a complete graph, several directions are equally weak, and `fiedler` is one of many right answers, the same on every run for a `seed`; another `seed`, or NetworkX, can give another. `algebraic_connectivity` is the same for all.
- **A graph of one node** has no second eigenvalue: NULL.

Both use the same iterative solver (LOBPCG, with a multigrid preconditioner for sparse graphs such as roads and grids), which reads the edges a few times an iteration and never builds a matrix. Most graphs converge in under 100 iterations. The stop is described under [converged and exact answers](#converged-and-exact-answers).

### Robustness: closing nodes one by one

`robustness` removes the nodes one at a time and measures, after each removal, the largest connected part left, reading edges as undirected: the attack curve of network science. Each node's row has `removed`, its place in the order (from 1), and `largest_component`, the size of the largest part once it and every node before it are gone. `order` is `'degree'` (the most neighbours first, counted once on the whole graph), `'adaptive'` (counted again on what is left after each removal, a harder attack) or `'random'` (failures, not an attack, by `seed`). Ties go to the node first in the graph. Removing the club's best-connected members:

```sql
SELECT id, removed, largest_component
FROM robustness(karate)
WHERE removed <= 4
ORDER BY removed;
```

```text
┌───────┬─────────┬───────────────────┐
│  id   │ removed │ largest_component │
│ Int64 │ UInt32  │      UInt32       │
├───────┼─────────┼───────────────────┤
│    33 │       1 │                33 │
│     0 │       2 │                26 │
│    32 │       3 │                20 │
│     2 │       4 │                10 │
└───────┴─────────┴───────────────────┘
```

To remove nodes by any score, highest first, give the scores as `values => (SELECT id, value FROM ...)` or `attribute => <expr>`, as `articulation_points` takes its weights: passengers, PageRank, betweenness. A node with no score goes last. The mean of the curve over the node count is the robustness index `R` (Schneider et al. 2011): near 0.5 for a network that holds together until the end, small for one that falls apart early. Comparing three orders on the club:

```sql
SELECT 'degree' AS removal, round(avg(largest_component) / count(*), 3) AS r FROM robustness(karate)
UNION ALL
SELECT 'adaptive', round(avg(largest_component) / count(*), 3) FROM robustness(karate, order => 'adaptive')
UNION ALL
SELECT 'betweenness', round(avg(largest_component) / count(*), 3)
FROM robustness(karate, values => (SELECT id, betweenness FROM betweenness(karate, direction => 'both')))
ORDER BY r;
```

```text
┌─────────────┬─────────┐
│   removal   │    r    │
│    Utf8     │ Float64 │
├─────────────┼─────────┤
│ adaptive    │   0.136 │
│ degree      │   0.142 │
│ betweenness │   0.145 │
└─────────────┴─────────┘
```

### Edge betweenness

`edge_betweenness` scores edges instead of nodes: for each edge, how many pairs of nodes have their shortest paths along it, a pair with several shortest paths split evenly over them (NetworkX's `edge_betweenness_centrality`, unnormalized). The busiest edges are the ones a network leans on, often bridges between groups. It returns one row per edge, `src`, `dst` and `edge` as `bridges` does, then the score, in edge-table order. It takes `weight`, `sample`, `sample_size`, `seed` and `direction` as `betweenness` does. With `direction => 'both'` an edge stored both ways is one edge, named by its first row; otherwise every row is its own edge, so two rows the same way share their pairs. In the karate club, the busiest ties run from the instructor, node 0:

```sql
SELECT src, dst, edge, round(edge_betweenness, 2) AS edge_betweenness
FROM edge_betweenness(karate, direction => 'both')
ORDER BY edge_betweenness DESC
LIMIT 3;
```

```text
┌───────┬───────┬───────┬──────────────────┐
│  src  │  dst  │ edge  │ edge_betweenness │
│ Int64 │ Int64 │ Int64 │     Float64      │
├───────┼───────┼───────┼──────────────────┤
│     0 │    31 │    15 │            71.39 │
│     0 │     6 │     5 │            43.83 │
│     0 │     5 │     4 │            43.83 │
└───────┴───────┴───────┴──────────────────┘
```

Like `bridges`, it runs on its own, not inside `algorithms`.

### Betweenness between two sets

`betweenness` counts the paths between every pair of nodes. `betweenness_subset` counts only those that start in one set, `source`, and end in another, `target`: which airports sit between Europe and South America, which services lie between the public ones and a database. Each set is a list, a query of one column or one id, a repeated id counts once, and a node may be in both. It searches once per source, so a few sources on a large graph cost a small part of what `betweenness` does. Between four members near the instructor and four near the president of the karate club:

```sql
SELECT id, round(betweenness_subset, 2) AS betweenness_subset
FROM betweenness_subset(karate, source => [4, 5, 6, 16], target => [23, 24, 25, 27],
                        direction => 'both')
ORDER BY betweenness_subset DESC, id
LIMIT 4;
```

```text
┌───────┬────────────────────┐
│  id   │ betweenness_subset │
│ Int64 │      Float64       │
├───────┼────────────────────┤
│     0 │                8.0 │
│    31 │               4.67 │
│     2 │               2.44 │
│     5 │                1.0 │
└───────┴────────────────────┘
```

A row comes back for every node, 0 for one on no such path. A path's own ends do not count, but a source or a target on another pair's path does. A pair with no path between them, in different components, adds nothing, and self-loops are on no shortest path. Parallel edges are distinct paths, as in `betweenness`. The scores are NetworkX's `betweenness_centrality_subset(G, sources, targets)`, and with `direction => 'both'` they are halved as NetworkX halves them, so that every node in both sets gives `betweenness`. When the two sets share no node, double the score for the number of pairs. There is no `sample`: give fewer sources.

`edge_betweenness_subset` is the same for edges, in `edge_betweenness`'s rows. A pair is split evenly over its shortest paths. NetworkX's `edge_betweenness_centrality_subset` gives the same values except past a node whose incoming edges carry different numbers of shortest paths: there it splits what goes on evenly over the edges.

`group_betweenness` takes a set of `nodes` as one and returns one row: the pairs of other nodes whose shortest paths run through any node of the set, a pair counting the share of its paths that do. A path through two of the set counts once, so the score is not the sum of their betweenness. `normalized => true` gives it as a share of all the pairs of nodes outside the set, connected or not. The club's two leaders:

```sql
SELECT round(group_betweenness, 3) AS share
FROM group_betweenness(karate, nodes => [0, 33], direction => 'both', normalized => true);
```

```text
┌─────────┐
│  share  │
│ Float64 │
├─────────┤
│   0.685 │
└─────────┘
```

It is NetworkX's `group_betweenness_centrality`, and searches once from every node outside the set. All three take `weight`, read as a distance, and `direction`.

## Spanning trees

Which links are enough to keep everything connected? `spanning_tree` returns the minimum spanning tree: the edges of least total weight that leave every node connected to all it was connected to, reading the edges as undirected. With `objective => 'max'` it is the maximum spanning tree, of greatest total weight: the backbone of a dense network, which draws legibly where the whole does not. It returns one row per edge chosen, `src`, `dst` and `edge` as `bridges` does, then its `weight`, in edge-table order. The cast of Les Misérables has 254 ties, and 76 hold its 77 characters together. The strongest three:

```sql
SELECT src, dst, edge, weight
FROM spanning_tree(lesmis, weight => weight, objective => 'max')
ORDER BY weight DESC, edge
LIMIT 3;
```

```text
┌─────────┬─────────┬───────┬─────────┐
│   src   │   dst   │ edge  │ weight  │
│  Utf8   │  Utf8   │ Int64 │ Float64 │
├─────────┼─────────┼───────┼─────────┤
│ Valjean │ Cosette │    21 │    31.0 │
│ Cosette │ Marius  │   110 │    21.0 │
│ Valjean │ Javert  │    22 │    17.0 │
└─────────┴─────────┴───────┴─────────┘
```

A graph in several components gets a tree for each, a spanning forest: as many edges as nodes less components. Of edges with equal weights the first in the edge table is chosen, so the result is the same on every run. Without a weight every edge weighs 1, and the tree is the first one the table's order gives. Of several rows between two nodes, whichever way they run, only the lightest can be chosen (the heaviest, with `'max'`), and a self-loop never is. As everywhere, weights are non-negative and not null.

Taking the longest edges out of a minimum spanning tree leaves the clusters of single-linkage clustering: filter the result by `weight`, and what is still connected is a cluster. The total weight is that of NetworkX's `minimum_spanning_edges` and `maximum_spanning_edges`; igraph's function is `spanning_tree` and Neo4j GDS's `gds.spanningTree`. Like `bridges`, it runs on its own, not inside `algorithms`.

## Who links to whom: neighbour degree and weighted clustering

`avg_neighbor_degree` is the mean degree of a node's neighbours (NetworkX's `average_neighbor_degree`): `'out'` averages the out-degrees of the nodes it links to, `'in'` the in-degrees of the nodes linking to it, and `'both'` the degrees in the undirected view. Plotted against a node's own degree it shows how a network is wired, as assortativity (below) sums up in one number. With a weight, each neighbour counts by the weight of the edge (Barrat's weighted average nearest-neighbour degree), so it says whether a node's traffic goes to hubs. In the club, the members with the fewest friends have the best-connected ones:

```sql
SELECT d.degree, round(avg(n.avg_neighbor_degree), 2) AS neighbours_degree, count(*) AS members
FROM degree(karate, direction => 'both') d
JOIN avg_neighbor_degree(karate, direction => 'both') n USING (id)
GROUP BY d.degree
ORDER BY d.degree
LIMIT 4;
```

```text
┌────────┬───────────────────┬─────────┐
│ degree │ neighbours_degree │ members │
│ UInt32 │      Float64      │  Int64  │
├────────┼───────────────────┼─────────┤
│      1 │              16.0 │       1 │
│      2 │             12.41 │      11 │
│      3 │              8.22 │       6 │
│      4 │              8.54 │       6 │
└────────┴───────────────────┴─────────┘
```

`clustering_coefficient` takes a weight too: each triangle at a node then counts by the cube root of the product of its three edge weights, each over the largest weight in the graph (Onnela et al., NetworkX's `clustering(G, weight=...)`). A node whose neighbours share many scenes with each other scores higher than one whose neighbours barely meet:

```sql
SELECT c.id, round(c.clustering_coefficient, 3) AS clustering,
       round(w.clustering_coefficient, 3) AS weighted
FROM clustering_coefficient(lesmis) c
JOIN clustering_coefficient(lesmis, weight => weight) w USING (id)
WHERE c.id IN ('Valjean', 'Marius', 'Enjolras', 'Myriel')
ORDER BY weighted DESC;
```

```text
┌──────────┬────────────┬──────────┐
│    id    │ clustering │ weighted │
│   Utf8   │  Float64   │ Float64  │
├──────────┼────────────┼──────────┤
│ Enjolras │       0.61 │    0.095 │
│ Marius   │      0.333 │    0.047 │
│ Valjean  │      0.121 │    0.015 │
│ Myriel   │      0.067 │    0.013 │
└──────────┴────────────┴──────────┘
```

## The whole network: transitivity and assortativity

Two statistics describe how a network is wired, one row each. `transitivity` is the share of connected triples (two edges at a node) that close into a triangle, `nx.transitivity`, and `triangles` the number of triangles, each counted once, reading edges as undirected. `assortativity` is the correlation of the degrees at the two ends of an edge (Newman's degree assortativity, `nx.degree_assortativity_coefficient`): positive when hubs link to hubs, as in most social networks, and negative when hubs link to small nodes, as in route and technological networks. `direction => 'both'` reads the graph as undirected; the default, `'out'`, pairs each edge's source out-degree with its target in-degree. It is NULL when undefined, as on a graph whose nodes all have the same degree. Given a value for each node, it compares that instead of the degrees ([below](#do-nodes-link-to-nodes-like-themselves)).

```sql
SELECT round(t.transitivity, 4) AS transitivity, t.triangles,
       round(a.assortativity, 4) AS assortativity
FROM transitivity(karate) t, assortativity(karate, direction => 'both') a;
```

```text
┌──────────────┬───────────┬───────────────┐
│ transitivity │ triangles │ assortativity │
│   Float64    │   Int64   │    Float64    │
├──────────────┼───────────┼───────────────┤
│       0.2557 │        45 │       -0.4756 │
└──────────────┴───────────┴───────────────┘
```

The club's instructor and president each lead a group of members with few ties of their own, so its hubs link to small nodes: a negative assortativity.

`efficiency` is the mean of 1 / (shortest-path length) over every pair of nodes, an unreachable pair counting 0 (Latora and Marchiori's global efficiency, NetworkX's `global_efficiency`). It is 1 on a complete graph and 0 with no edge. Unlike `avg_path_length`, it is defined on a graph in pieces, so with `exclude` it measures what a closure costs. Without the instructor the club falls apart, and loses over a quarter of its efficiency:

```sql
SELECT round(a.efficiency, 4) AS whole, round(b.efficiency, 4) AS without_0
FROM efficiency(karate, direction => 'both') a,
     efficiency(karate, direction => 'both', exclude => 0) b;
```

```text
┌─────────┬───────────┐
│  whole  │ without_0 │
│ Float64 │  Float64  │
├─────────┼───────────┤
│   0.492 │    0.3585 │
└─────────┴───────────┘
```

Like `avg_path_length`, it searches from every node; `sample => 0.1` estimates it from a tenth of them.

## Do nodes link to nodes like themselves?

Degree is one way for two nodes to be alike. Give `assortativity` a value for each node and it compares that instead: the same country, the same club, a similar size. The values come from a query, `values => (SELECT id, value FROM ...)`, or from an expression over the graph's node table, `attribute => club`. `mixing_matrix` takes the same two, and counts the edges between each pair of values:

```sql
SELECT source_value, target_value, edges, round(share, 3) AS share
FROM mixing_matrix(karate, direction => 'both', values => (SELECT id, club FROM members));
```

```text
┌──────────────┬──────────────┬───────┬─────────┐
│ source_value │ target_value │ edges │  share  │
│     Utf8     │     Utf8     │ Int64 │ Float64 │
├──────────────┼──────────────┼───────┼─────────┤
│ Mr. Hi       │ Mr. Hi       │    70 │   0.449 │
│ Mr. Hi       │ Officer      │    11 │   0.071 │
│ Officer      │ Mr. Hi       │    11 │   0.071 │
│ Officer      │ Officer      │    64 │    0.41 │
└──────────────┴──────────────┴───────┴─────────┘
```

```sql
SELECT round(assortativity, 4) AS by_club
FROM assortativity(karate, direction => 'both', values => (SELECT id, club FROM members));
```

```text
┌─────────┐
│ by_club │
│ Float64 │
├─────────┤
│  0.7175 │
└─────────┘
```

Few friendships cross between the sides the club split into, so the coefficient is high. What it means depends on the values:

- **Categories** give Newman's coefficient, NetworkX's `attribute_assortativity_coefficient`: 1 when every edge stays inside a category, 0 when as many do as chance would put there, and negative when fewer do.
- **Numbers** give the correlation of the values at the two ends of an edge, NetworkX's `numeric_assortativity_coefficient`: positive when large links to large.

A column of numbers is read as numbers, and any other type (strings, booleans, dates) as categories. Numbers that only name a category, such as a department code, need `kind => 'categorical'`.

What the two functions count:

- **Direction.** `'out'`, the default, counts every edge row, from its source's value to its target's: parallel rows and self-loops too. `'both'` reads the graph as undirected, one edge for each pair of nodes and no self-loops, and each edge from both ends. The matrix is then symmetric, and an edge between two nodes of one value counts twice in `edges`, as in NetworkX's `attribute_mixing_matrix`: the 35 friendships inside Mr. Hi's side are 70 above. `share` sums to 1 either way.
- **A node without a value**, missing from the query or with a NULL one: its edges are left out, and a notice says how many. NetworkX makes a category of the missing value instead; for that, give them one, `attribute => coalesce(club, 'none')`.
- **Isolated nodes** have no edge, so they count for nothing, and a graph in several pieces is read as one.
- **Undefined.** With no edge left, or with one value at every end, the coefficient is NULL. The matrix has no row for a pair of values that no edge joins, and none at all with no edge left.

`rich_club` asks about degree in another way: are the best-connected nodes connected to each other? For each `degree`, `nodes` is how many nodes have more neighbours than that, `edges` how many edges join two of them, and `rich_club` the share of their pairs that are joined:

```sql
SELECT degree, nodes, edges, round(rich_club, 3) AS rich_club
FROM rich_club(karate)
WHERE degree IN (0, 2, 4, 8, 12);
```

```text
┌────────┬───────┬───────┬───────────┐
│ degree │ nodes │ edges │ rich_club │
│ Int64  │ Int64 │ Int64 │  Float64  │
├────────┼───────┼───────┼───────────┤
│      0 │    34 │    78 │     0.139 │
│      2 │    22 │    55 │     0.238 │
│      4 │    10 │    22 │     0.489 │
│      8 │     5 │     5 │       0.5 │
│     12 │     2 │     0 │       0.0 │
└────────┴───────┴───────┴───────────┘
```

The members with more than 8 friends are only partly friends with each other, and the two best connected, the instructor and the president, are not friends at all. It reads the graph as undirected, one edge for each pair of nodes and no self-loops, and equals `nx.rich_club_coefficient(U, normalized=False)`. There is a row for every degree from 0, whether or not a node has it, for as long as two nodes have more; an isolated node is in none. The coefficient is not normalized. Nodes of high degree are likelier to be joined in a random graph too, so a rise alone does not make a club: that takes a comparison with random graphs of the same degrees, which Ursa does not make yet.

## Directed patterns: reciprocity, dyads and triads

`triangle_count` and `transitivity` ignore direction, and so does `clustering_coefficient` by default. Where direction is the point (who follows whom, who pays whom, what cites what), these functions read it. Here six accounts follow each other, some of them back:

```sql
CREATE VIEW follows AS SELECT * FROM (VALUES
  ('ana', 'ben'), ('ben', 'ana'), ('ben', 'cho'), ('cho', 'ana'),
  ('ana', 'dev'), ('dev', 'eli'), ('ana', 'eli'), ('fay', 'eli')
) AS t(follower, followed);
CREATE PROPERTY GRAPH social
  EDGE TABLES (follows SOURCE KEY (follower) DESTINATION KEY (followed));

SELECT * FROM reciprocity(social);
```

```text
┌─────────────┐
│ reciprocity │
│   Float64   │
├─────────────┤
│        0.25 │
└─────────────┘
```

`reciprocity` is the share of the edges whose reverse is an edge too, NetworkX's `overall_reciprocity`: 2 of the 8 here, `ana` to `ben` and back. `node_reciprocity` is the same share of one node's edges, in and out (NetworkX's `reciprocity(G, nodes)`), so 1 is a node all of whose links are returned. `directed_triangles` counts the two kinds of triangle each node is in: `cycles`, where the edges go round (`ana` to `ben` to `cho` and back to `ana`), and `feed_forward`, where one edge is a shortcut of the other two (`ana` to `dev` to `eli`, and `ana` to `eli`). Money that comes back to where it left is a cycle; a hierarchy has only the other kind:

```sql
SELECT r.id, round(r.node_reciprocity, 3) AS reciprocity, t.cycles, t.feed_forward
FROM node_reciprocity(social) r JOIN directed_triangles(social) t USING (id)
ORDER BY r.id;
```

```text
┌──────┬─────────────┬────────┬──────────────┐
│  id  │ reciprocity │ cycles │ feed_forward │
│ Utf8 │   Float64   │ UInt64 │    UInt64    │
├──────┼─────────────┼────────┼──────────────┤
│ ana  │         0.4 │      1 │            2 │
│ ben  │       0.667 │      1 │            1 │
│ cho  │         0.0 │      1 │            1 │
│ dev  │         0.0 │      0 │            1 │
│ eli  │         0.0 │      0 │            1 │
│ fay  │         0.0 │      0 │            0 │
└──────┴─────────────┴────────┴──────────────┘
```

A triangle here is a set of three edges, one between each two of three nodes. So two nodes linked both ways make two of every triangle they close, one with each edge, and three nodes all linked both ways are in 2 cycles and 6 feed-forward triangles. Each triangle counts once at each of its nodes: `sum(cycles) / 3` is the number in the graph.

### Clustering that reads direction

There is no single directed clustering coefficient, so `clustering_coefficient` takes a `mode` named for whose it is. A value `'directed'` would leave open which:

- **`'undirected'`**, the default, drops the directions: the share of the pairs of a node's neighbours that are joined.
- **`'graphalytics'`** is the LCC of LDBC Graphalytics on a directed graph: of the ordered pairs of a node's neighbours, whichever way it is joined to them, the share with an edge from the first to the second. Only the edges between the neighbours are read by direction.
- **`'fagiolo'`** is NetworkX's `clustering(G)` on a `DiGraph` (Fagiolo 2007): the directed triangles through the node, over the most that its own edges could close. Every edge is read by direction.

```sql
SELECT u.id, round(u.clustering_coefficient, 3) AS undirected,
       round(g.clustering_coefficient, 3) AS graphalytics,
       round(f.clustering_coefficient, 3) AS fagiolo
FROM clustering_coefficient(social) u
JOIN clustering_coefficient(social, mode => 'graphalytics') g ON g.id = u.id
JOIN clustering_coefficient(social, mode => 'fagiolo') f ON f.id = u.id
ORDER BY u.id;
```

```text
┌──────┬────────────┬──────────────┬─────────┐
│  id  │ undirected │ graphalytics │ fagiolo │
│ Utf8 │  Float64   │   Float64    │ Float64 │
├──────┼────────────┼──────────────┼─────────┤
│ ana  │      0.333 │        0.167 │   0.167 │
│ ben  │        1.0 │          0.5 │     0.5 │
│ cho  │        1.0 │          1.0 │     1.0 │
│ dev  │        1.0 │          0.5 │     0.5 │
│ eli  │      0.333 │        0.167 │   0.167 │
│ fay  │        0.0 │          0.0 │     0.0 │
└──────┴────────────┴──────────────┴─────────┘
```

The two directed ones happen to agree here. `'fagiolo'` doubles a triangle for each of the node's own links in it that runs both ways, so they can part: without the edge from `ana` to `eli`, `ana` has 0.167 by Graphalytics and 0.2 by Fagiolo.

Where every edge is stored both ways all three are equal. On an undirected graph stored once per edge, use the default: the other two would read each edge as one way and give half. All three count rows that repeat an edge as one, leave out self-loops, and give 0 to a node with fewer than two neighbours, an isolated one included. The two directed modes take no `weight`, which is an error with them.

### Dyads and triads

The censuses count every pair and every triple of nodes by how they are linked. `dyad_census` returns three rows, the pairs that are `mutual` (an edge each way), `asymmetric` (one way only) and `null` (no edge), as igraph's `dyad_census`:

```sql
SELECT * FROM dyad_census(social);
```

```text
┌────────────┬───────┐
│    dyad    │ pairs │
│    Utf8    │ Int64 │
├────────────┼───────┤
│ mutual     │     1 │
│ asymmetric │     6 │
│ null       │     8 │
└────────────┴───────┘
```

`triad_census` returns a row for each of the 16 ways three nodes can be linked, always all of them in this order, as NetworkX's `triadic_census`:

```sql
SELECT * FROM triad_census(social);
```

```text
┌───────┬────────┐
│ triad │ triads │
│ Utf8  │ Int64  │
├───────┼────────┤
│ 003   │      2 │
│ 012   │      9 │
│ 102   │      1 │
│ 021D  │      0 │
│ 021U  │      2 │
│ 021C  │      2 │
│ 111D  │      0 │
│ 111U  │      2 │
│ 030T  │      1 │
│ 030C  │      0 │
│ 201   │      0 │
│ 120D  │      0 │
│ 120U  │      0 │
│ 120C  │      1 │
│ 210   │      0 │
│ 300   │      0 │
└───────┴────────┘
```

A type's name is how many of its three pairs are mutual, asymmetric and null, then a letter where that leaves a choice: D for down, U for up, T for transitive and C for cyclic. So `003` is three nodes with no edge, `012` a single edge and a node apart from it, `021D` one node with edges to two others, `021U` one with edges from two others, `021C` a chain, `030T` a feed-forward triangle, `030C` a cycle, and `300` three nodes all linked both ways. A type is the whole pattern: the cycle of `ana`, `ben` and `cho` is the `120C` above, not a `030C`, as `ana` and `ben` are linked both ways. In a graph with no edge both ways, `030C` is the number of 3-cycles and `030T` that of feed-forward triangles.

What all of them count:

- **Parallel rows and self-loops.** Parallel rows are one edge, and a self-loop is none. NetworkX and igraph count a self-loop, and igraph a parallel row, in the reciprocity of a graph that has them, so drop them there to compare. igraph's other definition, `mode='ratio'`, the share of the linked pairs that are linked both ways, is `mutual / (mutual + asymmetric)` from `dyad_census`.
- **Isolated nodes** are in the pairs and triples of the censuses, so a node table with more nodes gives larger `null` and `003` counts. `node_reciprocity` is NULL for a node with no edge, and `directed_triangles` 0. `reciprocity` does not depend on them; it is NULL in a graph with no edge.
- **A graph in pieces** is read as one: two nodes in different pieces are a `null` pair.
- **Very large graphs.** The `003` count grows with the cube of the nodes, and from about 3.8 million nodes it is more than an `Int64` holds. It is then NULL, and a notice says the number. The other types are counted as ever.

## How hierarchical is it?

Supply chains, org charts, citations, follower graphs and food webs are mostly hierarchies, but rarely perfect ones: some edges skip a layer, and a few run back and close a cycle. `topological_sort` refuses such a graph. These functions say how hierarchical it is, and where each node sits, with cycles or without. They read each edge the way it is stored, from the base up: here from what is eaten to what eats it, with the share of the eater's diet. The perch eat young pike, so two edges make a cycle:

```sql
CREATE VIEW diet AS SELECT * FROM (VALUES
  ('algae', 'shrimp', 1.0), ('algae', 'snail', 1.0), ('shrimp', 'perch', 0.5),
  ('snail', 'perch', 0.4), ('pike', 'perch', 0.1), ('perch', 'pike', 0.8),
  ('shrimp', 'pike', 0.2), ('pike', 'heron', 1.0)
) AS t(eaten, eater, share);
CREATE PROPERTY GRAPH pond
  EDGE TABLES (diet SOURCE KEY (eaten) DESTINATION KEY (eater));

SELECT t.id, round(t.trophic_level, 2) AS trophic_level,
       round(r.reaching_centrality, 2) AS reaching_centrality
FROM trophic_level(pond, weight => share) t JOIN reaching_centrality(pond) r USING (id)
ORDER BY t.trophic_level, t.id;
```

```text
┌────────┬───────────────┬─────────────────────┐
│   id   │ trophic_level │ reaching_centrality │
│  Utf8  │    Float64    │       Float64       │
├────────┼───────────────┼─────────────────────┤
│ algae  │           1.0 │                 1.0 │
│ shrimp │           2.0 │                 0.6 │
│ snail  │           2.0 │                 0.6 │
│ perch  │           3.2 │                 0.4 │
│ pike   │          3.96 │                 0.4 │
│ heron  │          4.96 │                 0.0 │
└────────┴───────────────┴─────────────────────┘
```

`trophic_level` is 1 for a node with no incoming edge, and 1 more than the mean level of the nodes that point at it for every other, each counted by the edge's weight if there is one. In a graph of clean layers it is the layer. It is NetworkX's `trophic_levels(G, weight=...)`.

`reaching_centrality` is the share of the other nodes a node reaches along edges, however many steps away: in an org chart whose edges run from manager to report, 1 for the head and 0 for someone nobody reports to. `direction => 'in'` gives the share that reach it. It is NetworkX's `local_reaching_centrality(G, v)` at every node. NetworkX's weighted form, which averages the weights along paths, is not offered.

Three numbers sum up a whole graph:

```sql
SELECT round(f.flow_hierarchy, 3) AS flow_hierarchy,
       round(t.trophic_incoherence, 3) AS trophic_incoherence,
       round(g.global_reaching_centrality, 3) AS global_reaching_centrality
FROM flow_hierarchy(pond) f, trophic_incoherence(pond, weight => share) t,
     global_reaching_centrality(pond) g;
```

```text
┌────────────────┬─────────────────────┬────────────────────────────┐
│ flow_hierarchy │ trophic_incoherence │ global_reaching_centrality │
│    Float64     │       Float64       │          Float64           │
├────────────────┼─────────────────────┼────────────────────────────┤
│           0.75 │               0.716 │                        0.6 │
└────────────────┴─────────────────────┴────────────────────────────┘
```

- **`flow_hierarchy`** is the share of the edges, or of their `weight`, that are on no cycle: 1 for a graph without cycles, 0 when every edge is on one. NetworkX's `flow_hierarchy(G, weight=...)`.
- **`trophic_incoherence`** is the standard deviation, over the edges, of how many levels an edge climbs: 0 when every edge climbs exactly one, larger the more edges skip levels or run back down. It is NetworkX's `trophic_incoherence_parameter(G, weight=...)`. A weight affects the levels only; every edge then counts once.
- **`global_reaching_centrality`** is how unequal the nodes are in what they reach: the sum of each one's distance below the largest `reaching_centrality`, over the number of other nodes. It is 1 for a star whose centre points at every other node, and 0 when all reach as many, as on a cycle. NetworkX's `global_reaching_centrality(G)`.

What they do at the edges:

- **Nodes with no level.** A cycle that no path enters from a node with no incoming edge has nothing to measure from, and NetworkX raises on a graph that has one. `trophic_level` is NULL on its nodes and on every node after them, with the right level everywhere else, and a notice says how many are NULL. `trophic_incoherence` is then NULL, with the same notice. To go on without that cycle, leave its nodes out with `exclude => ...`.
- **Self-loops.** A self-loop is a cycle for `flow_hierarchy`, and changes nothing for the reaching centralities. For `trophic_level` it is an incoming edge like any other, as in NetworkX, so it raises the node's level, and a node with no other incoming edge has none. `trophic_incoherence` drops self-loops before it finds the levels, NetworkX's default (`cannibalism=False`).
- **Parallel rows** count each time, in the levels, the incoherence and the flow hierarchy, as in an `nx.MultiDiGraph`; they change nothing for the reaching centralities. `nx.trophic_incoherence_parameter` takes no multigraph, so to get its number, make the graph over one row per pair of nodes, the weights added up.
- **Edges of weight 0** are no edges to the trophic functions' levels.
- **Isolated nodes** have level 1 and reach nothing, but are among the other nodes that a reaching centrality is a share of. A graph in pieces needs nothing special: a node reaches only its own piece.
- **No edge at all** makes `flow_hierarchy` and `trophic_incoherence` NULL, and the reaching centralities 0.

The levels are the solution of a linear system, found one strongly connected component at a time: exact without cycles, and otherwise iterated until every level is within `tol` (1e-12) times the largest level of its component. A component that takes more than `max_iter` (1,000) iterations keeps the levels it has, which can be far off, with a notice. A few dozen are usual; what takes thousands is a chain of thousands of nodes joined both ways, along which levels run into the millions.

`reaching_centrality` counts exactly by default. That is quick where one strongly connected component holds much of the graph, as on most social and web graphs: a million nodes and ten million edges take under a second. On a large graph with few cycles, such as citations, the work grows with the square of the size. Where the exact count could take more than 2^36 node and edge visits (a graph without cycles of about a million nodes and four million edges), the default is an estimate: how many of 4,096 nodes, evenly spaced through the graph, each node reaches, which is typically within a percentage point. A notice says so; `sample => 1.0` is always exact, and a smaller `sample` is always that share of the nodes, without a notice.

## Node embeddings

`fastrp` gives every node a vector, its embedding, such that nodes with similar neighbourhoods have vectors that point the same way. The vectors are features for a model outside the database, or a quick way to ask which nodes are alike, over more than the direct neighbours that [`node_similarity`](#node_similarity) compares.

It is fast random projection (FastRP, [Chen et al. 2019](https://arxiv.org/abs/1908.11512)), the algorithm of Neo4j GDS's `gds.fastRP`. There is no training. Each node starts from a random vector, and each iteration replaces it with the average of its neighbours' vectors. The embedding is the weighted sum of the iterations' vectors, each scaled to length 1.

Most uses read the embeddings more than once, so write them to a Parquet file, and read that:

```sql
COPY (SELECT * FROM fastrp(karate, dimensions => 128, seed => 42) ORDER BY id) TO 'embeddings.parquet';

SELECT count(*) AS nodes, min(array_length(embedding)) AS dimensions FROM 'embeddings.parquet';
```

```text
┌────────┐
│ count  │
│ UInt64 │
├────────┤
│     34 │
└────────┘
┌───────┬────────────┐
│ nodes │ dimensions │
│ Int64 │   UInt64   │
├───────┼────────────┤
│    34 │        128 │
└───────┴────────────┘
```

The members nearest to member 0, by cosine similarity:

```sql
SELECT b.id, n.club, round(1 - cosine_distance(a.embedding, b.embedding), 3) AS similarity
FROM 'embeddings.parquet' a
JOIN 'embeddings.parquet' b ON b.id <> a.id
JOIN karate.nodes n ON n.id = b.id
WHERE a.id = 0
ORDER BY similarity DESC, b.id
LIMIT 5;
```

```text
┌───────┬────────┬────────────┐
│  id   │  club  │ similarity │
│ Int64 │  Utf8  │  Float64   │
├───────┼────────┼────────────┤
│    11 │ Mr. Hi │      0.959 │
│    17 │ Mr. Hi │      0.949 │
│    21 │ Mr. Hi │      0.949 │
│     1 │ Mr. Hi │      0.938 │
│    12 │ Mr. Hi │      0.937 │
└───────┴────────┴────────────┘
```

For one node this reads each embedding once. For every node's nearest it compares all pairs, which is slow from some tens of thousands of nodes: load the file into a vector index for that. `CREATE TABLE embeddings AS SELECT * FROM fastrp(...)` keeps the embeddings instead: in memory, or in a `.ursa` file's own directory.

The `embedding` column is a fixed-length list of 32-bit floats (Arrow's `FixedSizeList`), which Parquet keeps as a list. `embedding[1]` is its first number, `array_length(embedding)` its length, `unnest(embedding)` a row per number, and `cosine_distance`, `array_distance` and `inner_product` compare two.

- `dimensions` is the length of each vector, from 1 to 4096; the default is 128. More keep the graph's structure more exactly, and take proportionally more time and memory: a million nodes at 128 dimensions are 512 MB, and the call needs up to three times that at its peak, beside the graph's index.
- `iteration_weights` is a list of 1 to 16 numbers, `[0.0, 1.0, 1.0]` by default. Its length is the number of iterations. The first number weighs the average over a node's neighbours, the second that over its neighbours' neighbours, and so on. GDS's `iterationWeights` reads the same.
- `normalization_strength` scales each node's starting vector by its degree to this power, from -5 to 5; 0, the default, treats all alike. Below 0, neighbours with many edges count for less, which often helps on graphs with big hubs.
- `weight` averages the neighbours in proportion to a weight. `direction` says which neighbours: `'both'` here by default, since a node with no neighbour in the direction followed has nothing to average.
- `seed` picks the random vectors. The same seed on the same graph gives the same embeddings to the last bit, on any number of threads. Another seed, or a graph with other nodes, gives other axes: compare only embeddings from one call.

**Edges of the graph.** With `'both'`, all the rows between two nodes are one edge, weighing the lightest of them, and self-loops are left out, as for `pagerank`. With `'out'` or `'in'`, every row counts, and a self-loop makes a node its own neighbour. An isolated node, or one whose edges all weigh 0, gets a vector of zeros. With `'out'` or `'in'` so does a node from which no path is as long as the iterations that count: by default, 2 edges. The cosine similarity of zeros to anything is not a number: leave such nodes out before you sort. Nodes in different components are unrelated, so their similarity is close to 0, but not exactly: the random vectors of 128 dimensions are only nearly at right angles.

GDS starts from other random vectors, so the numbers differ from its own while the similarities agree up to that randomness. With a weight there is one more difference: GDS divides the weighted sum by the number of edges, Ursa by the sum of their weights, as the paper does. GDS's `propertyRatio` and `nodeSelfInfluence` have no counterpart. NetworkX has no embeddings.

## What if a node or an edge closed?

Every algorithm and statistic takes `exclude` and `exclude_edges`, to run on the graph with some nodes or edges left out, without defining a second graph. `exclude` takes node ids, as `hop`'s `seeds` does: a query of one column, a list or one id. An excluded node leaves the graph with every edge at it, as NetworkX's `G.remove_nodes_from` removes it: it has no row in the result, and counts toward nothing, so PageRank shares its teleport among the nodes left, and a statistic counts only them. Every other node stays, one left with no edge too. Without the instructor, node 0, the club falls into the three parts `articulation_points` counted above, member 11 a part on its own:

```sql
SELECT connected_components AS component, count(*) AS members
FROM connected_components(karate, exclude => 0)
GROUP BY component
ORDER BY members DESC;
```

```text
┌───────────┬─────────┐
│ component │ members │
│  UInt32   │  Int64  │
├───────────┼─────────┤
│         1 │      27 │
│         4 │       5 │
│        11 │       1 │
└───────────┴─────────┘
```

A component is named as it is without the exclusion, by its first node, so the two runs join on it.

`exclude_edges` takes a query of two columns, the source and destination ids of each edge to leave out, as `G.remove_edges_from` takes them: every row from the first to the second goes, in the direction the edge table stores it (give both directions to close a two-way route stored as two rows). Every node stays. Closing the club's only bridge leaves member 11 on its own:

```sql
SELECT count(*) AS members, count(DISTINCT connected_components) AS components
FROM connected_components(karate, exclude_edges => (SELECT src, dst FROM bridges(karate)));
```

```text
┌─────────┬────────────┐
│ members │ components │
│  Int64  │   Int64    │
├─────────┼────────────┤
│      34 │          2 │
└─────────┴────────────┘
```

The two can be given together, and inside `algorithms` they apply to every function in the call. Neither builds a second index: the call runs over the graph's own, its edges masked out or its nodes left out of a compacted copy. A query's ids that are not nodes are skipped (a notice says how many); a literal one is an error. Traversals take them too: a traversal follows no excluded edge, never reaches an excluded node, and starts from none, so a seed, source or target that is one gives no rows. PageRank over the 32 members left without the club's two leaders, 0 and 33:

```sql
SELECT id, round(pagerank, 3) AS pagerank
FROM pagerank(karate, direction => 'both', exclude => (SELECT id FROM members WHERE id IN (0, 33)))
ORDER BY pagerank DESC
LIMIT 3;
```

```text
┌───────┬──────────┐
│  id   │ pagerank │
│ Int64 │ Float64  │
├───────┼──────────┤
│    32 │    0.116 │
│     2 │    0.085 │
│     1 │    0.082 │
└───────┴──────────┘
```

### Close each node in turn

To ask the question of every node in a list, closing one at a time, call the function in a `LATERAL` join: it runs once per row of the tables before it, its arguments reading that row, and each row is joined to that call's rows. Here, how many parts the club falls into without each of four members:

```sql
SELECT m.id, count(DISTINCT c.connected_components) AS parts, count(*) AS members_left
FROM (SELECT id FROM members WHERE id IN (0, 2, 32, 33)) m,
     LATERAL connected_components(karate, exclude => m.id) c
GROUP BY m.id
ORDER BY parts DESC, m.id;
```

```text
┌───────┬───────┬──────────────┐
│  id   │ parts │ members_left │
│ Int64 │ Int64 │    Int64     │
├───────┼───────┼──────────────┤
│     0 │     3 │           33 │
│     2 │     1 │           33 │
│    32 │     1 │           33 │
│    33 │     1 │           33 │
└───────┴───────┴──────────────┘
```

Each call runs on the graph's cached index, so only the function's own work is repeated, once per distinct value. Quick calls run several at a time, on every core. A function of any family works this way, traversals too, and so does a `LATERAL` subquery around one. `LEFT JOIN LATERAL ... ON TRUE` keeps a row whose call returns nothing, with NULLs, and an `ON` condition filters each row's results. `LATERAL GRAPH_TABLE` is not supported yet.

## One run per month: partition

`partition => <edge column>` runs a function once per distinct value of a column of the edge table, over only that value's edges, and puts the value first in each row. It answers "PageRank each month" without a view and a graph per month. Each month's run is the call over a graph of that month's rows: its nodes are the ones at their ends, so an airport with no flight that month has no row, and a vertex table's other nodes are not counted. The runs come in the values' order, and an edge whose value is NULL is in none:

```sql
SELECT ym, id, round(pagerank, 3) AS pagerank
FROM pagerank(flights, weight => passengers, partition => ym)
WHERE id IN ('PBI', 'ANC', 'GUC')
ORDER BY id, ym;
```

```text
┌────────┬──────┬──────────┐
│   ym   │  id  │ pagerank │
│ Int64  │ Utf8 │ Float64  │
├────────┼──────┼──────────┤
│ 202607 │ ANC  │    0.074 │
│ 202601 │ GUC  │    0.038 │
│ 202607 │ GUC  │    0.025 │
│ 202601 │ PBI  │    0.139 │
│ 202607 │ PBI  │    0.042 │
└────────┴──────┴──────────┘
```

Palm Beach ranks three times higher in January, Anchorage has routes only in July, and Gunnison, a ski town, ranks lower in summer. The column is named after the edge column, or `partition` for any other expression over its columns, such as `partition => ym % 100` for the month of the year, or `partition => date_trunc('month', departed_at)` for a table with a timestamp. Every algorithm and statistic takes it, `algorithms(...)` too, and the other arguments apply to each run, `exclude` included. A statistic gives one row per value:

```sql
SELECT * FROM describe(flights, partition => ym);
```

```text
┌────────┬─────────┬─────────┬─────────────────────┬────────────────────┬──────────────┬─────────────────┬────────────────────┐
│   ym   │ n_nodes │ n_edges │       density       │     avg_degree     │ n_components │ n_dropped_edges │ result_cache_bytes │
│ Int64  │  Int64  │  Int64  │       Float64       │      Float64       │    Int64     │      Int64      │       Int64        │
├────────┼─────────┼─────────┼─────────────────────┼────────────────────┼──────────────┼─────────────────┼────────────────────┤
│ 202601 │       6 │      11 │ 0.36666666666666664 │ 1.8333333333333333 │            1 │               0 │                  0 │
│ 202607 │       7 │      12 │  0.2857142857142857 │ 1.7142857142857142 │            1 │               0 │                  0 │
└────────┴─────────┴─────────┴─────────────────────┴────────────────────┴──────────────┴─────────────────┴────────────────────┘
```

Each value's graph is indexed on its own, the first time, and the index is cached as any graph's is. A per-edge function's `edge` column numbers the rows of that value's edges, in the edge table's order. Traversals and a `LATERAL` call do not take `partition` yet.

## Traversals

Traversals are table functions too, and they return rows of their own: the nodes reached, a path's edges, distances, or walks. For patterns and paths in SQL/PGQ's syntax, see [pattern matching](/docs/sql/#pattern-matching).

A traversal that is given no node to start from, or to reach, has nothing to find: a `source` that is NULL, an empty list, or a query that returns no rows. It returns what it would for an empty set, usually no rows, and a notice says why:

```text
ursa: shortest_path(source =>): no source was given (its query returned no rows), so there is nothing to start from
```

An id that is not in the graph is an error when you write it, and is skipped with a notice when a query gives it. `induced_edges` takes any ids, and says so only when none of them is a node.

### hop

`hop` returns the nodes within `steps` steps of a set of seed nodes, one `(seed, id, distance)` row per seed and node reached; a seed given twice counts once. The seeds can be a list or a query:

```sql
SELECT count(*) AS reached
FROM hop(karate, seeds => [0], steps => 1, direction => 'both');
```

```text
┌─────────┐
│ reached │
│  Int64  │
├─────────┤
│      16 │
└─────────┘
```

```sql
SELECT * FROM hop(karate,
                  seeds => (SELECT id FROM karate.nodes WHERE club = 'Officer'),
                  steps => 2);
```

The rows come back in no particular order; add `ORDER BY` when the order matters.

To ask what a set of nodes reaches as a whole, set `per_seed => false`. The seeds then act as one source: one row per node reached, `distance` the fewest steps from any of them and `seed` the nearest one (of several as near, the first in the graph's node order). It is one search however many seeds there are, where the default runs one per seed and leaves you to take the least distance per node. Who is within two friendships of member 16 or member 26, and which of them is nearer:

```sql
SELECT seed, distance, count(*) AS members
FROM hop(karate, seeds => [16, 26], steps => 2, direction => 'both', per_seed => false)
GROUP BY seed, distance
ORDER BY seed, distance;
```

```text
┌───────┬──────────┬─────────┐
│ seed  │ distance │ members │
│ Int64 │  Int64   │  Int64  │
├───────┼──────────┼─────────┤
│    16 │        1 │       2 │
│    16 │        2 │       3 │
│    26 │        1 │       2 │
│    26 │        2 │      15 │
└───────┴──────────┴─────────┘
```

As the source of the search, the seeds are not rows, not even one that another seed reaches; the per-seed rows do hold such a pair. A node none of the seeds reaches has no row either.

### shortest_path

`shortest_path` returns the path between two nodes, one edge per row, with its step number and the cost so far:

```sql
SELECT * FROM shortest_path(karate, source => 0, target => 33, direction => 'both');
```

```text
┌───────┬───────┬───────┬─────────┐
│  src  │  dst  │ step  │  cost   │
│ Int64 │ Int64 │ Int64 │ Float64 │
├───────┼───────┼───────┼─────────┤
│     0 │     8 │     0 │     1.0 │
│     8 │    33 │     1 │     2.0 │
└───────┴───────┴───────┴─────────┘
```

For the route as one row, the stops in order and the total cost, aggregate the edge rows. The first stop is the first row's `src`, the rest are each row's `dst` in order, and the last row's `cost` is the total:

```sql
SELECT array_prepend(arg_min(src, step), array_agg(dst ORDER BY step)) AS stops,
       max(cost) AS total_cost
FROM shortest_path(karate, source => 16, target => 33, direction => 'both');
```

```text
┌───────────────────┬────────────┐
│       stops       │ total_cost │
│    List(Int64)    │  Float64   │
├───────────────────┼────────────┤
│ [16, 5, 0, 8, 33] │        4.0 │
└───────────────────┴────────────┘
```

`shortest_path` needs a `target`. For the distance from one node to every other, use `distances`; for more than one path, `k_shortest_paths` or `all_shortest_paths`.

### k_shortest_paths and all_shortest_paths

`shortest_path` returns one path. `k_shortest_paths` returns the best `k` (3 by default): the shortest, then the next best, and so on, none passing through a node twice. The rows are `shortest_path`'s with `path` in front, the path's rank from 0. Here each row is a flight and its hours, and the question is the three best ways from Denver to Lisbon:

```sql
CREATE VIEW legs AS SELECT * FROM (VALUES
  ('DEN', 'ORD', 2.5), ('DEN', 'JFK', 3.5), ('DEN', 'LHR', 9.0), ('ORD', 'JFK', 2.0),
  ('ORD', 'LIS', 8.0), ('JFK', 'LIS', 7.0), ('LHR', 'LIS', 2.5)
) AS t(origin, dest, hours);
CREATE PROPERTY GRAPH air
  EDGE TABLES (legs SOURCE KEY (origin) DESTINATION KEY (dest));

SELECT * FROM k_shortest_paths(air, source => 'DEN', target => 'LIS', k => 3, weight => hours);
```

```text
┌───────┬───────┬──────┬──────┬─────────┐
│ path  │ step  │ src  │ dst  │  cost   │
│ Int64 │ Int64 │ Utf8 │ Utf8 │ Float64 │
├───────┼───────┼──────┼──────┼─────────┤
│     0 │     0 │ DEN  │ ORD  │     2.5 │
│     0 │     1 │ ORD  │ LIS  │    10.5 │
│     1 │     0 │ DEN  │ JFK  │     3.5 │
│     1 │     1 │ JFK  │ LIS  │    10.5 │
│     2 │     0 │ DEN  │ LHR  │     9.0 │
│     2 │     1 │ LHR  │ LIS  │    11.5 │
└───────┴───────┴──────┴──────┴─────────┘
```

One row per path, with its stops, is the same aggregate as for `shortest_path`, grouped by `path`:

```sql
SELECT path, array_prepend(arg_min(src, step), array_agg(dst ORDER BY step)) AS stops,
       max(cost) AS hours
FROM k_shortest_paths(air, source => 'DEN', target => 'LIS', k => 5, weight => hours)
GROUP BY path
ORDER BY path;
```

```text
┌───────┬──────────────────────┬─────────┐
│ path  │        stops         │  hours  │
│ Int64 │      List(Utf8)      │ Float64 │
├───────┼──────────────────────┼─────────┤
│     0 │ [DEN, ORD, LIS]      │    10.5 │
│     1 │ [DEN, JFK, LIS]      │    10.5 │
│     2 │ [DEN, LHR, LIS]      │    11.5 │
│     3 │ [DEN, ORD, JFK, LIS] │    11.5 │
└───────┴──────────────────────┴─────────┘
```

There are only four ways, so `k => 5` returns four. Of paths that cost the same, the one of fewest edges comes first, and then the one whose nodes come first in the graph's node order (the vertex table's order, or else the order the ids first appear in the edge table), compared from the source on. So the rows are the same every time. A path is its sequence of nodes: two rows joining the same nodes are one step, at the lighter weight, not two paths. The paths are the first `k` of NetworkX's `shortest_simple_paths` (igraph's `get_k_shortest_paths`, GDS's `gds.shortestPath.yens`), though each may order equal ones differently. A large `k` costs time: each path found takes about one search for every step on it.

`all_shortest_paths` returns every path as short as the shortest, in the same rows and order, as NetworkX's `all_shortest_paths` and igraph's `get_all_shortest_paths` do. How many equally short routes are there between members 16 and 26, and who is on all of them?

```sql
WITH paths AS (
  SELECT * FROM all_shortest_paths(karate, source => 16, target => 26, direction => 'both')
)
SELECT dst AS member, (SELECT count(DISTINCT path) FROM paths) AS paths
FROM paths
WHERE dst <> 26
GROUP BY dst
HAVING count(*) = (SELECT count(DISTINCT path) FROM paths)
ORDER BY member;
```

```text
┌────────┬───────┐
│ member │ paths │
│ Int64  │ Int64 │
├────────┼───────┤
│      0 │     8 │
│     33 │     8 │
└────────┴───────┘
```

The number of shortest paths can grow exponentially with the size of the graph, so `all_shortest_paths` stops at `max_paths`, 1,000 unless you say otherwise, and a notice says how many there are in all. With a `weight`, two paths are equally short when their sums, added up from the source, are exactly equal; weights such as 0.1 that binary floating point rounds can make sums differ in their last digit, so for ties that matter use whole numbers (cents, not dollars).

Both take `exclude` and `exclude_edges`, for the best ways round a closed airport. As with `shortest_path`, there are no rows when there is no path, or when the source is the target.

### distances

`distances` returns how far every node is from a source: one row per node it reaches, the source included at distance 0. With a `weight`, the distance is the least total weight of a path; without one, it is the number of edges. `hops` is the number of edges on the path it took and `predecessor` the node before the last on it, NULL for the source, so the rows hold a shortest-path tree. `max_distance` stops at a distance (inclusive), as NetworkX's `cutoff` does. Valjean's nearest companions in Les Misérables, with the weight as the distance:

```sql
SELECT * FROM distances(lesmis, source => 'Valjean', weight => weight,
                        direction => 'both', max_distance => 1)
ORDER BY distance, id
LIMIT 4;
```

```text
┌────────────┬──────────┬───────┬─────────────┐
│     id     │ distance │ hops  │ predecessor │
│    Utf8    │ Float64  │ Int64 │    Utf8     │
├────────────┼──────────┼───────┼─────────────┤
│ Valjean    │      0.0 │     0 │ NULL        │
│ Babet      │      1.0 │     1 │ Valjean     │
│ Bossuet    │      1.0 │     1 │ Valjean     │
│ Claquesous │      1.0 │     1 │ Valjean     │
└────────────┴──────────┴───────┴─────────────┘
```

A node the source cannot reach has no row: on a graph in several pieces, only the source's own piece comes back, and with `direction => 'out'` only the nodes reachable along out-edges. Every member of the karate club is within three friendships of member 0:

```sql
SELECT distance, count(*) AS members
FROM distances(karate, source => 0, direction => 'both')
GROUP BY distance
ORDER BY distance;
```

```text
┌──────────┬─────────┐
│ distance │ members │
│ Float64  │  Int64  │
├──────────┼─────────┤
│      0.0 │       1 │
│      1.0 │      16 │
│      2.0 │       9 │
│      3.0 │       8 │
└──────────┴─────────┘
```

When a node has several shortest paths, `distances` takes the one of fewest edges, and among those the one whose predecessor comes first in the graph's node order (the vertex table's order, or else the order the ids first appear in the edge table). So a query returns the same rows every time, on any number of threads. Weights must be non-negative.

`source` also takes several nodes, a list or a query, and reads them as one source, as NetworkX's `multi_source_dijkstra` does: each is a row at distance 0 with no predecessor, and every other node is measured from the nearest of them. Following `predecessor` from a node leads back to that one. How far everyone in the club is from its two leaders:

```sql
SELECT distance, count(*) AS members
FROM distances(karate, source => [0, 33], direction => 'both')
GROUP BY distance
ORDER BY distance;
```

```text
┌──────────┬─────────┐
│ distance │ members │
│ Float64  │  Int64  │
├──────────┼─────────┤
│      0.0 │       2 │
│      1.0 │      29 │
│      2.0 │       3 │
└──────────┴─────────┘
```

### temporal_reach and earliest_arrival

When each edge happened at a time, a path over the graph may be one that nothing could have followed: money that moved from A to B on Monday did not pay for B's transfer to C the Friday before. These two functions take only paths that respect time, whose edges come in an order in which the times never decrease. Here each row is a transfer between accounts:

```sql
CREATE VIEW payments AS SELECT src, dst, amount, CAST(day AS DATE) AS day FROM (VALUES
  ('Ada', 'Ben', 900, '2026-03-02'), ('Ben', 'Cy', 850, '2026-02-27'),
  ('Ben', 'Dee', 400, '2026-03-04'), ('Dee', 'Eve', 390, '2026-03-04'),
  ('Eve', 'Cy', 380, '2026-03-09'), ('Cy', 'Fay', 800, '2026-03-01')
) AS t(src, dst, amount, day);
CREATE PROPERTY GRAPH ledger
  EDGE TABLES (payments SOURCE KEY (src) DESTINATION KEY (dst));

SELECT * FROM temporal_reach(ledger, seeds => 'Ada', time => day);
```

```text
┌──────┬────────────┬───────┬─────────────┐
│  id  │  arrival   │ hops  │ predecessor │
│ Utf8 │   Date32   │ Int64 │    Utf8     │
├──────┼────────────┼───────┼─────────────┤
│ Ada  │ NULL       │     0 │ NULL        │
│ Ben  │ 2026-03-02 │     1 │ Ada         │
│ Dee  │ 2026-03-04 │     2 │ Ben         │
│ Eve  │ 2026-03-04 │     3 │ Dee         │
│ Cy   │ 2026-03-09 │     4 │ Eve         │
└──────┴────────────┴───────┴─────────────┘
```

`arrival` is the earliest time a path gets to the node, `hops` the number of edges on that path, and `predecessor` the node before the last. Without the times, `distances` finds Cy two steps from Ada and Fay three. In time, Ben had paid Cy before Ada's money came, so it reached Cy only on 9 March, through Dee and Eve, and never got to Fay.

- **Times** can be numbers, dates, timestamps or times of day, from a column or an expression over the edge table, and `arrival` is of the same type (a decimal is read as a double). Text is an error: `CAST` it. So is a NULL time, as a NULL weight is; leave such rows out in the view the graph is defined over. A time of day does not wrap at midnight.
- **Equal times can follow each other**, as Ben's and Dee's transfers of 4 March do, whatever order the table has them in. A date cannot say which came first; a timestamp can.
- **`start` and `end`** bound the edges used, both inclusive: `start => '2026-03-03'` asks where the money that Ada held on 3 March could go. Each is one value: `DATE '…'`, `TIMESTAMP '…'`, a string that reads as one, or a number where the times are numbers. It can also come [from the data](#a-window-from-the-data). A date is its midnight, so over timestamps `end => '2026-03-31'` leaves out what happened during that day.
- **A seed** is a row too, with 0 hops, no predecessor, and `start` as its arrival, NULL without one. Several seeds act as one source.
- **The path** reported is one that gets to each node on its way as early as can be, so following the predecessors back traces it. Of several, it is the one of fewest edges, then the one whose predecessor comes first in the graph's node order. A path of fewer edges that arrives later is not reported.
- **Every row of the edge table counts**: parallel edges at different times are different chances to cross. A self-loop leads nowhere new. A node no such path reaches, an isolated one or one in another component, has no row.
- **`direction => 'both'`** uses each edge either way, for a graph of meetings or calls. `'in'` takes them from destination to source, and its times still never decrease. To ask who could have paid into an account, go back in time as well, with a negative number for a time: `time => -arrow_cast(day, 'Int32'), direction => 'in'` finds the latest day that money could leave each account and still get there, as minus the days since 1970.

`earliest_arrival` returns the path to one node, one row per edge in order, with `edge` its row in the edge table. Its edges can take time to cross, with a departure and an arrival column in place of `time`, and `min_transfer` is the least wait between an arrival and the next departure:

```sql
CREATE VIEW trains AS SELECT src, dst, CAST(dep AS TIME) AS dep, CAST(arr AS TIME) AS arr FROM (VALUES
  ('York', 'Leeds', '09:10:00', '09:35:00'), ('Leeds', 'Hull', '09:40:00', '10:40:00'),
  ('Leeds', 'Hull', '10:10:00', '11:05:00'), ('York', 'Hull', '09:30:00', '11:20:00')
) AS t(src, dst, dep, arr);
CREATE PROPERTY GRAPH railway
  EDGE TABLES (trains SOURCE KEY (src) DESTINATION KEY (dst));

SELECT * FROM earliest_arrival(railway, source => 'York', target => 'Hull',
  departs => dep, arrives => arr, min_transfer => INTERVAL '10 minutes');
```

```text
┌───────┬───────┬───────┬───────┬────────────┬────────────┐
│  src  │  dst  │ edge  │ step  │ departure  │  arrival   │
│ Utf8  │ Utf8  │ Int64 │ Int64 │ Time64(ns) │ Time64(ns) │
├───────┼───────┼───────┼───────┼────────────┼────────────┤
│ York  │ Leeds │     0 │     0 │ 09:10:00   │ 09:35:00   │
│ Leeds │ Hull  │     2 │     1 │ 10:10:00   │ 11:05:00   │
└───────┴───────┴───────┴───────┴────────────┴────────────┘
```

Five minutes at Leeds are too few to catch the 09:40, and the 10:10 still beats the direct train. `start` is the earliest departure and `end` the latest arrival. `min_transfer` is an `INTERVAL`, or a number where the times are numbers; it applies between edges, not before the first, and to `time => …` as well, where it rules out two edges at one time. An edge that arrives before it departs is an error. No rows means that no path respects the times, or that the source is the target.

Both read only the edges of the nodes they reach. Neither limits how long a path may wait at a node.

#### A window from the data

`start`, `end` and `min_transfer` can each be a query of one value, or an expression with one, such as `(SELECT max(day) FROM payments) - INTERVAL '7 days'`. Where Ben's money could go from the day Ada first paid someone:

```sql
SELECT id, arrival, hops FROM temporal_reach(ledger, seeds => 'Ben', time => day,
  start => (SELECT min(day) FROM payments WHERE src = 'Ada'));
```

```text
┌──────┬────────────┬───────┐
│  id  │  arrival   │ hops  │
│ Utf8 │   Date32   │ Int64 │
├──────┼────────────┼───────┤
│ Ben  │ 2026-03-02 │     0 │
│ Dee  │ 2026-03-04 │     1 │
│ Eve  │ 2026-03-04 │     2 │
│ Cy   │ 2026-03-09 │     3 │
└──────┴────────────┴───────┘
```

To start once half of the edges have happened, use `(SELECT median(t) FROM edges)` where the times are numbers. `median` takes no dates or timestamps; for those, `(SELECT t FROM edges ORDER BY t LIMIT 1 OFFSET 500)` is the 501st.

The query runs once, each time the statement does, so a view over the call follows the data. One that returns no row, or NULL, sets no bound, as `NULL` does; more than one row is an error. A function that changes from run to run, such as `now()` or `random()`, is refused, on its own and in the query.

In a `LATERAL` join, each can also read the row it is called for, so one statement can start from several moments:

```sql
SELECT s.start, count(*) - 1 AS reached
FROM (VALUES (DATE '2026-02-27'), (DATE '2026-03-03')) AS s(start),
     LATERAL temporal_reach(ledger, seeds => 'Ben', time => day, start => s.start) r
GROUP BY s.start ORDER BY s.start;
```

```text
┌────────────┬─────────┐
│   start    │ reached │
│   Date32   │  Int64  │
├────────────┼─────────┤
│ 2026-02-27 │       4 │
│ 2026-03-03 │       3 │
└────────────┴─────────┘
```

### personalized_pagerank

`personalized_pagerank` is PageRank whose random jumps all land on a set of seed nodes, instead of anywhere in the graph. A node's score is then how much of a walk that keeps restarting from the seeds ends up at it: a ranking of the whole network by how close each node is to the seeds, counting every route and not just the shortest. It answers "which airports are most within reach of Gunnison", or "which accounts sit nearest these known ones". It takes `seeds` as `hop` does (an id, a list or a query) and returns one `(id, personalized_pagerank)` row per node, the scores summing to 1. Each seed weighs the same, however often it is listed, unless `seeds` is a query of two columns, ids then weights. On the routes above, from Gunnison:

```sql
SELECT id, round(personalized_pagerank, 3) AS score
FROM personalized_pagerank(flights, seeds => 'GUC', weight => passengers)
ORDER BY score DESC;
```

```text
┌──────┬─────────┐
│  id  │  score  │
│ Utf8 │ Float64 │
├──────┼─────────┤
│ DEN  │   0.311 │
│ ORD  │   0.208 │
│ GUC  │   0.161 │
│ SFO  │   0.135 │
│ JFK  │   0.116 │
│ PBI  │   0.045 │
│ ANC  │   0.025 │
└──────┴─────────┘
```

Denver comes first: Gunnison's only route goes there, so every walk from Gunnison passes through it, and Denver's traffic is the heaviest. O'Hare, Denver's busiest link, is next, ahead of Gunnison itself, which keeps what the jumps bring back to it. The rest follow by how much traffic reaches them from Denver. Plain `pagerank` would rank the network as a whole; this ranks it as seen from Gunnison. `damping` (0.85), `max_iter` (100), `tol` (1e-6) and `weight` are `pagerank`'s, and so is the stop, with a notice if `max_iter` comes first. A dangling node's score goes back to the seeds, as NetworkX's `pagerank(G, personalization=...)` sends it. With `direction => 'both'` the graph is read as undirected.

A walk that should start at some seeds more often than at others takes their weights as a second column: `seeds => (SELECT id, weight FROM ...)`. The jumps, and the score of a dangling node, land on each seed in proportion to its weight, as NetworkX's `personalization={id: weight}`. Weights are any non-negative numbers, not only shares. A repeated seed's weights add up, a seed of weight 0 is none, and the weight of an id that is not in the graph is left out of the total, with a notice. A negative or NULL weight is an error, and so are weights that are all 0. From Gunnison three times as often as from Palm Beach:

```sql
SELECT id, round(personalized_pagerank, 3) AS score
FROM personalized_pagerank(flights, weight => passengers,
                           seeds => (SELECT * FROM (VALUES ('GUC', 3), ('PBI', 1)) AS s(id, weight)))
ORDER BY score DESC
LIMIT 3;
```

```text
┌──────┬─────────┐
│  id  │  score  │
│ Utf8 │ Float64 │
├──────┼─────────┤
│ DEN  │   0.269 │
│ ORD  │   0.216 │
│ JFK  │   0.161 │
└──────┴─────────┘
```

Several seeds are one starting point, with one score for each node. For a ranking from each seed on its own, pass `per_seed => true`: a `seed` column comes first, and each seed has a row for every node, with the scores of a call for that seed alone. The two airports nearest to each of three, themselves aside:

```sql
SELECT seed, id, round(personalized_pagerank, 3) AS score
FROM personalized_pagerank(flights, seeds => ['GUC', 'PBI', 'ANC'], weight => passengers,
                           per_seed => true)
WHERE id <> seed
QUALIFY row_number() OVER (PARTITION BY seed ORDER BY personalized_pagerank DESC, id) <= 2
ORDER BY seed, score DESC;
```

```text
┌──────┬──────┬─────────┐
│ seed │  id  │  score  │
│ Utf8 │ Utf8 │ Float64 │
├──────┼──────┼─────────┤
│ ANC  │ SFO  │   0.258 │
│ ANC  │ DEN  │   0.245 │
│ GUC  │ DEN  │   0.311 │
│ GUC  │ ORD  │   0.208 │
│ PBI  │ JFK  │   0.297 │
│ PBI  │ ORD  │   0.239 │
└──────┴──────┴─────────┘
```

That is as many rows as seeds times nodes: from a thousand seeds in a graph of a million nodes it is a billion, so give it the seeds you need. A repeated seed counts once, a node its seed does not reach scores 0, and seeds with weights are an error, as a weight changes nothing for a seed alone.

### node_similarity

`node_similarity` compares nodes by the neighbours they share: which packages have nearly the same dependencies, which accounts follow the same people. For each node it returns the others most like it, one `(id, other, similarity, shared)` row per pair, `shared` being how many neighbours the two have in common:

```sql
SELECT *
FROM node_similarity(karate, seeds => 0, top_k => 3, direction => 'both');
```

```text
┌───────┬───────┬─────────────────────┬────────┐
│  id   │ other │     similarity      │ shared │
│ Int64 │ Int64 │       Float64       │ Int64  │
├───────┼───────┼─────────────────────┼────────┤
│     0 │     1 │  0.3888888888888889 │      7 │
│     0 │     3 │ 0.29411764705882354 │      5 │
│     0 │     2 │ 0.23809523809523808 │      5 │
└───────┴───────┴─────────────────────┴────────┘
```

`direction` says which neighbours count: `'out'` (the default) compares nodes by what they point to, `'in'` by what points to them, and `'both'` by either. `metric` is the score:

| `metric`                    | Score of two nodes                                                             |
| --------------------------- | ------------------------------------------------------------------------------ |
| `'jaccard'` (the default)   | shared neighbours over the neighbours of either                                |
| `'overlap'`                 | shared neighbours over the neighbours of the one that has fewer                |
| `'cosine'`                  | shared neighbours over the square root of the product of their two counts      |
| `'common_neighbors'`        | shared neighbours                                                              |
| `'adamic_adar'`             | the sum over the shared neighbours of 1 / ln(degree): a rare one counts more   |
| `'resource_allocation'`     | the sum over the shared neighbours of 1 / degree: a rare one counts more still |
| `'preferential_attachment'` | the product of their two counts of neighbours                                  |

They are NetworkX's `jaccard_coefficient`, `common_neighbors`, `adamic_adar_index`, `resource_allocation_index` and `preferential_attachment`, which NetworkX has for undirected graphs only (`direction => 'both'` here). The degree of a shared neighbour is the number of nodes that have it as a neighbour, so with `'out'` it is how many nodes point to it. `'jaccard'`, `'overlap'` and `'cosine'` also take a `weight`: the lesser weight of each shared neighbour over the greater, and the cosine of the two nodes' weights. A neighbour counts once, however many rows join it, and a self-loop is not a neighbour.

Every pair of nodes could be a row, so a call needs a limit: `top_k`, a `min_similarity` above 0, or `seeds`, the nodes to find similar ones for. Only nodes that share a neighbour are compared, and only scores above 0 returned, the most similar first and ties in the graph's node order. A pair comes from each of its ends; `WHERE id < other` keeps it once.

The time goes to the hubs: a neighbour that 10,000 nodes have makes 100 million pairs. `degree_cutoff => 1000` leaves out the pairs that share only neighbours more than 1,000 nodes have, which say little about them. The pairs left keep their full score. (GDS's `degreeCutoff` is another thing: it leaves out nodes with few neighbours of their own.)

To score pairs you already have, give them as a query, `pairs => (SELECT a, b FROM …)`: one row for each, whatever it scores. This is link prediction. Of the members who share no tie, these are the likeliest to form one:

```sql
SELECT p.id, p.other, round(p.similarity, 3) AS adamic_adar, p.shared
FROM node_similarity(karate, metric => 'adamic_adar', direction => 'both', pairs => (
  SELECT a.id, b.id
  FROM degree(karate) a JOIN degree(karate) b ON a.id < b.id
  WHERE NOT EXISTS (SELECT 1 FROM ties e WHERE e.src = a.id AND e.dst = b.id)
)) p
ORDER BY adamic_adar DESC, p.id
LIMIT 3;
```

```text
┌───────┬───────┬─────────────┬────────┐
│  id   │ other │ adamic_adar │ shared │
│ Int64 │ Int64 │   Float64   │ Int64  │
├───────┼───────┼─────────────┼────────┤
│     2 │    33 │       4.719 │      6 │
│     0 │    33 │       2.711 │      4 │
│     1 │    33 │       2.253 │      3 │
└───────┴───────┴─────────────┴────────┘
```

A pair with an id that is not a node is skipped, with a notice. Two nodes with no neighbours at all score 0, as in NetworkX. A node paired with itself shares every neighbour it has; one that no other node has would divide Adamic-Adar by ln(1) = 0, and adds 0 instead, where NetworkX fails.

### max_flow, max_flow_edges and min_cut

`max_flow` returns how much can get from `source` to `target` when every edge carries at most its `capacity`, an expression over the edge table's columns: seats on a route, bandwidth on a link. Without a capacity every edge carries 1, and the flow is the number of paths from source to target that share no edge. Parallel edges add up their capacities. Flow follows the edges' direction; with `direction => 'both'` an edge carries up to its capacity either way. It returns one row:

```sql
SELECT * FROM max_flow(karate, source => 0, target => 33, direction => 'both');
```

```text
┌──────────┐
│ max_flow │
│ Float64  │
├──────────┤
│     10.0 │
└──────────┘
```

`min_cut` takes the same parameters and returns the edges that limit the flow: the fewest, or lightest, edges whose removal leaves no way from source to target. One row per edge, `src`, `dst` and `edge` as `bridges` does, then its `capacity`, in edge-table order. The capacities add up to `max_flow`. When there is more than one such cut, it is the one nearest the target, as in NetworkX's `minimum_cut`:

```sql
SELECT * FROM min_cut(karate, source => 0, target => 33, direction => 'both');
```

```text
┌───────┬───────┬───────┬──────────┐
│  src  │  dst  │ edge  │ capacity │
│ Int64 │ Int64 │ Int64 │ Float64  │
├───────┼───────┼───────┼──────────┤
│     0 │     8 │     7 │      1.0 │
│     0 │    31 │    15 │      1.0 │
│     1 │    30 │    23 │      1.0 │
│     2 │     8 │    26 │      1.0 │
│     2 │    27 │    29 │      1.0 │
│     2 │    28 │    30 │      1.0 │
│     2 │    32 │    31 │      1.0 │
│     9 │    33 │    44 │      1.0 │
│    13 │    33 │    45 │      1.0 │
│    19 │    33 │    52 │      1.0 │
└───────┴───────┴───────┴──────────┘
```

`max_flow_edges` takes the same parameters and returns where the flow goes: one row per edge that carries some of it, `src`, `dst`, `edge` and `capacity` as `min_cut` has them, then its `flow`, in edge-table order. Each flow is above 0 and at most the capacity, what flows into a node flows out of it (except at the source and the target), and the flows leaving the source add up to `max_flow`. Here are the ten units leaving node 0:

```sql
SELECT * FROM max_flow_edges(karate, source => 0, target => 33, direction => 'both')
WHERE src = 0;
```

```text
┌───────┬───────┬───────┬──────────┬─────────┐
│  src  │  dst  │ edge  │ capacity │  flow   │
│ Int64 │ Int64 │ Int64 │ Float64  │ Float64 │
├───────┼───────┼───────┼──────────┼─────────┤
│     0 │     1 │     0 │      1.0 │     1.0 │
│     0 │     2 │     1 │      1.0 │     1.0 │
│     0 │     3 │     2 │      1.0 │     1.0 │
│     0 │     7 │     6 │      1.0 │     1.0 │
│     0 │     8 │     7 │      1.0 │     1.0 │
│     0 │    12 │    10 │      1.0 │     1.0 │
│     0 │    13 │    11 │      1.0 │     1.0 │
│     0 │    17 │    12 │      1.0 │     1.0 │
│     0 │    19 │    13 │      1.0 │     1.0 │
│     0 │    31 │    15 │      1.0 │     1.0 │
└───────┴───────┴───────┴──────────┴─────────┘
```

`src` and `dst` are the edge's ends in the direction the flow runs: as stored with `direction => 'out'`, the other way round with `'in'`, which sends the flow against the rows, and with `'both'` whichever way the edge's flow goes, so an edge stored from `b` to `a` that carries flow from `a` to `b` is the row `src` `a`, `dst` `b`. No edge carries flow both ways, and no loop of edges carries flow round it (opposite flows on parallel edges cancel too), so every row lies on a route from the source to the target. Parallel edges are rows of their own, each with its share.

A graph usually has many maximum flows that split the flow among edges differently; `max_flow_edges` returns one of them, the same one on every run and any number of threads. NetworkX's `maximum_flow` returns a maximum flow too, but its split can differ; the totals agree. With fractional capacities the flows into and out of a node agree up to floating-point rounding.

`source` and `target` each take one node or several, as a list or a query: the flow may then leave any source and reach any target, as if a super source fed every source and a super sink drained every target. No node may be both.

`max_steps` counts only paths of at most that many edges. On a route network, the capacity of any number of stops is rarely the question; nonstop (`max_steps => 1`) and one-stop (`max_steps => 2`) capacity are, and two-stop (`max_steps => 3`) for the longer trips. Within two hops, every path is a direct edge from a source to a target, or two edges through one other node, and no two such paths share an edge, so each carries all it can: an edge's capacity, or the less of what reaches the node in between from the sources and what leaves it for the targets. `min_cut` is then the direct edges and, for each node in between, the edges on its lighter side (the side nearer the target on a tie), and `max_flow_edges` fills each path's edges in edge-table order.

Within three hops, paths can share edges, but each edge has only one place on them: an edge from a source can only be a path's first, an edge into a target only its last, and an edge between two other nodes only the middle of a two-stop path. So the flow is still an ordinary maximum flow, over a layered copy of the graph, and `min_cut` is that flow's cut nearest the target. Checked against the path linear program (every simple path of at most three edges, each edge within its capacity), it is the same number. Members 0 and 33 share no tie, but four members know both, and two more paths reach 33 through two others:

```sql
SELECT (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, direction => 'both', max_steps => 1)) AS direct,
       (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, direction => 'both', max_steps => 2)) AS one_between,
       (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, direction => 'both', max_steps => 3)) AS two_between,
       (SELECT max_flow FROM max_flow(karate, source => [0, 1], target => [32, 33], direction => 'both', max_steps => 2)) AS leaders;
```

```text
┌─────────┬─────────────┬─────────────┬─────────┐
│ direct  │ one_between │ two_between │ leaders │
│ Float64 │   Float64   │   Float64   │ Float64 │
├─────────┼─────────────┼─────────────┼─────────┤
│     0.0 │         4.0 │         6.0 │     6.0 │
└─────────┴─────────────┴─────────────┴─────────┘
```

From `max_steps => 4` on, an edge can have two places: the second edge of one path and the third of another. The flow is then no longer an ordinary maximum flow but the linear program above, the most that can be sent when any amount may go down each path of at most that many edges, and `max_flow` solves it exactly (its answer is proved, to about nine digits). Two things change:

- **Flows can be fractions when every capacity is whole.** The most that can be sent in whole units is another question, an NP-hard one, and Ursa does not answer it. With no limit, or one of at most 3, whole capacities still give a whole flow.
- **There is no minimum cut to go with it.** The fewest edges that break every path of at most four edges can weigh more than the flow, and finding them is NP-hard too, so `min_cut` takes `max_steps` up to 3 and is an error above.

Eight stops joined by nine two-way tracks show both. Three trips of at most five tracks lead from `s` to `t`: the direct one through `b`, and two that share the track between `a` and `b`, one each way. Any two of the three share a track, so in whole units only one can run, and it takes two closed tracks to stop them all; but half a unit on each makes 1.5:

```sql
CREATE VIEW tracks AS SELECT * FROM (VALUES
  ('s', 'p'), ('p', 'q'), ('q', 'a'), ('a', 'b'), ('b', 't'),
  ('s', 'b'), ('a', 'r'), ('r', 'u'), ('u', 't')
) AS v(src, dst);
CREATE PROPERTY GRAPH rail
  EDGE TABLES (tracks SOURCE KEY (src) DESTINATION KEY (dst));

SELECT * FROM max_flow(rail, source => 's', target => 't', direction => 'both', max_steps => 5);
```

```text
┌──────────┐
│ max_flow │
│ Float64  │
├──────────┤
│      1.5 │
└──────────┘
```

```sql
SELECT * FROM max_flow_edges(rail, source => 's', target => 't', direction => 'both', max_steps => 5);
```

```text
┌──────┬──────┬───────┬──────────┬─────────┐
│ src  │ dst  │ edge  │ capacity │  flow   │
│ Utf8 │ Utf8 │ Int64 │ Float64  │ Float64 │
├──────┼──────┼───────┼──────────┼─────────┤
│ s    │ p    │     0 │      1.0 │     0.5 │
│ p    │ q    │     1 │      1.0 │     0.5 │
│ q    │ a    │     2 │      1.0 │     0.5 │
│ a    │ b    │     3 │      1.0 │     0.5 │
│ b    │ a    │     3 │      1.0 │     0.5 │
│ b    │ t    │     4 │      1.0 │     1.0 │
│ s    │ b    │     5 │      1.0 │     1.0 │
│ a    │ r    │     6 │      1.0 │     0.5 │
│ r    │ u    │     7 │      1.0 │     0.5 │
│ u    │ t    │     8 │      1.0 │     0.5 │
└──────┴──────┴───────┴──────────┴─────────┘
```

`max_flow_edges` gives the total of the paths on each edge. Within four steps or more it cancels nothing: with `direction => 'both'` an edge that paths use in both directions, as `a` to `b` here, is two rows, together within its capacity, and flow can run round a loop of edges. Taking those off would leave paths longer than the limit.

A limit of the number of nodes less 1 or more is no limit, as no path is longer, and gives what `NULL` does, for `min_cut` too. The cost depends on how far the limit bites. Often the flow without a limit has short paths enough, and the answer takes about as long as that flow. On a synthetic graph of a million nodes and 10 million edges, between the two busiest nodes, limits of 4 and 6 took 5 to 10 seconds, and 50 in the hardest of eight cases; between two sets of 50 busy nodes, three minutes. On a network the size of the world's air routes (3,400 airports, 67,000 routes) a pair takes some hundredths of a second. The work is capped at a few minutes and a few GB: a problem that needs more is an error that says what the flow is known to be between, never an estimate.

A source that is the target is an error. An id from a query that is not a node gives no row, as for `shortest_path`.

### node_connectivity and min_node_cut

`min_cut` closes edges; `min_node_cut` closes nodes. It returns the fewest nodes, other than the source and the target, whose removal leaves no path from `source` to `target`, one row each, `id`, in the graph's node order. `node_connectivity` returns how many they are, in one row, which is also the number of paths from source to target that share no node in between, as `max_flow` without a capacity is the number that share no edge. Ten paths that share no tie join the club's two leaders, but only six that share no member:

```sql
SELECT (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, direction => 'both')) AS ties,
       (SELECT node_connectivity FROM node_connectivity(karate, source => 0, target => 33, direction => 'both')) AS members;
```

```text
┌─────────┬─────────┐
│  ties   │ members │
│ Float64 │  Int64  │
├─────────┼─────────┤
│    10.0 │       6 │
└─────────┴─────────┘
```

```sql
SELECT * FROM min_node_cut(karate, source => 0, target => 33, direction => 'both');
```

```text
┌───────┐
│  id   │
│ Int64 │
├───────┤
│     2 │
│     8 │
│    13 │
│    19 │
│    30 │
│    31 │
└───────┘
```

Both take `source` and `target` as `max_flow` does, one node or several each: the cut then separates every source from every target. Paths follow the edges' direction unless `direction` says otherwise. When several cuts are the smallest, it is the one nearest the target; NetworkX's `minimum_node_cut` can return another of the same size. Parallel edges and self-loops change nothing. If there is no path to begin with, as between two components, `node_connectivity` is 0 and `min_node_cut` has no rows.

An edge from a source straight to a target leaves no node in between to remove, so no set of nodes separates them, and both functions say so in an error:

```sql
SELECT * FROM min_node_cut(karate, source => 0, target => 1);
```

```text
Error: min_node_cut(): an edge joins source 0 and target 1, so removing other nodes cannot separate them; leave such edges out with exclude_edges, or cut edges with min_cut()
```

Leave such edges out with [`exclude_edges`](#what-if-a-node-or-an-edge-closed) to ask about the rest of the paths. A source that is the target is an error, and an id from a query that is not a node gives no row, as for `max_flow`.

### topological_sort, find_cycle and longest_path

These three are for dependency graphs: packages, build steps, pipelines, citations, lineage. A graph whose edges never lead back to where they started is a directed acyclic graph, and its nodes can be put in an order in which every dependency is met. Here each row says that one package needs another, and how many minutes the other takes to build:

```sql
CREATE VIEW needs AS SELECT * FROM (VALUES
  ('app', 'web', 4.0), ('app', 'db', 9.0), ('web', 'http', 2.0), ('web', 'json', 1.0),
  ('db', 'json', 1.0), ('http', 'tls', 3.0), ('tls', 'crypto', 2.0)
) AS t(package, dependency, minutes);
CREATE PROPERTY GRAPH packages
  EDGE TABLES (needs SOURCE KEY (package) DESTINATION KEY (dependency));

SELECT * FROM topological_sort(packages, direction => 'in');
```

```text
┌────────┬──────────┬───────┐
│   id   │ position │ layer │
│  Utf8  │  Int64   │ Int64 │
├────────┼──────────┼───────┤
│ json   │        0 │     0 │
│ crypto │        1 │     0 │
│ db     │        2 │     1 │
│ tls    │        3 │     1 │
│ http   │        4 │     2 │
│ web    │        5 │     3 │
│ app    │        6 │     4 │
└────────┴──────────┴───────┘
```

`position` is the node's place in the order, from 0, and `layer` how deep it sits: 0 for a node that waits for nothing, else one more than the largest layer among the nodes it waits for (NetworkX's `topological_generations`). Nodes of one layer do not depend on each other, so a layer is what can be built at once, and the largest layer is the depth of the longest chain. Within a layer, nodes go in the graph's node order.

`direction` says what an edge means. With `'out'`, the default, an edge's source comes before its destination, as NetworkX has it: right when edges read "is needed by" or "then". With `'in'` its destination comes first: right when edges read "depends on", as here. An edge read both ways would be a circle, so there is no `'both'`.

`longest_path` is the critical path: the chain that no amount of parallel work shortens. It returns the rows `shortest_path` does. Without a `weight` it is the path of most edges; with one, of the greatest total:

```sql
SELECT * FROM longest_path(packages, weight => minutes, direction => 'in');
```

```text
┌────────┬──────┬───────┬─────────┐
│  src   │ dst  │ step  │  cost   │
│  Utf8  │ Utf8 │ Int64 │ Float64 │
├────────┼──────┼───────┼─────────┤
│ crypto │ tls  │     0 │     2.0 │
│ tls    │ http │     1 │     5.0 │
│ http   │ web  │     2 │     7.0 │
│ web    │ app  │     3 │    11.0 │
└────────┴──────┴───────┴─────────┘
```

The app can be ready to build after 11 minutes at the earliest. Of several longest paths it takes one of the most edges, then the first in node order. Weights must be non-negative. For the longest unweighted path to every node, use `layer`.

A graph with a cycle has no such order, and both functions say so:

```sql
CREATE VIEW tangled AS SELECT * FROM (VALUES
  ('app', 'http'), ('http', 'tls'), ('tls', 'crypto'), ('crypto', 'http')
) AS t(package, dependency);
CREATE PROPERTY GRAPH tangle
  EDGE TABLES (tangled SOURCE KEY (package) DESTINATION KEY (dependency));
```

```sql
SELECT * FROM topological_sort(tangle);
```

```text
Error: topological_sort(): the graph has a cycle through 'http', so it has no topological order; find_cycle() returns the edges of one
```

`find_cycle` returns one cycle, an edge per row in order, with the edge's row in the edge table:

```sql
SELECT * FROM find_cycle(tangle) ORDER BY step;
```

```text
┌────────┬────────┬───────┬───────┐
│  src   │  dst   │ edge  │ step  │
│  Utf8  │  Utf8  │ Int64 │ Int64 │
├────────┼────────┼───────┼───────┤
│ http   │ tls    │     1 │     0 │
│ tls    │ crypto │     2 │     1 │
│ crypto │ http   │     3 │     2 │
└────────┴────────┴───────┴───────┘
```

On a graph without cycles it returns no rows, so `SELECT count(*) = 0 AS is_dag FROM find_cycle(packages)` answers whether a graph is acyclic. A self-loop is a cycle of one edge, and two nodes joined both ways are a cycle of two. A tangled graph can have a great many cycles; this is one, the same every run, and the shortest through the node it starts at. With `source => 'app'` it looks only at what `app` reaches, and takes a cycle through `app` if there is one. To order the rest of a graph that has cycles, leave the edges of the cycles out with [`exclude_edges`](#what-if-a-node-or-an-edge-closed).

### bipartite_projection, bipartite_sets and max_matching

A lot of tables join two kinds of thing: authors and papers, customers and products, crates and owners. Such a graph is two-mode, or bipartite: every edge runs between the two sides, and none within one. These three functions are for it. Here, who wrote what:

```sql
CREATE VIEW wrote AS SELECT * FROM (VALUES
  ('Ada', 'graphs'), ('Ben', 'graphs'), ('Cleo', 'graphs'),
  ('Ada', 'trees'), ('Ben', 'trees'), ('Cleo', 'flows'), ('Dan', 'flows'), ('Dan', 'cuts')
) AS t(author, paper);
CREATE PROPERTY GRAPH papers
  EDGE TABLES (wrote SOURCE KEY (author) DESTINATION KEY (paper));

SELECT * FROM bipartite_projection(papers, metric => 'newman');
```

```text
┌──────┬──────┬─────────┬────────┐
│ src  │ dst  │ weight  │ shared │
│ Utf8 │ Utf8 │ Float64 │ Int64  │
├──────┼──────┼─────────┼────────┤
│ Ada  │ Ben  │     1.5 │      2 │
│ Ada  │ Cleo │     0.5 │      1 │
│ Ben  │ Cleo │     0.5 │      1 │
│ Cleo │ Dan  │     1.0 │      1 │
└──────┴──────┴─────────┴────────┘
```

`bipartite_projection` is the graph of one side: two authors are joined when they share a paper. It returns one `(src, dst, weight, shared)` row per pair, `shared` being how many neighbours the two have in common.

No side needs a label, because `direction` picks one. With edges stored from left to right, `'out'`, the default, joins the sources that point to the same destination (here the authors), and `'in'` joins the destinations that one source points to (the papers with an author in common). If your edges are stored in both directions, either value gives both sides at once. When the graph has a vertex table for each side, name the side by its table instead ([below](#two-vertex-tables)).

`metric` is the weight:

| `metric`                | Weight of a pair                                                                                     | NetworkX (`nx.bipartite`)                              |
| ----------------------- | ---------------------------------------------------------------------------------------------------- | ------------------------------------------------------ |
| `'count'` (the default) | shared neighbours                                                                                    | `weighted_projected_graph`                             |
| `'jaccard'`             | shared neighbours over the neighbours of either                                                      | `overlap_weighted_projected_graph`                     |
| `'overlap'`             | shared neighbours over the neighbours of the one that has fewer                                      | `overlap_weighted_projected_graph` with `jaccard=False` |
| `'newman'`              | the sum over the shared neighbours of 1 / (degree - 1): a paper by many authors ties each pair less  | `collaboration_weighted_projected_graph`               |

Each pair is one row, so the result is the edge table of an undirected graph. Put it in a view, create a graph over the view, and run any algorithm on it with `direction => 'both'`:

```sql
CREATE VIEW coauthors AS SELECT * FROM bipartite_projection(papers, metric => 'newman');
CREATE PROPERTY GRAPH coauthorship
  EDGE TABLES (coauthors SOURCE KEY (src) DESTINATION KEY (dst));

SELECT id, strength
FROM strength(coauthorship, weight => weight, direction => 'both')
ORDER BY strength DESC, id;
```

```text
┌──────┬──────────┐
│  id  │ strength │
│ Utf8 │ Float64  │
├──────┼──────────┤
│ Ada  │      2.0 │
│ Ben  │      2.0 │
│ Cleo │      2.0 │
│ Dan  │      1.0 │
└──────┴──────────┘
```

A node that shares nothing is in no row, so it is not in the new graph. Newman's weight adds up to something plain: an author's strength is the number of their papers that have a co-author.

A projection can be far larger than the graph it comes from: a product bought by 10,000 customers joins 50 million pairs of them. Two parameters bound it. `min_shared => 2` returns only the pairs that share at least two neighbours. `degree_cutoff => 1000` leaves out the pairs that share only neighbours joined to more than 1,000 nodes, and saves the time spent on them; the pairs left keep their full weight. For each node's few closest others instead of every pair, use [`node_similarity`](#node_similarity).

`bipartite_sets` finds the two sides, one `(id, side)` row per node, reading the edges as undirected:

```sql
SELECT side, string_agg(id, ', ' ORDER BY id) AS nodes
FROM bipartite_sets(papers)
GROUP BY side
ORDER BY side;
```

```text
┌───────┬────────────────────────────┐
│ side  │           nodes            │
│ Int64 │         LargeUtf8          │
├───────┼────────────────────────────┤
│     0 │ Ada, Ben, Cleo, Dan        │
│     1 │ cuts, flows, graphs, trees │
└───────┴────────────────────────────┘
```

Side 0 is the side of the first node, in the graph's node order. In a graph of several components each one starts again with its own first node, so side 0 of one component and side 0 of another need not be the same kind of thing: join the ids to your tables if you need to know which is which. A node without edges is on side 0. (NetworkX's `bipartite.color` does the same up to which side is 0; its `bipartite.sets` refuses a graph that is not connected.)

A graph has two sides exactly when none of its cycles has an odd number of edges. The karate club has triangles, so it has none, and that is an error:

```sql
SELECT * FROM bipartite_sets(karate);
```

```text
Error: bipartite_sets(): the graph is not bipartite: 1 is on a cycle of an odd number of edges, so the nodes do not split into two sides with every edge between them
```

A self-loop is a cycle of one edge. On a graph you expected to be two-mode, the usual cause is ids that mean two things, such as customer 7 and product 7: a graph has one set of node ids, so the two become one node. Make them different in the view the graph reads, for example `'c' || customer_id` and `'p' || product_id`, or give each side its own vertex table ([below](#two-vertex-tables)). `bipartite_projection` never checks for this, as it needs no sides.

`max_matching` pairs the sides off: as many edges as possible, no two of which share a node (Hopcroft and Karp's algorithm). Each paper needs a speaker, and nobody can give two talks:

```sql
SELECT * FROM max_matching(papers);
```

```text
┌──────┬────────┬───────┐
│ src  │  dst   │ edge  │
│ Utf8 │  Utf8  │ Int64 │
├──────┼────────┼───────┤
│ Ada  │ graphs │     0 │
│ Ben  │ trees  │     4 │
│ Cleo │ flows  │     5 │
│ Dan  │ cuts   │     7 │
└──────┴────────┴───────┘
```

`edge` is the edge's row in the edge table, and rows are in its order. The number of rows is the size of NetworkX's `bipartite.hopcroft_karp_matching`. Many matchings can be that large; this is one, the same every run. A node that is in no row could not be paired without leaving out another. It works on several components at once, and a graph that is not bipartite is an error, as above. Every edge counts the same: the assignment problem, the matching of least or greatest total weight, is not supported.

#### Two vertex tables

When each side has a table of its own, declare both, and the sides are the two tables:

```sql
CREATE VIEW customers AS SELECT * FROM (VALUES (1, 'Ada'), (2, 'Ben'), (3, 'Cleo')) AS t(id, name);
CREATE VIEW products AS SELECT * FROM (VALUES (1, 'lamp'), (2, 'desk'), (3, 'sofa')) AS t(id, title);
CREATE VIEW bought AS SELECT * FROM (VALUES (1, 1), (1, 2), (2, 1), (2, 2), (3, 2)) AS t(customer, product);
CREATE PROPERTY GRAPH shop
  VERTEX TABLES (customers KEY (id), products KEY (id))
  EDGE TABLES (
    bought SOURCE KEY (customer) REFERENCES customers (id)
           DESTINATION KEY (product) REFERENCES products (id)
  );

SELECT a.title, b.title AS with_title, p.shared
FROM bipartite_projection(shop, products, bought) p
JOIN products a ON a.id = p.src
JOIN products b ON b.id = p.dst;
```

```text
┌───────┬────────────┬────────┐
│ title │ with_title │ shared │
│ Utf8  │    Utf8    │ Int64  │
├───────┼────────────┼────────┤
│ lamp  │ desk       │      2 │
└───────┴────────────┴────────┘
```

The vertex table named after the graph is the side to project onto: `bipartite_projection(shop, customers, bought)` joins customers. It says the same as `direction`, `'out'` for the source's table and `'in'` for the destination's; giving both is an error if they disagree. With one edge table you can leave the names out, and `direction` decides.

- **Ids may repeat across the tables.** Customer 1 and product 1 above are two nodes. An id is looked up in its own end's table, so an edge whose source is no customer is left out even if a product has that id.
- **The two keys may have different types**, a text ticket number and an integer flight id. Each column of one side's ids has its own table's type. The `id` of `bipartite_sets`, which holds both, is then text.
- **`bipartite_sets`** gives side 0 to every row of the source's table and 1 to every row of the destination's, in every component, and rows without edges are included. It never fails for a cycle, as every edge runs from one table to the other. `side` tells apart two nodes with one id.
- **`max_matching`** pairs rows of the two tables; `src` is the source's and `dst` the destination's.
- **`exclude_edges`** takes source ids and then destination ids. `exclude` takes ids of either table, and an id that is in both is an error, as it doesn't say which node to leave out.

Every other function runs on edges within one vertex table and refuses such an edge table. To run one, define a graph over the edge table without vertex tables, with ids that differ between the sides, or project first.

### random_walk

`random_walk` returns walks as rows: one per step, with the walk's number and position. Give it a `random_seed` for walks you can reproduce:

```sql
SELECT * FROM random_walk(karate, seeds => [0, 1], steps => 4, walks_per_node => 2, random_seed => 7);
```

Each row is `(walk_id, step, id, start)`: the walk, the position in it, the node there, and the seed the walk started from. Step 0 is the seed itself. By default a step takes any out-edge of the node it is at, all as likely. The options change that:

| Option | What it does |
| --- | --- |
| `weight => …` | Takes an edge with probability in proportion to its weight. An edge of weight 0 is never taken. |
| `direction => …` | Follows out-edges (`'out'`, the default), in-edges (`'in'`), or both (`'both'`). |
| `restart => …` | Jumps back to the walk's seed with this probability at each step, instead of following an edge: a random walk with restart. |
| `return_factor => …` | node2vec's *p*. Above 1, a walk steps straight back to the node it came from less often; below 1, more often. |
| `in_out_factor => …` | node2vec's *q*. Above 1, a walk stays near the node it came from; below 1, it moves outward more often. |

How often walks with restart visit each node says how close it is to the seed, counting every route. The characters nearest Marius, by how often they share a scene:

```sql
SELECT id, count(*) AS visits
FROM random_walk(lesmis, seeds => ['Marius'], steps => 20, walks_per_node => 1000,
                 weight => weight, direction => 'both', restart => 0.15, random_seed => 7)
WHERE id <> 'Marius'
GROUP BY id ORDER BY visits DESC, id LIMIT 5;
```

```text
┌──────────────┬────────┐
│      id      │ visits │
│     Utf8     │ Int64  │
├──────────────┼────────┤
│ Valjean      │   2072 │
│ Cosette      │   1463 │
│ Courfeyrac   │   1051 │
│ Enjolras     │   1026 │
│ Gillenormand │    846 │
└──────────────┴────────┘
```

`personalized_pagerank` computes the same kind of score exactly, without sampling; use the walks when you want the routes themselves. A restart is a step like any other: its row's `id` is the seed, and it counts towards `steps`.

`return_factor` and `in_out_factor` make each step depend on the one before, as in node2vec. At node `v`, having come from `t`, an edge to `x` counts for its weight (1 without a weight) times

- 1 / `return_factor` if `x` is `t`;
- 1 if `x` is a neighbour of `t`: a node the walk could have stepped to from `t`. That is an edge from `t` to `x` with `'out'`, from `x` to `t` with `'in'`, and either with `'both'`. An edge of weight 0 is enough here;
- 1 / `in_out_factor` for any other `x`.

The first step, and the step after a restart, have no node before them and ignore both factors. To train node embeddings, write the walks to a Parquet file, one row per walk: the list of ids is the sentence a word2vec trainer takes.

```sql
COPY (
  SELECT walk_id, array_agg(id ORDER BY step) AS walk
  FROM random_walk(karate, seeds => (SELECT id FROM karate.nodes), steps => 80, walks_per_node => 10,
                   direction => 'both', return_factor => 0.5, in_out_factor => 2, random_seed => 42)
  GROUP BY walk_id
) TO 'walks.parquet';
```

A walk stops early at a node with no edge to follow: no out-edges with `'out'`, an isolated node, or edges that all weigh 0. With `restart`, it stops there too, unless that step is a restart. A walk never leaves its seed's component. Parallel edges are each a way to go, so they add up. With `'both'`, two nodes joined both ways are joined by two edges, and a self-loop, which leads back to its own node, counts twice. The same `random_seed` gives the same walks on any number of threads.

The options are those of GDS's `gds.randomWalk` (`returnFactor`, `inOutFactor`, `relationshipWeightProperty`), igraph's `random_walk(weights=, mode=)` and node2vec; NetworkX has no random walks.

### induced_edges

`induced_edges` returns the graph's edges among a set of nodes: the edges whose two ends are both in the set. With a query for the nodes, it returns the part of a graph another function picked, such as the ten highest-ranked members and the ties among them:

```sql
SELECT count(*) AS ties
FROM induced_edges(karate, nodes => (
  SELECT id FROM pagerank(karate, direction => 'both') ORDER BY pagerank DESC LIMIT 10
));
```

The [function reference](/docs/reference/functions/#traversals) lists every traversal's parameters.

## Spread on a network

These functions simulate something that moves along the edges: a rumour, an infection, a failure. They answer what it reaches from given nodes, how fast, and which nodes to start from. The karate club's friendships go both ways and are stored once, so every call here says `direction => 'both'`.

### cascade: who hears it?

`cascade` runs the independent cascade model. The seeds are active at step 0. A node that has just become active gets one chance at each of its edges, in the next step: with `probability` (0.1 by default) the node at the other end becomes active too. It never tries again. The run ends when no one new is active. `cascade` runs this `runs` times (1000) and gives each node the share of the runs that reached it, `reached_share`, and the step at which they did on average, `mean_step`. A rumour starts with the instructor, member 0, and each friend passes it on to a friend with probability 0.2:

```sql
SELECT id, club, round(reached_share, 2) AS reached_share, round(mean_step, 1) AS mean_step
FROM cascade(karate, seeds => 0, probability => 0.2, direction => 'both', runs => 10000, seed => 1) c
JOIN karate.nodes USING (id)
WHERE c.id IN (0, 1, 2, 11, 33)
ORDER BY reached_share DESC;
```

```text
┌───────┬─────────┬───────────────┬───────────┐
│  id   │  club   │ reached_share │ mean_step │
│ Int64 │  Utf8   │    Float64    │  Float64  │
├───────┼─────────┼───────────────┼───────────┤
│     0 │ Mr. Hi  │           1.0 │       0.0 │
│     1 │ Mr. Hi  │          0.48 │       1.9 │
│     2 │ Mr. Hi  │          0.46 │       2.0 │
│    33 │ Officer │          0.31 │       3.0 │
│    11 │ Mr. Hi  │           0.2 │       1.0 │
└───────┴─────────┴───────────────┴───────────┘
```

Member 11 has one friend, the instructor, so the share is the probability itself. Members 1 and 2 also hear it through others. The president, member 33, is no friend of the instructor, and hears it late if at all. A seed has a share of 1 and a mean step of 0; a node that no run reached has a share of 0 and a NULL `mean_step`.

`cascade_size` takes the same parameters and returns one row on the size of the cascade, the seeds included: its mean, standard deviation, minimum and maximum over the runs. They are the same runs, so `mean_size` is the sum of `reached_share`.

```sql
SELECT round(mean_size, 1) AS mean_size, round(stddev_size, 1) AS stddev_size, min_size, max_size
FROM cascade_size(karate, seeds => 0, probability => 0.2, direction => 'both', runs => 10000, seed => 1);
```

```text
┌───────────┬─────────────┬──────────┬──────────┐
│ mean_size │ stddev_size │ min_size │ max_size │
│  Float64  │   Float64   │  Int64   │  Int64   │
├───────────┼─────────────┼──────────┼──────────┤
│       8.8 │         5.3 │        1 │       27 │
└───────────┴─────────────┴──────────┴──────────┘
```

The standard error of `mean_size` is `stddev_size / sqrt(runs)`: four times the runs halve it. `stddev_size` is NULL for a single run.

For a probability per edge, pass `weight`, an expression over the edge table, in place of `probability`: `weight => trust`, or `weight => 1 - power(0.9, messages)` for a chance of 0.1 at each message. A value outside 0 to 1 is an error, not clamped, and so is giving both. A chance along each edge of 1 / the number of edges into its destination, the weighted cascade model, needs the degree as a column of the edge table's view.

### sir: the epidemic curve

`sir` simulates an epidemic in discrete time. Each node is susceptible, infected or recovered. The seeds are infected at step 0. In each step:

1. every node that was infected when the step began tries each of its edges to a susceptible node, and infects it with probability `beta`;
2. each of those same nodes then recovers with probability `gamma`, for good.

A node infected in a step waits until the next to infect others or recover. An infection therefore lasts `1 / gamma` steps on average, and always takes at least one. The rows are the number of nodes in each state after each step, from 0 to `steps`, averaged over the runs:

```sql
SELECT step, round(susceptible, 1) AS susceptible, round(infected, 1) AS infected,
       round(recovered, 1) AS recovered
FROM sir(karate, seeds => 0, beta => 0.2, gamma => 0.3, steps => 20, direction => 'both', seed => 1)
WHERE step % 4 = 0
ORDER BY step;
```

```text
┌───────┬─────────────┬──────────┬───────────┐
│ step  │ susceptible │ infected │ recovered │
│ Int64 │   Float64   │ Float64  │  Float64  │
├───────┼─────────────┼──────────┼───────────┤
│     0 │        33.0 │      1.0 │       0.0 │
│     4 │        19.3 │      9.0 │       5.7 │
│     8 │        11.4 │      6.6 │      16.0 │
│    12 │         9.5 │      2.6 │      21.9 │
│    16 │         9.2 │      0.8 │      24.0 │
│    20 │         9.2 │      0.2 │      24.6 │
└───────┴─────────────┴──────────┴───────────┘
```

`ORDER BY infected DESC LIMIT 1` gives the peak, and `recovered` in the last row the size of the epidemic, once `infected` is near 0. The curve is a mean: single runs peak higher, at different steps, and some die out at once. `gamma => 0` is the SI model, where no one recovers; `beta` and `gamma` of 1 are a breadth-first search. `steps` is at most a million.

### influence_maximization: where to start

Which members should hear a rumour first, for the most to hear it in the end? Not simply the best connected: two hubs with the same friends reach the same people. `influence_maximization` picks `k` nodes one at a time, each the one that adds the most to those before it:

```sql
SELECT rank, id, club, round(marginal_gain, 1) AS marginal_gain,
       round(expected_spread, 1) AS expected_spread
FROM influence_maximization(karate, k => 3, probability => 0.1, direction => 'both', seed => 1)
JOIN karate.nodes USING (id)
ORDER BY rank;
```

```text
┌───────┬───────┬─────────┬───────────────┬─────────────────┐
│ rank  │  id   │  club   │ marginal_gain │ expected_spread │
│ Int64 │ Int64 │  Utf8   │    Float64    │     Float64     │
├───────┼───────┼─────────┼───────────────┼─────────────────┤
│     1 │     0 │ Mr. Hi  │           3.7 │             3.7 │
│     2 │    33 │ Officer │           3.0 │             6.6 │
│     3 │    32 │ Officer │           1.6 │             8.3 │
└───────┴───────┴─────────┴───────────────┴─────────────────┘
```

`marginal_gain` is how many more nodes the cascade reaches on average with this seed added, and `expected_spread` how many it reaches in all. The gains only fall, so they show where more seeds stop paying. `probability`, `weight`, `direction`, `runs` and `seed` are `cascade`'s.

The method is greedy, by CELF (Leskovec et al. 2007), which gives at least 63% of the spread of the best possible `k` nodes and usually nearly all of it. Finding the best is out of reach for any but tiny graphs. The spread of every choice is measured on the same `runs` samples of the edges, those `cascade` draws for the same `seed`: so the comparison between two nodes has little noise, and `cascade_size` from the nodes chosen, with the same arguments, has exactly `expected_spread` as its `mean_size`. That number is a little high, as the nodes were chosen for doing well on those samples; for a fair estimate, run `cascade_size` with another seed. A tie goes to the first in the graph's node order. With `probability => 1` nothing is random: each pick is the node that reaches the most nodes the earlier ones do not.

### voterank: spreaders by election

`voterank` ranks spreaders without simulating anything, so it is fast on any graph. In each round every node votes for its neighbours, and the node with the most votes is elected. It then stops voting, and those who voted for it have less of a vote left, by 1 / the average degree, so the next one elected tends to be elsewhere:

```sql
SELECT * FROM voterank(karate, k => 4, direction => 'both') ORDER BY rank;
```

```text
┌───────┬───────┐
│ rank  │  id   │
│ Int64 │ Int64 │
├───────┼───────┤
│     1 │    33 │
│     2 │     0 │
│     3 │    32 │
│     4 │     2 │
└───────┴───────┘
```

It is `nx.voterank`, in the same order: a tie goes to the first in the graph's node order. `k => NULL` elects nodes until none gets a vote; any `k` can end early for that reason. In a directed graph with `'out'`, as NetworkX reads a `DiGraph`, the nodes that a node points at vote for it, so it finds nodes that point at many. Use `'in'` when being pointed at counts.

### What to expect at the edges

- **Direction:** with `'out'` something spreads from an edge's source to its destination, with `'in'` against it, with `'both'` either way.
- **A disconnected graph:** nothing leaves the seeds' component. `influence_maximization` puts seeds in other components when they add more. An isolated node is reached only as a seed, and is a seed that adds 1; `voterank` never elects one.
- **Parallel edges** are a chance each: two of probability `p` are one of `1 - (1 - p)²`. Remove repeats from the edge table if they mean nothing. For `voterank` they are one edge, as in an `nx.Graph`.
- **Self-loops** do nothing. For `voterank`, one is a vote for oneself, as in NetworkX.
- **Seeds:** a repeated seed counts once. Ids from a query that are not nodes are skipped, with a notice.
- **The same seed** gives the same result on any number of threads, and without one a fixed seed is used. Each run draws one number per edge, whatever else is in the call, so two calls with one `seed` meet the same luck: with other seeds, a higher probability, or nodes left out by `exclude` (vaccinated, say), the difference between them is the change's effect and not the draw's. That holds for `sir` too.

NetworkX has none of these but `voterank`. The models are those of NDlib (`IndependentCascadesModel`, `SIRModel`).

## Random graphs and null models

A generator is a table function that takes no graph: it returns the edges of a random one, as `(src, dst)` rows over nodes numbered from 0. Name the call as a view, with a `seed`, and define a graph over it, as over any other edges.

| Generator | The graph |
| --- | --- |
| `erdos_renyi(n, p)` or `erdos_renyi(n, m)` | Every pair of the `n` nodes is as likely to be joined: each with probability `p`, or exactly `m` of them. `directed => true` draws from the ordered pairs. |
| `barabasi_albert(n, m)` | A few hubs and many small nodes. It starts as a star, node 0 joined to nodes 1 to `m`; then each new node joins `m` different earlier ones, in proportion to their degree. `m * (n - m)` edges. |
| `watts_strogatz(n, k, p)` | A small world: a ring where each node is joined to its `k` nearest (`k - 1` if `k` is odd), then the far end of each edge is moved to a random node with probability `p`. `n * floor(k / 2)` edges. |
| `stochastic_block_model(sizes, p_in, p_out)` | Known communities: blocks of nodes of the given sizes, each pair joined with probability `p_in` inside a block and `p_out` between two. |
| `rmat(scale, edge_factor)` | Graph500's benchmark graph: `2^scale` nodes, `edge_factor * 2^scale` directed edges (16 per node by default) and very uneven degrees. |

All but `rmat` give simple graphs: no self-loops and no pair of nodes joined twice. `rmat` keeps the repeated edges and self-loops it draws, as Graph500 does. Except for `rmat` and `erdos_renyi(..., directed => true)` the graphs are undirected, with one row per edge, so run algorithms on them with `direction => 'both'`.

A node with no edge is in no row. To have it in the graph, list the nodes too. Two hundred people in two groups of 120 and 80, and whether Louvain finds the groups:

```sql
CREATE VIEW people AS SELECT value AS id FROM range(0, 200);
CREATE VIEW knows AS
  SELECT * FROM stochastic_block_model(sizes => [120, 80], p_in => 0.2, p_out => 0.01, seed => 1);
CREATE PROPERTY GRAPH town
  VERTEX TABLES (people KEY (id))
  EDGE TABLES (
    knows SOURCE KEY (src) REFERENCES people (id)
          DESTINATION KEY (dst) REFERENCES people (id)
  );
SELECT CASE WHEN id < 120 THEN 0 ELSE 1 END AS block, louvain, count(*) AS people
FROM louvain(town, seed => 1)
GROUP BY block, louvain ORDER BY block, louvain;
```

```text
┌───────┬─────────┬────────┐
│ block │ louvain │ people │
│ Int64 │ UInt32  │ Int64  │
├───────┼─────────┼────────┤
│     0 │       0 │    120 │
│     1 │       1 │     80 │
└───────┴─────────┴────────┘
```

Ids go block by block, in the order of `sizes`, so a node's block follows from its id: here the first 120 are block 0. With blocks of one size, it is `id / size`.

`seed` makes a graph you can have again: one seed gives the same rows in the same order, on any number of threads. The draws are Ursa's own, so NetworkX gives another graph of the same model for the same seed. Without a seed, one is drawn each time the statement is planned, and `EXPLAIN` shows it. So a view without a seed is one graph for as long as the session lasts, and another when its database file is next opened. In a session without a database file, `CREATE TABLE knows AS SELECT ...` works too, and saves making the rows again for each query that reads them; `COPY (SELECT ...) TO 'knows.parquet'` keeps them for good.

The parameters are literals, not queries. `erdos_renyi` with `p`, `rmat` and `stochastic_block_model` make their rows as they are read and hold none of them in memory. The others hold 4 to 8 bytes per edge, counted against the memory limit.

### rewire: is it more than the degrees?

Any network with hubs has some triangles by chance. To know whether yours has more than that, compare it with random graphs whose nodes have the same degrees. `rewire` returns the edges of one: it picks two edges `a - b` and `c - d` at random and makes them `a - d` and `c - b`, over and over, and refuses a swap that would make a self-loop or an edge that is there already. Every node keeps exactly its degree.

One random graph is one draw, so take several with `copies`, which numbers them in a first column `copy`, and measure them all with [`partition`](#one-run-per-month-partition). The novel's characters against five rewired casts:

```sql
CREATE VIEW lesmis_random AS
  SELECT * FROM rewire(lesmis, direction => 'both', copies => 5, seed => 1);
CREATE PROPERTY GRAPH lesmis_null
  EDGE TABLES (lesmis_random SOURCE KEY (src) DESTINATION KEY (dst));
SELECT 'the novel' AS cast, triangles, round(transitivity, 3) AS transitivity
FROM transitivity(lesmis)
UNION ALL
SELECT 'rewired ' || copy, triangles, round(transitivity, 3)
FROM transitivity(lesmis_null, partition => copy)
ORDER BY cast;
```

```text
┌───────────┬───────────┬──────────────┐
│   cast    │ triangles │ transitivity │
│   Utf8    │   Int64   │   Float64    │
├───────────┼───────────┼──────────────┤
│ rewired 1 │       203 │        0.217 │
│ rewired 2 │       195 │        0.208 │
│ rewired 3 │       188 │        0.201 │
│ rewired 4 │       200 │        0.214 │
│ rewired 5 │       225 │         0.24 │
│ the novel │       467 │        0.499 │
└───────────┴───────────┴──────────────┘
```

The degrees alone account for fewer than half of the triangles. The rest is that characters meet in scenes, whole groups at once.

`direction => 'both'` reads the graph as undirected, and each node keeps its number of neighbours. The default, `'out'`, keeps the edges directed, and each node keeps its out-degree and its in-degree. Either way `rewire` starts from the simple graph: parallel rows are one edge, and self-loops are left out. Weights and other edge columns are not carried over. The result can be in more pieces than the graph was, and a node with no edge has no row. `swaps` is how many swaps are tried, refused ones included; the default is 10 for each edge, as python-igraph's `Graph.rewire`. NetworkX's `double_edge_swap` counts only the swaps made. The swaps of one graph run one after another on one thread: ten million edges take under a minute.

Copy `i` is the graph that `seed + i - 1` gives on its own: the third above is `rewire(lesmis, direction => 'both', seed => 3)`. So two calls with near seeds share copies; for new ones, start past the last seed used. The copies are made at the same time, one on each thread, and are the same on any number of threads. Without `copies` there is one graph and no `copy` column.

In a directed graph, many edges often have one the other way: people answer their mail. Swaps break most of these pairs up, so a rewired copy has fewer of them, and with them goes much of what a [triad census](#dyads-and-triads) counts. `keep_reciprocal => true` leaves every such pair exactly where it is, swaps only the other edges, and refuses a swap that would make a new pair. Each node then keeps its out-degree, its in-degree and its number of reciprocated pairs, and the graph its reciprocity. `swaps` then counts attempts on the other edges, 10 for each of them by default. As the pairs do not move, neither do the triangles made only of them. It needs `direction => 'out'`.

To ask whether those triangles are more than chance too, use `shuffle_reciprocal => true`. It treats a pair as one thing: pairs are swapped with pairs, `a <-> b` and `c <-> d` becoming `a <-> d` and `c <-> b`, and the other edges with each other. Each node keeps its number of reciprocated pairs, its other out-edges and its other in-edges, but not whom they join. This is the usual null model for counting directed patterns of three nodes:

```sql
CREATE VIEW chance AS
  SELECT * FROM rewire(social, shuffle_reciprocal => true, copies => 100, seed => 1);
```

`triad_census` takes no `partition`, so give each copy a view and a graph of its own, `SELECT src, dst FROM chance WHERE copy = 1` and so on.

An attempt is refused if it would join two nodes that are joined already, either way. `swaps` counts attempts, refused ones included, and the default is 10 for each edge with none the other way and 10 for each pair, a pair counting once. Each attempt picks one of these at random, so the attempts divide between edges and pairs as their numbers do. Of those on the edges, one in four turns part of the graph round in place of a swap: a cycle `a -> b -> c -> a`, or the middle of a path, so that `a -> b -> c -> d` becomes `a -> c -> b -> d`. Swaps cannot do either where these are the only edges. This option also needs `direction => 'out'`, and it is an error together with `keep_reciprocal`.

| | Each node keeps | Reciprocated pairs |
|---|---|---|
| default | out-degree, in-degree | broken up and made as swaps fall |
| `keep_reciprocal => true` | out-degree, in-degree, number of pairs | stay where they are |
| `shuffle_reciprocal => true` | out-degree, in-degree, number of pairs | are swapped with each other |

In every mode a refused attempt counts and leaves the graph as it is. That is what makes all the graphs the attempts can lead to equally likely in the long run; a chain that counted only the swaps made would favour graphs with more swaps open to them. After a finite number of attempts this holds approximately, as it does for igraph's and NetworkX's swaps, and nothing checks that the default was enough: if in doubt, see whether your statistic changes with twice the `swaps`.

The swaps do not always lead to every graph with the same degrees. In the default mode and with `keep_reciprocal`, a lone cycle is out of reach. Three nodes in a cycle, `a -> b -> c -> a`, with no other edge among them, can only be turned round by moving three edges at once, and no series of swaps does that where these are the only edges. So a graph that is one such cycle always comes back as it was. In a graph with many other edges this matters little. `shuffle_reciprocal => true` does turn cycles round, also in a graph with no reciprocated pair. What it can still miss are some graphs in a small, tightly knit group with no edges elsewhere. With up to four links, a pair being one link, every graph with the same three numbers per node is reached; from five on, some starts lead only to a part of them, and more do the closer the group is to having everyone joined to everyone.

### Is it a small world?

A small world is as clustered as a lattice and has the short paths of a random graph. Humphries and Gurney's sigma puts the two in one number, as `nx.sigma` does: the graph's transitivity over that of its random graphs, divided by the same ratio of the average path lengths. Well above 1 is a small world. With the graph and its rewired copies from above:

```sql
SELECT round(c.real / c.random, 2) AS clustering_ratio,
       round(l.real / l.random, 2) AS path_ratio,
       round((c.real / c.random) / (l.real / l.random), 2) AS sigma
FROM (SELECT (SELECT transitivity FROM transitivity(lesmis)) AS real,
             avg(transitivity) AS random
      FROM transitivity(lesmis_null, partition => copy)) c,
     (SELECT (SELECT avg_path_length FROM avg_path_length(lesmis, direction => 'both')) AS real,
             avg(avg_path_length) AS random
      FROM avg_path_length(lesmis_null, direction => 'both', partition => copy)) l;
```

```text
┌──────────────────┬────────────┬─────────┐
│ clustering_ratio │ path_ratio │  sigma  │
│     Float64      │  Float64   │ Float64 │
├──────────────────┼────────────┼─────────┤
│             2.31 │       1.04 │    2.21 │
└──────────────────┴────────────┴─────────┘
```

`avg_path_length` averages over the pairs that can reach each other, so a rewired copy in several pieces still has one, where `nx.sigma` keeps its random graphs connected. It searches from every node; on a large graph, `sample => 0.01` estimates it. Sigma grows with the size of the graph, so compare it only between graphs of about one size.
