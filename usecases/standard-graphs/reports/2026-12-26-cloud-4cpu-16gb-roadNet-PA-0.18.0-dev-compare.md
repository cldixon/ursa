## The standard graphs: roadNet-PA (1,088,092 nodes, 3,083,796 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.9
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0
- Runs of each cell: 3, each a new process; the middle one is shown

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.245 (0.430) | 0.0780 | 0.621 (1.851) | 0.774 (1.694) |
| wcc | 4 | 0.0720 (0.179) | 0.0102 | 0.151 (1.396) | 0.216 (1.111) |
| scc | 4 | 0.751 (0.872) | unsupported | 0.159 (1.386) | 0.414 (1.369) |
| triangle_count | 4 | 0.0870 (0.218) | 0.0085 | 0.116 (2.109) | unsupported |
| louvain | 4 | 1.102 (1.225) | unsupported | 1.363 (3.192) | 16.7 (18.4) |
| bfs | 4 | 0.172 (0.320) | 0.0165 | 0.195 (1.467) | 0.226 (1.196) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (roadNet-PA)

- Graph: 1,088,092 nodes, 3,083,796 stored edges (undirected, each edge both ways)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 1.12e-10 (4.0e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.47e-22 (3.0e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.20e-10 (4.3e-05 of the top score); top-10 overlap 10/10 |
| wcc | pass: 206 components, same partition | pass: 206 components, same partition | pass: 206 components, same partition |
| scc | unsupported | pass: 206 components, same partition | pass: 206 components, same partition |
| triangle_count | pass: exact, 67,150 | pass: exact, 67,150 | unsupported |
| louvain | unsupported | pass: modularity 0.9893 vs ursa-sql 0.9893; 492 communities | pass: modularity 0.9893 vs ursa-sql 0.9893; 490 communities |
| bfs | pass: exact, 1,087,562 rows | pass: exact, 1,087,562 rows | pass: exact, 1,087,562 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
