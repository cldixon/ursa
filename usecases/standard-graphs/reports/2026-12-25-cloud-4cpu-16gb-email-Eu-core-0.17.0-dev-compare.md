## The standard graphs: email-Eu-core (1,005 nodes, 24,929 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 5.3
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Seconds: the kernel alone, with the graph loaded, then files to answer in brackets. GAP has no second figure: it reads files of its own. The two clocks do not cover quite the same work in every engine: see `usecases/_engines/README.md`.

| Algorithm | Threads | ursa | gap | networkit | igraph | networkx |
|---|---:|---:|---:|---:|---:|---:|
| pagerank | 4 | 0.0060 (0.0150) | 0.364 | 0.754 (0.781) | 0.727 (0.735) | 0.0426 (0.0980) |
| wcc | 4 | 0.0030 (0.0140) | 0.0886 | 0.000458 (0.0113) | 0.0014 (0.0101) | 0.0030 (0.0736) |
| scc | 4 | 0.0030 (0.0160) | unsupported | 0.000170 (0.0068) | 0.0052 (0.0249) | 0.0062 (0.0726) |
| triangle_count | 4 | 0.0100 (0.0310) | 0.0011 | 0.0227 (0.0426) | unsupported | 0.0438 (0.197) |
| louvain | 4 | 0.0120 (0.0280) | unsupported | 0.311 (0.330) | 0.0119 (0.0246) | 0.193 (0.309) |
| bfs | 4 | 0.0030 (0.0250) | 0.148 | 0.000797 (0.0125) | 0.0045 (0.0197) | 0.0066 (0.150) |
| betweenness | 4 | 0.129 (0.174) | unsupported | 0.357 (0.363) | 0.162 (0.172) | 4.193 (4.314) |

- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (email-Eu-core)

- Graph: 1,005 nodes, 24,929 stored edges (directed)
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0, networkx 3.7

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph | networkx |
|---|---|---|---|---|
| pagerank | pass: max abs diff 3.27e-08 (4.4e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.60e-18 (3.5e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.98e-08 (4.0e-06 of the top score); top-10 overlap 10/10 | pass: max abs diff 3.47e-18 (4.6e-16 of the top score); top-10 overlap 10/10 |
| wcc | pass: 20 components, same partition | pass: 20 components, same partition | pass: 20 components, same partition | pass: 20 components, same partition |
| scc | unsupported | pass: 203 components, same partition | pass: 203 components, same partition | pass: 203 components, same partition |
| triangle_count | pass: exact, 105,461 | pass: exact, 105,461 | unsupported | pass: exact, 105,461 |
| louvain | unsupported | pass: modularity 0.3990 vs ursa-sql 0.4131; 25 communities | pass: modularity 0.4159 vs ursa-sql 0.4131; 27 communities | pass: modularity 0.4137 vs ursa-sql 0.4131; 27 communities |
| bfs | pass: exact, 965 rows | pass: exact, 965 rows | pass: exact, 965 rows | pass: exact, 965 rows |
| betweenness | unsupported | pass: max rel diff 2.1e-15, 1,005 rows | pass: max rel diff 2.5e-15, 1,005 rows | pass: max rel diff 2.5e-15, 1,005 rows |

- Left out: the graph has no weights.
