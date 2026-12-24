## The standard graphs: do the answers agree? (karate)

- Graph: 34 nodes, 156 stored edges (undirected, each edge both ways)
- Versions: ursa 0.17.0-dev (e00425e16), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 2.93e-07 (2.9e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 0.00e+00 (0.0e+00 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.46e-07 (2.4e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.78e-17 (2.8e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| scc | unsupported | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| triangle_count | pass: exact, 45 | pass: exact, 45 | unsupported | pass: exact, 45 |
| louvain | unsupported | pass: modularity 0.4188 vs ursa-sql 0.4198; 4 communities | pass: modularity 0.4188 vs ursa-sql 0.4198; 4 communities | pass: modularity 0.4188 vs ursa-sql 0.4198; 4 communities |
| bfs | pass: exact, 34 rows | pass: exact, 34 rows | pass: exact, 34 rows | pass: exact, 34 rows |
| betweenness | unsupported | pass: max rel diff 1.9e-16, 34 rows | pass: max rel diff 0.0e+00, 34 rows | pass: max rel diff 0.0e+00, 34 rows |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (lesmis)

- Graph: 77 nodes, 508 stored edges (undirected, each edge both ways)
- Versions: ursa 0.17.0-dev (e00425e16), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 1.01e-07 (1.3e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 0.00e+00 (0.0e+00 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.54e-07 (2.0e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.39e-17 (1.8e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| scc | unsupported | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| triangle_count | pass: exact, 467 | pass: exact, 467 | unsupported | pass: exact, 467 |
| louvain | unsupported | pass: modularity 0.5583 vs ursa-sql 0.5555; 6 communities | pass: modularity 0.5583 vs ursa-sql 0.5555; 6 communities | pass: modularity 0.5578 vs ursa-sql 0.5555; 6 communities |
| bfs | pass: exact, 77 rows | pass: exact, 77 rows | pass: exact, 77 rows | pass: exact, 77 rows |
| betweenness | unsupported | pass: max rel diff 3.6e-16, 77 rows | pass: max rel diff 3.1e-16, 77 rows | pass: max rel diff 3.1e-16, 77 rows |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (florentine)

- Graph: 15 nodes, 40 stored edges (undirected, each edge both ways)
- Versions: ursa 0.17.0-dev (e00425e16), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 9.96e-08 (6.8e-07 of the top score); top-10 overlap 10/10 | pass: max abs diff 0.00e+00 (0.0e+00 of the top score); top-10 overlap 10/10 | pass: max abs diff 7.79e-08 (5.3e-07 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.78e-17 (1.9e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| scc | unsupported | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| triangle_count | pass: exact, 3 | pass: exact, 3 | unsupported | pass: exact, 3 |
| louvain | unsupported | pass: modularity 0.3975 vs ursa-sql 0.3987; 4 communities | pass: modularity 0.3987 vs ursa-sql 0.3987; 3 communities | pass: modularity 0.3975 vs ursa-sql 0.3987; 4 communities |
| bfs | pass: exact, 15 rows | pass: exact, 15 rows | pass: exact, 15 rows | pass: exact, 15 rows |
| betweenness | unsupported | pass: max rel diff 1.7e-16, 15 rows | pass: max rel diff 0.0e+00, 15 rows | pass: max rel diff 0.0e+00, 15 rows |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (kite)

- Graph: 10 nodes, 36 stored edges (undirected, each edge both ways)
- Versions: ursa 0.17.0-dev (e00425e16), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 1.87e-07 (1.3e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 0.00e+00 (0.0e+00 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.08e-07 (7.3e-07 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.78e-17 (1.9e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| scc | unsupported | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| triangle_count | pass: exact, 11 | pass: exact, 11 | unsupported | pass: exact, 11 |
| louvain | unsupported | pass: modularity 0.2222 vs ursa-sql 0.2222; 3 communities | pass: modularity 0.2222 vs ursa-sql 0.2222; 3 communities | pass: modularity 0.2222 vs ursa-sql 0.2222; 3 communities |
| bfs | pass: exact, 10 rows | pass: exact, 10 rows | pass: exact, 10 rows | pass: exact, 10 rows |
| betweenness | unsupported | pass: max rel diff 0.0e+00, 10 rows | pass: max rel diff 0.0e+00, 10 rows | pass: max rel diff 0.0e+00, 10 rows |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (example-directed)

- Graph: 10 nodes, 17 stored edges (directed)
- Versions: ursa 0.17.0-dev (e00425e16), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 2.78e-07 (1.6e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 5.55e-17 (3.3e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.09e-07 (6.4e-07 of the top score); top-10 overlap 10/10 | pass: max abs diff 5.55e-17 (3.3e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| scc | unsupported | pass: 7 components, same partition | pass: 7 components, same partition | pass: 7 components, same partition |
| triangle_count | pass: exact, 5 | pass: exact, 5 | unsupported | pass: exact, 5 |
| louvain | unsupported | pass: modularity 0.2644 vs ursa-sql 0.2644; 3 communities | pass: modularity 0.2644 vs ursa-sql 0.2644; 3 communities | pass: modularity 0.2644 vs ursa-sql 0.2644; 3 communities |
| bfs | pass: exact, 6 rows | pass: exact, 6 rows | pass: exact, 6 rows | pass: exact, 6 rows |
| sssp | unsupported | pass: max rel diff 0.0e+00, 6 rows | pass: max rel diff 0.0e+00, 6 rows | pass: max rel diff 0.0e+00, 6 rows |
| betweenness | unsupported | pass: max rel diff 0.0e+00, 10 rows | pass: max rel diff 0.0e+00, 10 rows | pass: max rel diff 0.0e+00, 10 rows |

## The standard graphs: do the answers agree? (example-undirected)

- Graph: 9 nodes, 24 stored edges (undirected, each edge both ways)
- Versions: ursa 0.17.0-dev (e00425e16), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 3.63e-07 (1.8e-06 of the top score); top-10 overlap 9/10 | pass: max abs diff 0.00e+00 (0.0e+00 of the top score); top-10 overlap 9/10 | pass: max abs diff 2.71e-07 (1.3e-06 of the top score); top-10 overlap 9/10 | pass: max abs diff 6.94e-18 (3.4e-17 of the top score); top-10 overlap 9/10 |
| wcc | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| scc | unsupported | pass: 1 components, same partition | pass: 1 components, same partition | pass: 1 components, same partition |
| triangle_count | pass: exact, 4 | pass: exact, 4 | unsupported | pass: exact, 4 |
| louvain | unsupported | pass: modularity 0.3194 vs ursa-sql 0.3194; 3 communities | pass: modularity 0.3194 vs ursa-sql 0.3194; 3 communities | pass: modularity 0.3194 vs ursa-sql 0.3194; 3 communities |
| bfs | pass: exact, 9 rows | pass: exact, 9 rows | pass: exact, 9 rows | pass: exact, 9 rows |
| sssp | unsupported | pass: max rel diff 0.0e+00, 9 rows | pass: max rel diff 0.0e+00, 9 rows | pass: max rel diff 0.0e+00, 9 rows |
| betweenness | unsupported | pass: max rel diff 0.0e+00, 9 rows | pass: max rel diff 0.0e+00, 9 rows | pass: max rel diff 0.0e+00, 9 rows |
