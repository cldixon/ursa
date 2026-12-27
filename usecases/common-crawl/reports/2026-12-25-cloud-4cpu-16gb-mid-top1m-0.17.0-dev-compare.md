## The web graph: Ursa, NetworKit, NetworkX and GAP

- Data: `/root/.cache/ursa-usecases/common-crawl/mid`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (579b96504), networkit 11.3, gap commit 941462c
- Memory: every process under `ulimit -v 4500000` (4.5 GB of address space), `MALLOC_ARENA_MAX=1`. Each `error` is NetworkX running out of it while loading the links
- Time limit: 900 s a cell. The machine was shared: timings are rough
- Threads: OMP_NUM_THREADS=1 for NetworKit and GAP; Ursa's default

Seconds. Ursa: the whole process, file to answer. The others: file to answer with the kernel alone in brackets; Python's start and imports are not in it. Ursa's index was built in a process of its own, counted in its time.

| Question | ursa | networkit | networkx | gap |
|---|---:|---:|---:|---:|
| pagerank | 15.261 | 150.9611 (78.4054) | error | 28.1951 (11.3605) |
| components | 4.810 | 64.2816 (1.3308) | error | 13.3091 (0.1463) |
| strong_components | 5.786 | 63.8505 (1.0793) | error | unsupported |
| bfs | 4.916 | 66.4541 (1.4519) | error | 14.7062 (0.0331) |
| harmonic_cut | 13.110 | timeout | error | unsupported |
| louvain | 22.028 | 135.3109 (67.1981) | error | unsupported |

| Question | networkit | networkx | gap |
|---|---|---|---|
| pagerank, checked | pass: max rel diff 3e-08 | error | pass: top 5 in order, ratio spread 7e-05 |
| components, checked | pass: 1 components, the same | error | pass: 1 components, as printed |
| strong_components, checked | pass: 305585 components, the same | error | unsupported |
| bfs, checked | pass: 1000000 distances, exact | error | pass: 1000000 reached, as printed |
| harmonic_cut, checked | timeout | error | unsupported |
| louvain, checked | pass: Q 0.3881 (ursa 0.3782) | error | unsupported |
