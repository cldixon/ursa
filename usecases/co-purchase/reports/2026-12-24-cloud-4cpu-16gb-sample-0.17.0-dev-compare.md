## Product co-purchase: Ursa, NetworkX and igraph

- Data: `sample` (GENERATED, not Amazon data)
- Another job shared the machine: the times are rough
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), networkx 3.7, igraph 1.0.0

Seconds. Ursa: the whole process, files to answer. The libraries: files to answer, kernel alone in brackets, imports and Python's start not timed.

| Question | ursa | networkx | igraph | networkx check | igraph check |
|---|---:|---:|---:|---|---|
| pagerank | 0.063 | 0.142 (0.017) | 0.049 (0.005) | pass (max rel diff 9.9e-16) | pass (max rel diff 2.9e-11) |
| clustering | 0.041 | 0.111 (0.053) | 0.052 (0.002) | pass (max rel diff 0.0e+00) | pass (max rel diff 2.2e-16) |
| jaccard | 0.062 | 0.096 (0.030) | 0.055 (0.005) | pass (max rel diff 0.0e+00) | pass (max rel diff 0.0e+00) |
| between | 0.062 | 0.665 (0.608) | 0.076 (0.023) | pass (max rel diff 9.8e-16) | pass (max rel diff 9.8e-16) |
| assortativity | 0.041 | 0.069 (0.011) | 0.054 (0.002) | pass (max rel diff 0.0e+00) | pass (max rel diff 0.0e+00) |
| louvain | 0.041 | 0.217 (0.154) | 0.060 (0.013) | pass (Q 0.9422 (ursa 0.9421)) | pass (Q 0.9421 (ursa 0.9421)) |
| leiden | 0.041 | 0.418 (0.354) | 0.059 (0.011) | pass (Q 0.9420 (ursa 0.9422)) | pass (Q 0.9422 (ursa 0.9422)) |
| walk | 0.062 | 0.491 (0.420) | 0.212 (0.159) | pass (0.014 from the exact shares, noise 0.013) | pass (0.014 from the exact shares, noise 0.013) |

Ursa's own walk: 0.012 from the exact shares, noise 0.013.
