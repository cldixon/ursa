## The standard graphs: email-Eu-core (1,005 nodes, 24,929 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 1.4
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.0060 (0.0110) | 0.000952 | 0.000668 (0.0462) | 0.0029 (0.0120) | 0.0168 (0.0443) |
| wcc | 4 | 0.0030 (0.0070) | 0.000061 | 0.000171 (0.0144) | 0.000445 (0.0091) | 0.0022 (0.0274) |
| scc | 4 | 0.0030 (0.0080) | unsupported | 0.000110 (0.0155) | 0.000499 (0.0089) | 0.0036 (0.0292) |
| triangle_count | 4 | 0.0050 (0.0090) | 0.0010 | 0.0066 (0.0262) | unsupported | 0.0392 (0.115) |
| louvain | 4 | 0.0060 (0.0110) | unsupported | 0.0013 (0.0605) | 0.0097 (0.0209) | 0.143 (0.218) |
| bfs | 4 | 0.0030 (0.0080) | 0.000034 | 0.000196 (0.0133) | 0.000221 (0.0095) | 0.0011 (0.0266) |
| betweenness | 4 | 0.0390 (0.0430) | unsupported | 0.119 (0.155) | 0.114 (0.122) | 3.513 (3.498) |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (email-Eu-core)

- Graph: 1,005 nodes, 24,929 stored edges (directed)
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 3.27e-08 (4.4e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.60e-18 (3.5e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.98e-08 (4.0e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 3.47e-18 (4.6e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 20 components, same partition | pass: 20 components, same partition | pass: 20 components, same partition | pass: 20 components, same partition |
| scc | unsupported | pass: 203 components, same partition | pass: 203 components, same partition | pass: 203 components, same partition |
| triangle_count | pass: exact, 105,461 | pass: exact, 105,461 | unsupported | pass: exact, 105,461 |
| louvain | unsupported | pass: modularity 0.3975 vs ursa-sql 0.4131; 25 communities | pass: modularity 0.4159 vs ursa-sql 0.4131; 27 communities | pass: modularity 0.4137 vs ursa-sql 0.4131; 27 communities |
| bfs | pass: exact, 965 rows | pass: exact, 965 rows | pass: exact, 965 rows | pass: exact, 965 rows |
| betweenness | unsupported | pass: max rel diff 2.3e-15, 1,005 rows | pass: max rel diff 2.5e-15, 1,005 rows | pass: max rel diff 2.5e-15, 1,005 rows |

- Left out: the graph has no weights.
