## The standard graphs: cit-Patents (3,774,768 nodes, 16,518,947 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 4.1
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Seconds: the kernel alone, with the graph loaded, then files to answer in brackets. GAP has no second figure: it reads files of its own. The two clocks do not cover quite the same work in every engine: see `usecases/_engines/README.md`.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 4.225 (5.255) | 1.202 | 7.522 (22.2) | 3.919 (13.0) |
| wcc | 4 | 0.932 (2.358) | 0.307 | 2.642 (16.5) | 3.663 (13.9) |
| scc | 4 | 1.795 (2.998) | unsupported | 0.921 (15.3) | 5.158 (16.8) |
| triangle_count | 4 | 4.374 (5.638) | 1.967 | 7.550 (52.0) | unsupported |
| louvain | 4 | 33.8 (33.0) | unsupported | 47.5 (86.1) | 494.1 (516.3) |
| bfs | 4 | 0.191 (1.928) | 0.380 | 0.343 (14.1) | 1.035 (11.9) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (cit-Patents)

- Graph: 3,774,768 nodes, 16,518,947 stored edges (directed)
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 1.82e-09 (2.1e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.32e-17 (9.5e-13 of the top score); top-10 overlap 10/10 | pass: max abs diff 4.19e-10 (4.8e-06 of the top score); top-10 overlap 10/10 |
| wcc | pass: 3627 components, same partition | pass: 3627 components, same partition | pass: 3627 components, same partition |
| scc | unsupported | pass: 3774768 components, same partition | pass: 3774768 components, same partition |
| triangle_count | pass: exact, 7,515,023 | pass: exact, 7,515,023 | unsupported |
| louvain | unsupported | pass: modularity 0.8116 vs ursa-sql 0.8105; 3697 communities | pass: modularity 0.8119 vs ursa-sql 0.8105; 3690 communities |
| bfs | pass: exact, 298,159 rows | pass: exact, 298,159 rows | pass: exact, 298,159 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
