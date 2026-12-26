## The standard graphs: wiki-Talk (2,394,385 nodes, 5,021,410 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.2
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0
- Runs of each cell: 3, each a new process; the middle one is shown

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 1.047 (1.335) | 0.0698 | 1.835 (4.884) | 0.689 (2.545) |
| wcc | 4 | 0.179 (0.423) | 0.0135 | 0.390 (3.213) | 0.640 (2.363) |
| scc | 4 | 0.329 (0.550) | unsupported | 0.466 (3.357) | 1.295 (2.992) |
| triangle_count | 4 | 0.350 (0.571) | 0.239 | 1.497 (8.851) | unsupported |
| louvain | 4 | 2.784 (2.998) | unsupported | 3.117 (9.691) | 94.1 (98.2) |
| bfs | 4 | 0.386 (0.702) | 0.0165 | 0.382 (3.244) | 0.542 (2.358) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (wiki-Talk)

- Graph: 2,394,385 nodes, 5,021,410 stored edges (directed)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 2.67e-07 (1.0e-03 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.32e-16 (3.3e-12 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.31e-08 (9.0e-05 of the top score); top-10 overlap 10/10 |
| wcc | pass: 2555 components, same partition | pass: 2555 components, same partition | pass: 2555 components, same partition |
| scc | unsupported | pass: 2281879 components, same partition | pass: 2281879 components, same partition |
| triangle_count | pass: exact, 9,203,519 | pass: exact, 9,203,519 | unsupported |
| louvain | unsupported | pass: modularity 0.5824 vs ursa-sql 0.5806; 2781 communities | pass: modularity 0.5815 vs ursa-sql 0.5806; 2768 communities |
| bfs | pass: exact, 2,354,316 rows | pass: exact, 2,354,316 rows | pass: exact, 2,354,316 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
