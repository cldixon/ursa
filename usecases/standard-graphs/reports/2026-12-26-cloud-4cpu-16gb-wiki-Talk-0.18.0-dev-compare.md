## The standard graphs: wiki-Talk (2,394,385 nodes, 5,021,410 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.1
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown
- Limits per run: 600 s, 13 GB

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.944 (1.264) | 0.0685 | 1.746 (4.588) | 0.660 (2.365) | 11.3 (41.0) |
| wcc | 4 | 0.161 (0.423) | 0.0128 | 0.400 (3.104) | 0.627 (2.345) | 4.441 (32.0) |
| scc | 4 | 0.254 (0.477) | unsupported | 0.443 (2.983) | 1.228 (2.891) | 12.6 (40.3) |
| triangle_count | 4 | 0.349 (0.594) | 0.253 | 1.468 (8.630) | unsupported | 27.7 (110.7) |
| louvain | 4 | 2.452 (2.684) | unsupported | 2.511 (10.7) | 106.1 (110.0) | 348.2 (426.4) |
| bfs | 4 | 0.330 (0.624) | 0.0123 | 0.380 (3.070) | 0.507 (2.275) | 2.951 (31.3) |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (wiki-Talk)

- Graph: 2,394,385 nodes, 5,021,410 stored edges (directed)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 2.64e-07 (1.0e-03 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.32e-16 (3.3e-12 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.31e-08 (9.0e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 6.99e-16 (2.7e-12 of the top score); top-10 overlap 10/10 |
| wcc | pass: 2555 components, same partition | pass: 2555 components, same partition | pass: 2555 components, same partition | pass: 2555 components, same partition |
| scc | unsupported | pass: 2281879 components, same partition | pass: 2281879 components, same partition | pass: 2281879 components, same partition |
| triangle_count | pass: exact, 9,203,519 | pass: exact, 9,203,519 | unsupported | pass: exact, 9,203,519 |
| louvain | unsupported | pass: modularity 0.5823 vs ursa-sql 0.5806; 2777 communities | pass: modularity 0.5815 vs ursa-sql 0.5806; 2768 communities | pass: modularity 0.5780 vs ursa-sql 0.5806; 2724 communities |
| bfs | pass: exact, 2,354,316 rows | pass: exact, 2,354,316 rows | pass: exact, 2,354,316 rows | pass: exact, 2,354,316 rows |

- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
