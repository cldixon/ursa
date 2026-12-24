## Product co-purchase: Ursa, NetworkX and igraph

- Data: `sample` (GENERATED, not Amazon data)
- Other jobs were running on the machine: read the times as upper bounds
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), networkx 3.7, igraph 1.0.0

Seconds. Ursa: the whole process, files to answer. The libraries: files to answer, kernel alone in brackets, imports and Python's start not timed.

| Question | ursa | networkx | igraph | networkx check | igraph check |
|---|---:|---:|---:|---|---|
| pagerank | 0.120 | 0.148 (0.045) | 0.728 (0.676) | pass (max rel diff 9.9e-16) | pass (max rel diff 2.6e-11) |
| clustering | 0.113 | 0.128 (0.059) | 0.058 (0.002) | pass (max rel diff 0.0e+00) | pass (max rel diff 2.2e-16) |
| jaccard | 0.094 | 0.141 (0.050) | 0.054 (0.007) | pass (max rel diff 0.0e+00) | pass (max rel diff 0.0e+00) |
| between | 0.136 | 0.910 (0.822) | 0.086 (0.029) | pass (max rel diff 9.8e-16) | pass (max rel diff 9.8e-16) |
| assortativity | 0.092 | 0.100 (0.024) | 0.055 (0.003) | pass (max rel diff 0.0e+00) | pass (max rel diff 0.0e+00) |
| louvain | 0.116 | 0.289 (0.211) | 0.064 (0.016) | pass (Q 0.9422 (ursa 0.9421)) | pass (Q 0.9421 (ursa 0.9421)) |
| leiden | 0.095 | 0.461 (0.383) | 0.056 (0.011) | pass (Q 0.9420 (ursa 0.9422)) | pass (Q 0.9422 (ursa 0.9422)) |
| walk | 0.135 | 0.641 (0.558) | 0.186 (0.144) | pass (0.014 from the exact shares) | pass (0.014 from the exact shares) |

Ursa's own walk: 0.012 from the exact shares.
