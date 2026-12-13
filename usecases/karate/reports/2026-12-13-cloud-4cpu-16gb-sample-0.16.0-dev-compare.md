## Zachary's karate club: Ursa and NetworkX

- Data: `/home/user/ursa/usecases/karate/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.16.0-dev (3ac6b1d92), networkx 3.7

Seconds. Ursa: the whole process, file to answer. NetworkX: file to answer, kernel alone in brackets, imports not timed; then the whole process, Python's start and imports included.

| Question | ursa | networkx | networkx, whole process | check |
|---|---:|---:|---:|---|
| degree | 0.021 | 0.117 (0.000) | 0.610 | pass (exact) |
| pagerank | 0.041 | 0.050 (0.004) | 0.337 | pass (max rel diff 2.4e-16) |
| betweenness | 0.021 | 0.047 (0.001) | 0.336 | pass (max rel diff 0.0e+00) |
| articulation_points | 0.021 | 0.055 (0.000) | 0.367 | pass (exact) |
| louvain | 0.021 | 0.055 (0.002) | 0.357 | pass (Q 0.4188 (ursa 0.4198)) |
