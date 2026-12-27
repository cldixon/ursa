## Bluesky: Ursa and the graph libraries

- Data: `sample` (GENERATED, not Bluesky data), 43,497 follows
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (3178872af), igraph 1.0.0, networkx 3.7, duckdb 2.0.1, networkit 11.3

Seconds. End to end: files to answer; for Ursa the whole process, for the others without imports and Python's start. Kernel: the graph already loaded.

| Question | Engine | End to end | Kernel | Peak RSS (GB) | Against Ursa |
|---|---|---:|---:|---:|---|
| returned | ursa | 0.0420 |  | 0.10 | reference |
| returned | igraph | 0.0493 | 0.000434 | 0.16 | pass: max rel diff 0e+00, 1 |
| returned | networkx | 0.193 | 0.120 | 0.16 | pass: max rel diff 0e+00, 1 |
| returned | duckdb | 0.0325 | 0.0099 | 0.08 | pass: max rel diff 0e+00, 1 |
| triads | ursa | 0.0420 |  | 0.10 | reference |
| triads | igraph | 0.200 | 0.148 | 0.16 | pass: exact, 16 |
| triads | networkx | 4.595 | 4.529 | 0.17 | pass: exact, 16 |
| reach | ursa | 0.0620 |  | 0.10 | reference |
| reach | igraph | 0.0563 | 0.000664 | 0.16 | pass: exact, 30 |
| core | ursa | 0.0420 |  | 0.10 | reference |
| core | igraph | 0.0536 | 0.0012 | 0.16 | pass: exact, 2,405 |
| core | networkit | 0.0531 | 0.0016 | 0.15 | pass: exact, 2,405 |
| core | networkx | 0.116 | 0.0335 | 0.16 | pass: exact, 2,405 |
| truss | ursa | 0.0620 |  | 0.10 | reference |
| truss | networkx | 1.281 | 1.190 | 0.18 | pass: exact, 29,702 |
| bridges | ursa | 0.0830 |  | 0.11 | reference |
| bridges | igraph | 0.193 | 0.130 | 0.16 | pass: max rel diff 2e-15, 2,405 |
| bridges | networkx | 3.551 | 3.466 | 0.16 | pass: max rel diff 2e-15, 2,405 |
| constraint | ursa | 0.0620 |  | 0.11 | reference |
| constraint | igraph | 0.0629 | 0.0175 | 0.16 | pass: max rel diff 6e-16, 2,405 |
| constraint | networkx | 0.257 | 0.172 | 0.21 | pass: max rel diff 4e-16, 2,405 |
| leiden | ursa | 0.0620 |  | 0.11 | reference |
| leiden | igraph | 0.0674 | 0.0168 | 0.16 | pass: modularity 0.6778 (ursa 0.6778) |
| leiden | networkit | 0.0651 | 0.0078 | 0.16 | pass: modularity 0.6777 (ursa 0.6778) |
| leiden | networkx | 1.061 | 0.976 | 0.18 | pass: modularity 0.6778 (ursa 0.6778) |
| wcc | ursa | 0.0090 | 0.0030 | 0.05 | reference |
| wcc | igraph | 0.0164 | 0.0021 | 0.04 | pass: 1 components, same partition |
| wcc | networkit | 0.0181 | 0.000943 | 0.09 | pass: 1 components, same partition |
| wcc | networkx | 0.0647 | 0.0060 | 0.08 | pass: 1 components, same partition |
| triangles | ursa | 0.0130 | 0.0060 | 0.06 | reference |
| triangles | igraph | **unsupported** | | | no per-node triangle count |
| triangles | networkit | 0.0424 | 0.0198 | 0.09 | pass: exact |
| triangles | networkx | 0.153 | 0.0385 | 0.08 | pass: exact |
| louvain | ursa | 0.0150 | 0.0080 | 0.06 | reference |
| louvain | igraph | 0.0247 | 0.0080 | 0.04 | pass: modularity 0.6724 vs ursa-sql 0.6722; 4 communities |
| louvain | networkit | 0.0843 | 0.0696 | 0.09 | pass: modularity 0.6723 vs ursa-sql 0.6722; 4 communities |
| louvain | networkx | 0.333 | 0.191 | 0.09 | pass: modularity 0.6724 vs ursa-sql 0.6722; 4 communities |
