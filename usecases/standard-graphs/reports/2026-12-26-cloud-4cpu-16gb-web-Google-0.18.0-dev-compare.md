## The standard graphs: web-Google (875,713 nodes, 5,105,039 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.1
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0
- Runs of each cell: 3, each a new process; the middle one is shown

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.779 (1.147) | 0.201 | 1.737 (5.383) | 1.215 (4.092) |
| wcc | 4 | 0.0940 (0.251) | 0.0207 | 0.290 (3.433) | 0.492 (3.212) |
| scc | 4 | 0.296 (0.448) | unsupported | 0.306 (3.426) | 0.835 (3.487) |
| triangle_count | 4 | 0.248 (0.401) | 0.325 | 0.753 (7.161) | unsupported |
| louvain | 4 | 1.216 (1.330) | unsupported | 1.715 (7.607) | 28.8 (33.2) |
| bfs | 4 | 0.142 (0.310) | 0.0228 | 0.232 (3.317) | 0.279 (2.863) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (web-Google)

- Graph: 875,713 nodes, 5,105,039 stored edges (directed)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 4.06e-08 (4.4e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.98e-17 (2.1e-14 of the top score); top-10 overlap 10/10 | pass: max abs diff 7.45e-09 (8.1e-06 of the top score); top-10 overlap 10/10 |
| wcc | pass: 2746 components, same partition | pass: 2746 components, same partition | pass: 2746 components, same partition |
| scc | unsupported | pass: 371764 components, same partition | pass: 371764 components, same partition |
| triangle_count | pass: exact, 13,391,903 | pass: exact, 13,391,903 | unsupported |
| louvain | unsupported | pass: modularity 0.9777 vs ursa-sql 0.9776; 3150 communities | pass: modularity 0.9777 vs ursa-sql 0.9776; 3151 communities |
| bfs | pass: exact, 600,493 rows | pass: exact, 600,493 rows | pass: exact, 600,493 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
