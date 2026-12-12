## Airline networks: Ursa, NetworkX and igraph

- Data: `usecases/airlines/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.16.0-dev (2ceba7342-dirty), networkx 3.7, igraph 1.0.0

Seconds, end to end (file to answer); in brackets, the kernel alone. Each cell is its own process; library imports are not timed.

| Question | ursa | networkx | igraph |
|---|---:|---:|---:|
| degree | 0.041 | 0.078 (0.001) | 0.048 (0.001) |
| pagerank | 0.041 | 0.100 (0.025) | 0.052 (0.004) |
| betweenness | 0.245 | 20.844 (20.774) | 0.704 (0.655) |
| fewest_flights | 0.041 | 0.077 (0.001) | 0.052 (0.001) |
| shortest_km | 0.041 | 0.086 (0.007) | 0.068 (0.002) |
| denver_stranded | 0.062 | 0.110 (0.026) | 0.057 (0.004) |
| louvain | 0.041 | 0.311 (0.244) | 0.059 (0.012) |

Checks against Ursa's answers:

- networkx degree: pass (exact)
- igraph degree: pass (exact)
- networkx pagerank: pass (max rel diff 3.6e-16)
- igraph pagerank: pass (max rel diff 2.0e-05)
- networkx betweenness: pass (max rel diff 6.1e-14)
- igraph betweenness: pass (max rel diff 6.1e-14)
- networkx fewest_flights: pass
- igraph fewest_flights: pass
- networkx shortest_km: pass (16706.2 km)
- igraph shortest_km: pass (16706.2 km)
- networkx denver_stranded: pass
- igraph denver_stranded: pass
- networkx louvain: pass (Q 0.6560 (ursa 0.6598), 24 groups)
- igraph louvain: pass (Q 0.6583 (ursa 0.6598), 30 groups)
