## The standard graphs: cit-Patents (3,774,768 nodes, 16,518,947 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.4
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0
- Runs of each cell: 3, each a new process; the middle one is shown

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 1.068 (1.778) | 0.239 | 2.540 (12.9) | 3.161 (11.5) |
| wcc | 4 | 0.369 (0.914) | 0.190 | 1.540 (12.7) | 2.142 (10.8) |
| scc | 4 | 0.708 (1.211) | unsupported | 0.668 (12.0) | 2.798 (11.3) |
| triangle_count | 4 | 1.627 (2.342) | 0.758 | 3.631 (40.3) | unsupported |
| louvain | 4 | 10.3 (12.7) | unsupported | 21.9 (53.4) | 419.7 (435.6) |
| bfs | 4 | 0.0770 (0.677) | 0.0101 | 0.276 (11.0) | 0.727 (9.350) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (cit-Patents)

- Graph: 3,774,768 nodes, 16,518,947 stored edges (directed)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 2.18e-09 (2.5e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.32e-17 (9.5e-13 of the top score); top-10 overlap 10/10 | pass: max abs diff 4.19e-10 (4.8e-06 of the top score); top-10 overlap 10/10 |
| wcc | pass: 3627 components, same partition | pass: 3627 components, same partition | pass: 3627 components, same partition |
| scc | unsupported | pass: 3774768 components, same partition | pass: 3774768 components, same partition |
| triangle_count | pass: exact, 7,515,023 | pass: exact, 7,515,023 | unsupported |
| louvain | unsupported | pass: modularity 0.8121 vs ursa-sql 0.8105; 3703 communities | pass: modularity 0.8119 vs ursa-sql 0.8105; 3690 communities |
| bfs | pass: exact, 298,159 rows | pass: exact, 298,159 rows | pass: exact, 298,159 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
