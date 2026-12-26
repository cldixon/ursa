## The standard graphs: web-Google (875,713 nodes, 5,105,039 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.0
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown
- Limits per run: 600 s, 13 GB

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.579 (0.787) | 0.142 | 1.415 (4.383) | 1.680 (3.682) | 9.627 (28.8) |
| wcc | 4 | 0.0770 (0.218) | 0.0164 | 0.264 (3.270) | 0.459 (3.031) | 2.935 (21.8) |
| scc | 4 | 0.258 (0.405) | unsupported | 0.285 (3.288) | 0.810 (3.404) | 5.302 (22.5) |
| triangle_count | 4 | 0.234 (0.365) | 0.267 | 0.625 (7.051) | unsupported | 18.0 (64.2) |
| louvain | 4 | 1.303 (1.470) | unsupported | 1.953 (8.190) | 27.7 (33.6) | 329.5 (372.6) |
| bfs | 4 | 0.156 (0.350) | 0.0207 | 0.243 (3.470) | 0.301 (3.091) | 1.363 (21.7) |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (web-Google)

- Graph: 875,713 nodes, 5,105,039 stored edges (directed)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 2.61e-08 (2.8e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.98e-17 (2.1e-14 of the top score); top-10 overlap 10/10 | pass: max abs diff 7.45e-09 (8.1e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.98e-17 (2.1e-14 of the top score); top-10 overlap 10/10 |
| wcc | pass: 2746 components, same partition | pass: 2746 components, same partition | pass: 2746 components, same partition | pass: 2746 components, same partition |
| scc | unsupported | pass: 371764 components, same partition | pass: 371764 components, same partition | pass: 371764 components, same partition |
| triangle_count | pass: exact, 13,391,903 | pass: exact, 13,391,903 | unsupported | pass: exact, 13,391,903 |
| louvain | unsupported | pass: modularity 0.9777 vs ursa-sql 0.9776; 3140 communities | pass: modularity 0.9777 vs ursa-sql 0.9776; 3151 communities | pass: modularity 0.9777 vs ursa-sql 0.9776; 3159 communities |
| bfs | pass: exact, 600,493 rows | pass: exact, 600,493 rows | pass: exact, 600,493 rows | pass: exact, 600,493 rows |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
