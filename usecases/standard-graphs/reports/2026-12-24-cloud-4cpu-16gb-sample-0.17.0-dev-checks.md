## The standard graphs: do the answers agree? (sample)

- Graph: 1,200 nodes, 7,391 stored edges (directed)
- Versions: ursa 0.17.0-dev (e00425e16), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 6.30e-09 (2.9e-07 of the top score); top-10 overlap 10/10 | pass: max abs diff 3.47e-18 (1.6e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 5.38e-08 (2.5e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 5.20e-18 (2.4e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 61 components, same partition | pass: 61 components, same partition | pass: 61 components, same partition | pass: 61 components, same partition |
| scc | unsupported | pass: 143 components, same partition | pass: 143 components, same partition | pass: 143 components, same partition |
| triangle_count | pass: exact, 2,853 | pass: exact, 2,853 | unsupported | pass: exact, 2,853 |
| louvain | unsupported | pass: modularity 0.3559 vs ursa-sql 0.3281; 68 communities | pass: modularity 0.3574 vs ursa-sql 0.3281; 70 communities | pass: modularity 0.3489 vs ursa-sql 0.3281; 71 communities |
| bfs | pass: exact, 1,058 rows | pass: exact, 1,058 rows | pass: exact, 1,058 rows | pass: exact, 1,058 rows |
| sssp | pass: max rel diff 0.0e+00, 1,058 rows | pass: max rel diff 0.0e+00, 1,058 rows | pass: max rel diff 0.0e+00, 1,058 rows | pass: max rel diff 0.0e+00, 1,058 rows |
| betweenness | unsupported | pass: max rel diff 2.3e-14, 1,200 rows | pass: max rel diff 1.1e-14, 1,200 rows | pass: max rel diff 1.1e-14, 1,200 rows |

### Against Graphalytics reference outputs, by LDBC's rules

| Graph | Algorithm | Result | |
|---|---|---|---|
| example-directed | BFS | pass | exact match, 10 vertices |
| example-directed | CDLP | not covered | Ursa has no synchronous label propagation with the smallest label on a tie |
| example-directed | LCC | not covered | clustering_coefficient ignores direction; Graphalytics' LCC does not |
| example-directed | PR | pass | epsilon match, 10 vertices |
| example-directed | SSSP | pass | epsilon match, 10 vertices |
| example-directed | WCC | pass | equivalence match, 10 vertices |
| example-undirected | BFS | pass | exact match, 9 vertices |
| example-undirected | CDLP | not covered | Ursa has no synchronous label propagation with the smallest label on a tie |
| example-undirected | LCC | pass | epsilon match, 9 vertices |
| example-undirected | PR | pass | epsilon match, 9 vertices |
| example-undirected | SSSP | pass | epsilon match, 9 vertices |
| example-undirected | WCC | pass | equivalence match, 9 vertices |
| fixture | BFS | pass | exact match, 1,200 vertices |
| fixture | CDLP | not covered | Ursa has no synchronous label propagation with the smallest label on a tie |
| fixture | LCC | not covered | clustering_coefficient ignores direction; Graphalytics' LCC does not |
| fixture | PR | pass | epsilon match, 1,200 vertices |
| fixture | SSSP | pass | epsilon match, 1,200 vertices |
| fixture | WCC | pass | equivalence match, 1,200 vertices |
