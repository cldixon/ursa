## AD chains and fleet exposure: Ursa, DuckDB and NetworkX

- Data: `usecases/ad-chains/sample` (made up: see the README)
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), duckdb 2.0.1, networkx 3.7

Seconds. Ursa: the whole process, file to answer. DuckDB and NetworkX: file to answer, kernel alone in brackets, imports not timed.

| Question | ursa | duckdb | networkx | check |
|---|---:|---:|---:|---|
| in_force | 0.226 | 0.108 (0.062) | 0.070 (0.001) | duckdb pass (127 rows); networkx pass (127 rows) |
| history | 0.330 | 0.056 (0.019) | 0.083 (0.001) | duckdb pass (6 rows); networkx pass (6 rows) |
| exposure | 0.208 | 0.083 (0.052) | 0.099 (0.000) | duckdb pass (103 rows); networkx pass (103 rows) |
| longest_chain | 0.239 | 0.047 (0.018) | 0.054 (0.001) | duckdb pass (1 rows); networkx pass (1 rows) |
| groups | 0.156 | 0.068 (0.032) | 0.118 (0.001) | duckdb pass (7 groups); networkx pass (7 groups) |
| families | 0.188 | **unsupported** | 0.090 (0.020) | networkx pass (Q 0.8727 (ursa 0.8727)) |
