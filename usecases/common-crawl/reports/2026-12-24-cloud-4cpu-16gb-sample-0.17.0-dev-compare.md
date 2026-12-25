## The web graph: Ursa, NetworKit, NetworkX and GAP

- Data: `usecases/common-crawl/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), networkit 11.3, networkx 3.7, gap commit 941462c
- Threads: OMP_NUM_THREADS=1 for NetworKit and GAP; Ursa's default

Seconds. Ursa: the whole process, file to answer. The others: file to answer with the kernel alone in brackets; Python's start and imports are not in it.

| Question | ursa | networkit | networkx | gap |
|---|---:|---:|---:|---:|
| pagerank | 0.152 | 0.0321 (0.0098) | 0.0499 (0.0264) | 0.0039 (0.0009) |
| components | 0.110 | 0.0110 (0.0003) | 0.0460 (0.0038) | 0.0026 (0.0002) |
| strong_components | 0.092 | 0.0113 (0.0003) | 0.0277 (0.0048) | unsupported |
| bfs | 0.105 | 0.0115 (0.0005) | 0.0242 (0.0016) | 0.0025 (0.0001) |
| harmonic_cut | 0.110 | 0.0671 (0.0628) | 0.2207 (0.2010) | unsupported |
| louvain | 0.069 | 0.0434 (0.0087) | 0.3777 (0.3285) | unsupported |

| Question | networkit | networkx | gap |
|---|---|---|---|
| pagerank, checked | pass: max rel diff 5e-10 | pass: max rel diff 3e-15 | pass: top 5 in order, ratio spread 4e-06 |
| components, checked | pass: 59 components, the same | pass: 59 components, the same | pass: 59 components, as printed |
| strong_components, checked | pass: 1940 components, the same | pass: 1940 components, the same | unsupported |
| bfs, checked | pass: 3004 distances, exact | pass: 3004 distances, exact | pass: 3004 reached, as printed |
| harmonic_cut, checked | pass: max rel diff 5e-15 | pass: max rel diff 4e-15 | unsupported |
| louvain, checked | pass: Q 0.6265 (ursa 0.6265) | pass: Q 0.6265 (ursa 0.6265) | unsupported |
