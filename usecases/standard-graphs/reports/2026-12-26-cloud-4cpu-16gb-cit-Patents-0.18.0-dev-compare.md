## The standard graphs: cit-Patents (3,774,768 nodes, 16,518,947 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.0
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown
- Limits per run: 600 s, 13 GB

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 1.016 (1.669) | 0.218 | 1.835 (12.9) | 3.144 (11.6) | 31.3 (124.1) |
| wcc | 4 | 0.331 (0.906) | 0.142 | 1.600 (13.1) | 2.303 (11.3) | 23.2 (105.7) |
| scc | 4 | 0.656 (1.222) | unsupported | 0.693 (12.2) | 2.825 (11.8) | 14.9 (98.5) |
| triangle_count | 4 | 1.573 (2.150) | 0.721 | 2.836 (33.4) | unsupported | 70.2 (269.9) |
| louvain | 4 | 13.4 (13.7) | unsupported | 29.1 (60.1) | 535.9 (552.6) | memory |
| bfs | 4 | 0.0900 (0.833) | 0.0134 | 0.305 (12.6) | 0.773 (10.6) | 0.625 (90.8) |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (cit-Patents)

- Graph: 3,774,768 nodes, 16,518,947 stored edges (directed)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 2.54e-09 (2.9e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.32e-17 (9.5e-13 of the top score); top-10 overlap 10/10 | pass: max abs diff 4.19e-10 (4.8e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 9.76e-17 (1.1e-12 of the top score); top-10 overlap 10/10 |
| wcc | pass: 3627 components, same partition | pass: 3627 components, same partition | pass: 3627 components, same partition | pass: 3627 components, same partition |
| scc | unsupported | pass: 3774768 components, same partition | pass: 3774768 components, same partition | pass: 3774768 components, same partition |
| triangle_count | pass: exact, 7,515,023 | pass: exact, 7,515,023 | unsupported | pass: exact, 7,515,023 |
| louvain | unsupported | pass: modularity 0.8119 vs ursa-sql 0.8105; 3689 communities | pass: modularity 0.8119 vs ursa-sql 0.8105; 3690 communities | memory |
| bfs | pass: exact, 298,159 rows | pass: exact, 298,159 rows | pass: exact, 298,159 rows | pass: exact, 298,159 rows |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
