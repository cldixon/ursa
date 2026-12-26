## The standard graphs: ca-GrQc (5,242 nodes, 28,968 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.8
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.0150 (0.0220) | 0.0017 | 0.0028 (0.0189) | 0.0043 (0.0164) | 0.0581 (0.0758) |
| wcc | 4 | 0.0040 (0.0100) | 0.000236 | 0.000566 (0.0175) | 0.000753 (0.0120) | 0.0084 (0.0492) |
| scc | 4 | 0.0040 (0.0090) | unsupported | 0.000487 (0.0179) | 0.0019 (0.0132) | 0.0113 (0.0543) |
| triangle_count | 4 | 0.0050 (0.0110) | 0.000149 | 0.0015 (0.0205) | unsupported | 0.0268 (0.151) |
| louvain | 4 | 0.0100 (0.0170) | unsupported | 0.0040 (0.0180) | 0.0148 (0.0310) | 0.348 (0.473) |
| bfs | 4 | 0.0040 (0.0090) | 0.000178 | 0.000786 (0.0186) | 0.000941 (0.0128) | 0.0039 (0.0460) |
| betweenness | 4 | 0.381 (0.395) | unsupported | 0.984 (1.000) | 1.145 (1.159) | 62.3 (62.4) |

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
| louvain | unsupported | pass: modularity 0.8613 vs ursa-sql 0.8615; 392 communities | pass: modularity 0.8617 vs ursa-sql 0.8615; 391 communities | pass: modularity 0.8625 vs ursa-sql 0.8615; 392 communities |
| bfs | pass: exact, 4,158 rows | pass: exact, 4,158 rows | pass: exact, 4,158 rows | pass: exact, 4,158 rows |
| betweenness | unsupported | pass: max rel diff 5.6e-14, 5,242 rows | pass: max rel diff 4.4e-14, 5,242 rows | pass: max rel diff 4.4e-14, 5,242 rows |

- Left out: the graph has no weights.
