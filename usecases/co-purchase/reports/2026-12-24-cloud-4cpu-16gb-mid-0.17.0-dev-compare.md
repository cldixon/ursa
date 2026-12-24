## Product co-purchase: Ursa, NetworkX and igraph

- Data: `mid`, SNAP's real catalogue: 548,552 products, 1,231,439 links
- Another job shared the machine (load average 1.0 after the run): the times are rough, and not claims.
- Limits: 240 seconds a cell, 6,000,000 KB of address space a process.
- igraph's Leiden runs until nothing improves (`n_iterations=-1`), and its modularity came out slightly higher than Ursa's: the two did not do the same work.
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), networkx 3.7, igraph 1.0.0

Seconds. Ursa: the whole process, files to answer. The libraries: files to answer, kernel alone in brackets, imports and Python's start not timed.

| Question | ursa | networkx | igraph | networkx check | igraph check |
|---|---:|---:|---:|---|---|
| pagerank | 0.678 | 10.911 (4.079) | 1.376 (0.432) | pass (max rel diff 5.5e-13) | pass (max rel diff 3.3e-10) |
| clustering | 0.267 | 14.494 (9.005) | 1.337 (0.347) | pass (max rel diff 0.0e+00) | pass (max rel diff 2.2e-16) |
| jaccard | 0.329 | 5.607 (0.337) | 1.451 (0.388) | pass (max rel diff 0.0e+00) | pass (max rel diff 0.0e+00) |
| between | 3.261 | **timeout** | 18.516 (17.389) | timeout | pass (max rel diff 7.2e-16) |
| assortativity | 0.451 | 8.857 (3.141) | 1.800 (0.874) | pass (max rel diff 0.0e+00) | pass (max rel diff 2.0e-15) |
| louvain | 0.491 | 120.732 (114.386) | 9.118 (8.121) | pass (Q 0.9404 (ursa 0.9407)) | pass (Q 0.9403 (ursa 0.9407)) |
| leiden | 1.311 | **timeout** | 96.747 (95.702) | timeout | pass (Q 0.9465 (ursa 0.9449)) |
| walk | 0.329 | 9.411 (1.417) | 12.254 (11.225) | pass (0.051 from the exact shares, noise 0.051) | pass (0.052 from the exact shares, noise 0.051) |

Ursa's own walk: 0.052 from the exact shares, noise 0.051.
