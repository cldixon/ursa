## The standard graphs: wiki-Talk (2,394,385 nodes, 5,021,410 stored edges)

- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB; load when it started: 6.4
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Seconds: the kernel alone, with the graph loaded, then files to answer in brackets. GAP has no second figure: it reads files of its own. The two clocks do not cover quite the same work in every engine: see `usecases/_engines/README.md`.

| Algorithm | Threads | ursa | gap | networkit | igraph |
|---|---:|---:|---:|---:|---:|
| pagerank | 4 | 2.468 (2.588) | 0.254 | 6.087 (8.840) | 0.968 (2.756) |
| wcc | 4 | 0.292 (0.617) | 0.0752 | 0.431 (2.963) | 0.980 (2.675) |
| scc | 4 | 0.558 (1.034) | unsupported | 0.627 (3.637) | 1.501 (3.260) |
| triangle_count | 4 | 0.447 (0.849) | 0.265 | 1.740 (10.4) | unsupported |
| louvain | 4 | 3.918 (3.486) | unsupported | 6.845 (15.2) | 109.3 (113.3) |
| bfs | 4 | 0.413 (0.872) | 0.110 | 0.405 (2.805) | 0.671 (2.633) |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.

## The standard graphs: do the answers agree? (wiki-Talk)

- Graph: 2,394,385 nodes, 5,021,410 stored edges (directed)
- Versions: ursa 0.17.0-dev (579b96504), gap v1.5-2-g941462c, networkit 11.3, igraph 1.0.0

Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.
There are no timings here on purpose.

| Algorithm | gap | networkit | igraph |
|---|---|---|---|
| pagerank | pass: max abs diff 2.02e-07 (7.9e-04 of the top score); top-10 overlap 10/10 | pass: max abs diff 8.32e-16 (3.3e-12 of the top score); top-10 overlap 10/10 | pass: max abs diff 2.31e-08 (9.0e-05 of the top score); top-10 overlap 10/10 |
| wcc | pass: 2555 components, same partition | pass: 2555 components, same partition | pass: 2555 components, same partition |
| scc | unsupported | pass: 2281879 components, same partition | pass: 2281879 components, same partition |
| triangle_count | pass: exact, 9,203,519 | pass: exact, 9,203,519 | unsupported |
| louvain | unsupported | pass: modularity 0.5818 vs ursa-sql 0.5806; 2763 communities | pass: modularity 0.5815 vs ursa-sql 0.5806; 2768 communities |
| bfs | pass: exact, 2,354,316 rows | pass: exact, 2,354,316 rows | pass: exact, 2,354,316 rows |

- Left out: NetworkX is run up to 2,000,000 stored edges.
- Left out: exact betweenness is run on small graphs only.
- Left out: the graph has no weights.
