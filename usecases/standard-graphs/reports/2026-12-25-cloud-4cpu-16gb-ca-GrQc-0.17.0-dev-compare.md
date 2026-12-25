## The standard graphs: ca-GrQc (5,242 nodes, 28,968 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 7.1
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Seconds: the kernel alone, with the graph loaded, then files to answer in brackets. GAP has no second figure: it reads files of its own. The two clocks do not cover quite the same work in every engine: see `usecases/_engines/README.md`.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.0180 (0.0210) | 0.0019 | 0.0466 (0.0605) | 0.0086 (0.0174) | 0.0287 (0.104) |
| wcc | 4 | 0.0040 (0.0120) | 0.0446 | 0.0038 (0.0189) | 0.0020 (0.0129) | 0.0151 (0.0756) |
| scc | 4 | 0.0050 (0.0100) | unsupported | 0.000599 (0.0108) | 0.0027 (0.0116) | 0.0119 (0.0782) |
| triangle_count | 4 | 0.0050 (0.0100) | 0.000167 | 0.0121 (0.0249) | unsupported | 0.0217 (0.150) |
| louvain | 4 | 0.0090 (0.0160) | unsupported | 0.0558 (0.0643) | 0.0152 (0.0287) | 0.254 (0.378) |
| bfs | 4 | 0.0040 (0.0100) | 0.000273 | 0.0017 (0.0131) | 0.0023 (0.0109) | 0.0040 (0.0599) |
| betweenness | 4 | 0.389 (0.395) | unsupported | 1.068 (1.076) | 1.233 (1.244) | 69.8 (69.9) |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (ca-GrQc)

- Graph: 5,242 nodes, 28,968 stored edges (undirected, each edge both ways)
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 2.93e-08 (2.0e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 3.25e-19 (2.3e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.47e-08 (1.0e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 7.59e-19 (5.3e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 355 components, same partition | pass: 355 components, same partition | pass: 355 components, same partition | pass: 355 components, same partition |
| scc | unsupported | pass: 355 components, same partition | pass: 355 components, same partition | pass: 355 components, same partition |
| triangle_count | pass: exact, 48,260 | pass: exact, 48,260 | unsupported | pass: exact, 48,260 |
| louvain | unsupported | pass: modularity 0.8623 vs ursa-sql 0.8615; 393 communities | pass: modularity 0.8617 vs ursa-sql 0.8615; 391 communities | pass: modularity 0.8625 vs ursa-sql 0.8615; 392 communities |
| bfs | pass: exact, 4,158 rows | pass: exact, 4,158 rows | pass: exact, 4,158 rows | pass: exact, 4,158 rows |
| betweenness | unsupported | pass: max rel diff 4.6e-14, 5,242 rows | pass: max rel diff 4.4e-14, 5,242 rows | pass: max rel diff 4.4e-14, 5,242 rows |

- Left out: the graph has no weights.
