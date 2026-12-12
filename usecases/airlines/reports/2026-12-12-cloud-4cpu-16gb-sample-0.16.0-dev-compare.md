## Airline networks: Ursa, NetworkX and igraph

- Data: `usecases/airlines/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.16.0-dev (2ceba7342-dirty), networkx 3.7, igraph 1.0.0

Seconds, end to end (file to answer); in brackets, the kernel alone. Each cell is its own process; library imports are not timed.

| Question | ursa | networkx | igraph |
|---|---:|---:|---:|
| degree | 0.042 | 0.093 (0.001) | 0.022 (0.001) |
| pagerank | 0.062 | 0.121 (0.030) | 0.028 (0.007) |
| betweenness | 0.264 | 22.292 (22.194) | 0.673 (0.655) |
| fewest_flights | 0.041 | 0.075 (0.001) | 0.021 (0.001) |
| shortest_km | 0.041 | 0.088 (0.008) | 0.025 (0.002) |
| denver_stranded | 0.062 | 0.092 (0.023) | 0.025 (0.006) |
| louvain | 0.041 | 0.318 (0.233) | 0.035 (0.016) |
| weighted_pagerank | 0.062 | 0.129 (0.033) | 0.027 (0.006) |
| network_shape | 0.184 | 6.261 (6.177) | 0.593 (0.574) |
| country_pagerank | 0.061 | 0.025 (0.004) | 0.019 (0.000) |
| country_betweenness | 0.062 | 0.108 (0.087) | 0.023 (0.005) |

Seconds, whole process: for the libraries, Python's start and imports too, as Ursa's time always includes its own start.

| Question | ursa | networkx | igraph |
|---|---:|---:|---:|
| degree | 0.042 | 0.699 | 0.478 |
| pagerank | 0.062 | 0.716 | 0.536 |
| betweenness | 0.264 | 22.995 | 1.073 |
| fewest_flights | 0.041 | 0.608 | 0.463 |
| shortest_km | 0.041 | 0.608 | 0.459 |
| denver_stranded | 0.062 | 0.592 | 0.426 |
| louvain | 0.041 | 0.875 | 0.475 |
| weighted_pagerank | 0.062 | 0.736 | 0.475 |
| network_shape | 0.184 | 6.819 | 0.970 |
| country_pagerank | 0.061 | 0.616 | 0.397 |
| country_betweenness | 0.062 | 0.637 | 0.416 |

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
- networkx weighted_pagerank: pass (max rel diff 1.8e-16)
- igraph weighted_pagerank: pass (max rel diff 1.2e-05)
- networkx network_shape: pass (components 7, density 0.00348345, diameter 13, avg_flights 3.99596, avg_clustering 0.487775)
- igraph network_shape: pass (components 7, density 0.00348345, diameter 13, avg_flights 3.99596, avg_clustering 0.487775)
- networkx country_pagerank: pass (max rel diff 3.2e-16)
- igraph country_pagerank: pass (max rel diff 2.6e-06)
- networkx country_betweenness: pass (max rel diff 2.5e-15)
- igraph country_betweenness: pass (max rel diff 2.8e-15)
