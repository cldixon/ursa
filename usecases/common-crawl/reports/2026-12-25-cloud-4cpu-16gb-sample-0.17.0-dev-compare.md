## The web graph: Ursa, NetworKit, NetworkX and GAP

- Data: `usecases/common-crawl/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (579b96504), networkit 11.3, networkx 3.7, gap commit 941462c
- Threads: OMP_NUM_THREADS=1 for NetworKit and GAP; Ursa's default

Seconds. Ursa: the whole process, file to answer. The others: file to answer with the kernel alone in brackets; Python's start and imports are not in it.

| Question | ursa | networkit | networkx | gap |
|---|---:|---:|---:|---:|
| pagerank | 0.062 | 0.0200 (0.0069) | 0.0512 (0.0258) | 0.0046 (0.0008) |
| components | 0.042 | 0.0125 (0.0004) | 0.0330 (0.0046) | 0.0028 (0.0002) |
| strong_components | 0.042 | 0.0128 (0.0005) | 0.0400 (0.0051) | unsupported |
| bfs | 0.042 | 0.0150 (0.0006) | 0.0484 (0.0042) | 0.0026 (0.0001) |
| harmonic_cut | 0.041 | 0.0662 (0.0608) | 0.1700 (0.1605) | unsupported |
| louvain | 0.042 | 0.0242 (0.0074) | 0.3762 (0.3491) | unsupported |

| Question | networkit | networkx | gap |
|---|---|---|---|
| pagerank, checked | pass: max rel diff 5e-10 | pass: max rel diff 3e-15 | pass: top 5 in order, ratio spread 4e-06 |
| components, checked | pass: 59 components, the same | pass: 59 components, the same | pass: 59 components, as printed |
| strong_components, checked | pass: 1940 components, the same | pass: 1940 components, the same | unsupported |
| bfs, checked | pass: 3004 distances, exact | pass: 3004 distances, exact | pass: 3004 reached, as printed |
| harmonic_cut, checked | pass: max rel diff 5e-15 | pass: max rel diff 4e-15 | unsupported |
| louvain, checked | pass: Q 0.6265 (ursa 0.6265) | pass: Q 0.6265 (ursa 0.6265) | unsupported |
