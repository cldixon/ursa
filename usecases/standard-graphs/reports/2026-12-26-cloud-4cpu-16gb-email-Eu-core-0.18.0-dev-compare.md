## The standard graphs: email-Eu-core (1,005 nodes, 24,929 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 0.2
- Versions: ursa 0.18.0-dev (51ee8e405-dirty), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7
- Runs of each cell: 3, each a new process; the middle one is shown
- Limits per run: 600 s, 13 GB

Seconds: with the graph loaded (a second run in the process), then from Parquet files to the answer in brackets. GAP has no second figure: it reads files of its own. See `usecases/_engines/README.md` for what each clock covers.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.0060 (0.0130) | 0.000793 | 0.000773 (0.0174) | 0.0031 (0.0131) | 0.0175 (0.0487) |
| wcc | 4 | 0.0040 (0.0100) | 0.000093 | 0.000195 (0.0129) | 0.000432 (0.0097) | 0.0023 (0.0323) |
| scc | 4 | 0.0030 (0.0080) | unsupported | 0.000111 (0.0130) | 0.000443 (0.0097) | 0.0037 (0.0306) |
| triangle_count | 4 | 0.0060 (0.0110) | 0.0011 | 0.0025 (0.0164) | unsupported | 0.0400 (0.120) |
| louvain | 4 | 0.0080 (0.0140) | unsupported | 0.0015 (0.0159) | 0.0100 (0.0219) | 0.157 (0.246) |
| bfs | 4 | 0.0030 (0.0090) | 0.000031 | 0.000196 (0.0149) | 0.000263 (0.0103) | 0.0013 (0.0293) |
| betweenness | 4 | 0.0560 (0.0630) | unsupported | 0.191 (0.200) | 0.120 (0.133) | 3.765 (3.739) |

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
| louvain | unsupported | pass: modularity 0.4133 vs ursa-sql 0.4131; 25 communities | pass: modularity 0.4159 vs ursa-sql 0.4131; 27 communities | pass: modularity 0.4137 vs ursa-sql 0.4131; 27 communities |
| bfs | pass: exact, 965 rows | pass: exact, 965 rows | pass: exact, 965 rows | pass: exact, 965 rows |
| betweenness | unsupported | pass: max rel diff 2.2e-15, 1,005 rows | pass: max rel diff 2.5e-15, 1,005 rows | pass: max rel diff 2.5e-15, 1,005 rows |

- Left out: the graph has no weights.
