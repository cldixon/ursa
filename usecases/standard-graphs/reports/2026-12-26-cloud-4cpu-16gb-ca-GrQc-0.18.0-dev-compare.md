## The standard graphs: ca-GrQc (5,242 nodes, 28,968 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.5
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown
- Limits per run: 600 s, 13 GB

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.0130 (0.0230) | 0.0017 | 0.0035 (0.0212) | 0.0045 (0.0169) | 0.0608 (0.0890) |
| wcc | 4 | 0.0050 (0.0100) | 0.000272 | 0.000619 (0.0174) | 0.000766 (0.0132) | 0.0090 (0.0542) |
| scc | 4 | 0.0040 (0.0100) | unsupported | 0.000511 (0.0188) | 0.0019 (0.0142) | 0.0107 (0.0503) |
| triangle_count | 4 | 0.0050 (0.0100) | 0.000152 | 0.0065 (0.0319) | unsupported | 0.0263 (0.151) |
| louvain | 4 | 0.0090 (0.0140) | unsupported | 0.0040 (0.0393) | 0.0143 (0.0292) | 0.330 (0.433) |
| bfs | 4 | 0.0030 (0.0090) | 0.000148 | 0.000719 (0.0162) | 0.000916 (0.0119) | 0.0036 (0.0468) |
| betweenness | 4 | 0.367 (0.374) | unsupported | 0.960 (0.998) | 1.139 (1.137) | 63.9 (63.9) |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (ca-GrQc)

- Graph: 5,242 nodes, 28,968 stored edges (undirected, each edge both ways)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 2.93e-08 (2.0e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 3.25e-19 (2.3e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.47e-08 (1.0e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 7.59e-19 (5.3e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 355 components, same partition | pass: 355 components, same partition | pass: 355 components, same partition | pass: 355 components, same partition |
| scc | unsupported | pass: 355 components, same partition | pass: 355 components, same partition | pass: 355 components, same partition |
| triangle_count | pass: exact, 48,260 | pass: exact, 48,260 | unsupported | pass: exact, 48,260 |
| louvain | unsupported | pass: modularity 0.8619 vs ursa-sql 0.8615; 392 communities | pass: modularity 0.8617 vs ursa-sql 0.8615; 391 communities | pass: modularity 0.8625 vs ursa-sql 0.8615; 392 communities |
| bfs | pass: exact, 4,158 rows | pass: exact, 4,158 rows | pass: exact, 4,158 rows | pass: exact, 4,158 rows |
| betweenness | unsupported | pass: max rel diff 5.7e-14, 5,242 rows | pass: max rel diff 4.4e-14, 5,242 rows | pass: max rel diff 4.4e-14, 5,242 rows |

- Left out: the graph has no weights.
