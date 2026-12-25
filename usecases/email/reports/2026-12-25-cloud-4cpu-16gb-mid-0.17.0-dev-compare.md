## An organisation's email: Ursa, NetworkX, igraph and plain Python

- Data: `mid`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (2e07b4b93), networkx 3.7, igraph 1.0.0, python 3.12.3

Seconds. Ursa: the whole process, files to answer. The others: files to answer, kernel alone in brackets, imports and Python's start not timed.

| Question | ursa | networkx | igraph | python | checks |
|---|---:|---:|---:|---:|---|
| mixing | 0.086 | 0.099 (0.010) | unsupported | unsupported | networkx pass (1241 compared, max rel diff 0e+00) |
| assortativity | 0.083 | 0.115 (0.010) | 0.059 (0.000) | unsupported | networkx pass (1 compared, max rel diff 2e-16); igraph pass (1 compared, max rel diff 0e+00) |
| constraint | 0.084 | 0.144 (0.055) | 0.082 (0.018) | unsupported | networkx pass (986 compared, max rel diff 2e-15); igraph pass (986 compared, max rel diff 2e-15) |
| effective size | 0.083 | 65.348 (65.265) | unsupported | 0.186 (0.119) | networkx pass (26 compared, max rel diff 2e-16); python pass (986 compared, max rel diff 6e-16) |
| betweenness | 0.354 | 3.437 (3.308) | 0.199 (0.120) | unsupported | networkx pass (1005 compared, max rel diff 4e-15); igraph pass (1005 compared, max rel diff 4e-15) |
| reciprocity | 0.141 | 0.137 (0.052) | 0.078 (0.000) | unsupported | networkx pass (1 compared, max rel diff 0e+00); igraph pass (1 compared, max rel diff 0e+00) |
| triad census | 0.122 | 3.811 (3.702) | 0.276 (0.205) | unsupported | networkx pass (16 compared, max rel diff 0e+00); igraph pass (16 compared, max rel diff 0e+00) |
| rewired copies | 2.884 | unsupported | 8.776 (8.711) | unsupported | igraph pass (1.0 standard errors apart) |
| leiden | 0.082 | 0.502 (0.387) | 0.078 (0.017) | unsupported | networkx pass (Q 0.4259 (ursa 0.4284)); igraph pass (Q 0.4292 (ursa 0.4284)) |
| voterank | 0.127 | 0.111 (0.034) | unsupported | unsupported | networkx pass (10 compared, max rel diff 0e+00) |
| news in time | 7.486 | unsupported | unsupported | 46.255 (45.680) | python pass (769894 compared, max rel diff 0e+00) |
| spread | 0.235 | unsupported | unsupported | 2.535 (2.486) | python pass (2.5 standard errors apart) |

The machine was shared with other jobs, so the times are rough.
