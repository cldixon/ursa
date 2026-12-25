## An organisation's email: Ursa, NetworkX, igraph and plain Python

- Data: `sample` (GENERATED, not SNAP's data)
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (2e07b4b93), networkx 3.7, igraph 1.0.0, python 3.12.3

Seconds. Ursa: the whole process, files to answer. The others: files to answer, kernel alone in brackets, imports and Python's start not timed.

| Question | ursa | networkx | igraph | python | checks |
|---|---:|---:|---:|---:|---|
| mixing | 0.103 | 0.084 (0.001) | unsupported | unsupported | networkx pass (36 compared, max rel diff 0e+00) |
| assortativity | 0.083 | 0.089 (0.001) | 0.053 (0.000) | unsupported | networkx pass (1 compared, max rel diff 2e-16); igraph pass (1 compared, max rel diff 2e-16) |
| constraint | 0.082 | 0.086 (0.005) | 0.041 (0.000) | unsupported | networkx pass (126 compared, max rel diff 5e-16); igraph pass (126 compared, max rel diff 9e-16) |
| effective size | 0.102 | 0.306 (0.221) | unsupported | 0.075 (0.016) | networkx pass (26 compared, max rel diff 2e-16); python pass (126 compared, max rel diff 3e-16) |
| betweenness | 0.109 | 0.139 (0.032) | 0.060 (0.001) | unsupported | networkx pass (127 compared, max rel diff 6e-16); igraph pass (127 compared, max rel diff 6e-16) |
| reciprocity | 0.082 | 0.085 (0.003) | 0.035 (0.000) | unsupported | networkx pass (1 compared, max rel diff 0e+00); igraph pass (1 compared, max rel diff 0e+00) |
| triad census | 0.082 | 0.112 (0.034) | 0.043 (0.001) | unsupported | networkx pass (16 compared, max rel diff 0e+00); igraph pass (16 compared, max rel diff 0e+00) |
| rewired copies | 1.122 | unsupported | 0.126 (0.090) | unsupported | igraph pass (1.9 standard errors apart) |
| leiden | 0.102 | 0.105 (0.017) | 0.051 (0.001) | unsupported | networkx pass (Q 0.5620 (ursa 0.5620)); igraph pass (Q 0.5620 (ursa 0.5620)) |
| voterank | 0.082 | 0.064 (0.003) | unsupported | unsupported | networkx pass (10 compared, max rel diff 0e+00) |
| news in time | 0.329 | unsupported | unsupported | 0.092 (0.039) | python pass (13590 compared, max rel diff 0e+00) |
| spread | 0.132 | unsupported | unsupported | 0.137 (0.091) | python pass (0.7 standard errors apart) |

The machine was shared with other jobs, so the times are rough.
