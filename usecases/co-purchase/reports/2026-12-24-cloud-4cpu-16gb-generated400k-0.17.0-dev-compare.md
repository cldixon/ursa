## Product co-purchase, GENERATED network of 400,113 products: Ursa, NetworkX and igraph

- **GENERATED data, not Amazon's**: `generate.py --products 400000`, run through `prep.py --size mid`, to see that the queries hold at the size of the real catalogue. Its answers say nothing about real shoppers.
- Other jobs were running on the machine (load average 6 to 10 on 4 CPUs): read the times as upper bounds.
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), networkx 3.7, igraph 1.0.0

Seconds, with a limit of 60 for each cell. Ursa: the whole process, files to answer. The libraries: files to answer, kernel alone in brackets, imports and Python's start not timed.

| Question | ursa | networkx | igraph | networkx check | igraph check |
|---|---:|---:|---:|---|---|
| pagerank | 2.060 | 12.673 (4.481) | 3.125 (1.822) | pass (max rel diff 5.3e-15) | pass (max rel diff 9.0e-11) |
| clustering | 0.498 | 19.569 (14.080) | 2.232 (0.533) | pass (max rel diff 0.0e+00) | pass (max rel diff 2.2e-16) |
| jaccard | 0.621 | 7.801 (0.523) | 2.112 (0.499) | pass (max rel diff 0.0e+00) | pass (max rel diff 0.0e+00) |
| between | 12.059 | **timeout** | 26.253 (23.972) | timeout | pass (max rel diff 7.3e-16) |
| assortativity | 0.840 | 12.000 (5.412) | 1.928 (0.451) | pass (max rel diff 0.0e+00) | pass (max rel diff 0.0e+00) |
| louvain | 1.192 | **timeout** | 11.797 (10.654) | timeout | pass (Q 0.9912 (ursa 0.9913)) |
| leiden | 3.116 | **timeout** | 14.281 (13.027) | timeout | pass (Q 0.9913 (ursa 0.9913)) |
| walk | 0.538 | 8.261 (1.193) | 7.344 (6.500) | pass (0.013 from the exact shares) | pass (0.015 from the exact shares) |

Ursa's own walk: 0.014 from the exact shares.
