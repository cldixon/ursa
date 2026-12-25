## The standard graphs: web-Google (875,713 nodes, 5,105,039 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 5.7
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Seconds: the kernel alone, with the graph loaded, then files to answer in brackets. GAP has no second figure: it reads files of its own. The two clocks do not cover quite the same work in every engine: see `usecases/_engines/README.md`.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 2.975 (3.886) | 0.880 | 6.444 (10.5) | 5.020 (8.467) |
| wcc | 4 | 0.274 (0.644) | 0.168 | 0.532 (4.738) | 0.748 (4.913) |
| scc | 4 | 1.197 (1.532) | unsupported | 0.478 (5.147) | 1.800 (6.250) |
| triangle_count | 4 | 1.082 (1.517) | 1.494 | 2.189 (14.6) | unsupported |
| louvain | 4 | 1.761 (2.073) | unsupported | 7.823 (17.4) | 44.9 (51.7) |
| bfs | 4 | 0.263 (0.631) | 0.317 | 0.368 (4.289) | 0.537 (3.922) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (web-Google)

- Graph: 875,713 nodes, 5,105,039 stored edges (directed)
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 2.06e-08 (2.2e-05 of the top score); top-10 overlap 10/10 | pass: max abs diff 1.98e-17 (2.1e-14 of the top score); top-10 overlap 10/10 | pass: max abs diff 7.45e-09 (8.1e-06 of the top score); top-10 overlap 10/10 |
| wcc | pass: 2746 components, same partition | pass: 2746 components, same partition | pass: 2746 components, same partition |
| scc | unsupported | pass: 371764 components, same partition | pass: 371764 components, same partition |
| triangle_count | pass: exact, 13,391,903 | pass: exact, 13,391,903 | unsupported |
| louvain | unsupported | pass: modularity 0.9775 vs ursa-sql 0.9776; 3152 communities | pass: modularity 0.9777 vs ursa-sql 0.9776; 3151 communities |
| bfs | pass: exact, 600,493 rows | pass: exact, 600,493 rows | pass: exact, 600,493 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
