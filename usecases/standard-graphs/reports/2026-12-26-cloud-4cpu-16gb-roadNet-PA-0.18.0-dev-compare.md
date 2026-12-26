## The standard graphs: roadNet-PA (1,088,092 nodes, 3,083,796 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.0
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown
- Limits per run: 600 s, 13 GB

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.259 (0.425) | 0.0779 | 0.653 (1.886) | 0.772 (1.686) | 4.284 (13.2) |
| wcc | 4 | 0.0710 (0.170) | 0.0102 | 0.146 (1.360) | 0.208 (1.089) | 1.808 (10.4) |
| scc | 4 | 0.713 (0.809) | unsupported | 0.148 (1.366) | 0.397 (1.293) | 1.819 (11.2) |
| triangle_count | 4 | 0.0750 (0.199) | 0.0076 | 0.111 (1.904) | unsupported | 4.339 (22.3) |
| louvain | 4 | 0.995 (1.117) | unsupported | 1.258 (3.094) | 16.0 (17.6) | 144.6 (164.1) |
| bfs | 4 | 0.155 (0.282) | 0.0149 | 0.180 (1.411) | 0.211 (1.110) | 1.311 (10.0) |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (roadNet-PA)

- Graph: 1,088,092 nodes, 3,083,796 stored edges (undirected, each edge both ways)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 1.12e-10 (4.0e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.47e-22 (3.0e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.20e-10 (4.3e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.27e-21 (4.6e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 206 components, same partition | pass: 206 components, same partition | pass: 206 components, same partition | pass: 206 components, same partition |
| scc | unsupported | pass: 206 components, same partition | pass: 206 components, same partition | pass: 206 components, same partition |
| triangle_count | pass: exact, 67,150 | pass: exact, 67,150 | unsupported | pass: exact, 67,150 |
| louvain | unsupported | pass: modularity 0.9894 vs ursa-sql 0.9893; 492 communities | pass: modularity 0.9893 vs ursa-sql 0.9893; 490 communities | pass: modularity 0.9894 vs ursa-sql 0.9893; 487 communities |
| bfs | pass: exact, 1,087,562 rows | pass: exact, 1,087,562 rows | pass: exact, 1,087,562 rows | pass: exact, 1,087,562 rows |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
