## Airline networks from the raw files: Ursa, pandas + NetworkX, pandas + igraph

- Host: cloud-4cpu-16gb, 4 CPUs
- Versions: ursa 0.16.0-dev (2ceba7342-dirty), python 3.12.3, pandas 2.3.3, networkx 3.7, igraph 1.0.0
- Time to answer: the whole process, cold, median of 5 runs

| | Ursa | pandas + NetworkX | pandas + igraph |
|---|---|---|---|
| File | `ursa.sql` | `networkx_pandas.py` | `igraph_pandas.py` |
| Languages | SQL | Python | Python |
| Install | ursa (one binary) | pandas, networkx, scipy | pandas, igraph |
| Lines (no blanks or comments) | 30 | 23 | 23 |
| Changes of form (handoffs) | 0 | 3 | 3 |
| Time to answer, s | 0.15 | 0.80 | 0.53 |
| Peak RSS, MB | 95 | 149 | 127 |
| Same answers as Ursa | yes | yes | yes |
