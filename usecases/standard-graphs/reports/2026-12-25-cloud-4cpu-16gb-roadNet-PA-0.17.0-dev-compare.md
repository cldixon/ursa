## The standard graphs: roadNet-PA (1,088,092 nodes, 3,083,796 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 6.9
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Seconds: the kernel alone, with the graph loaded, then files to answer in brackets. GAP has no second figure: it reads files of its own. The two clocks do not cover quite the same work in every engine: see `usecases/_engines/README.md`.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 1.486 (1.372) | 0.687 | 5.159 (6.294) | 2.435 (3.375) |
| wcc | 4 | 0.140 (0.390) | 0.0677 | 0.189 (1.136) | 0.284 (1.222) |
| scc | 4 | 2.010 (2.523) | unsupported | 0.238 (1.463) | 0.647 (1.523) |
| triangle_count | 4 | 0.190 (0.453) | 0.0249 | 0.183 (2.992) | unsupported |
| louvain | 4 | 1.639 (2.078) | unsupported | 3.730 (6.348) | 23.1 (24.4) |
| bfs | 4 | 0.213 (0.463) | 5.889 | 0.272 (1.455) | 0.302 (1.287) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (roadNet-PA)

- Graph: 1,088,092 nodes, 3,083,796 stored edges (undirected, each edge both ways)
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 1.13e-10 (4.1e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.47e-22 (3.0e-16 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.20e-10 (4.3e-05 of the top score); top-10 overlap 10/10 |
| wcc | pass: 206 components, same partition | pass: 206 components, same partition | pass: 206 components, same partition |
| scc | unsupported | pass: 206 components, same partition | pass: 206 components, same partition |
| triangle_count | pass: exact, 67,150 | pass: exact, 67,150 | unsupported |
| louvain | unsupported | pass: modularity 0.9893 vs ursa-sql 0.9893; 499 communities | pass: modularity 0.9893 vs ursa-sql 0.9893; 490 communities |
| bfs | pass: exact, 1,087,562 rows | pass: exact, 1,087,562 rows | pass: exact, 1,087,562 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
