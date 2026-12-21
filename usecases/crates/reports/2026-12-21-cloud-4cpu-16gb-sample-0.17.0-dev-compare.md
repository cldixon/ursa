## Supply chain on crates.io: Ursa, DuckDB and NetworkX

- Data: `usecases/crates/sample`
- Host: Linux-6.18.44-fc-v3140-x86_64-with-glibc2.39, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (0e4726f12), duckdb 2.0.1, networkx 3.7

Seconds. Ursa: the whole process, file to answer. DuckDB and NetworkX: file to answer, kernel alone in brackets, imports not timed.

| Question | ursa | duckdb | networkx | check |
|---|---:|---:|---:|---|
| reach | 0.062 | 0.041 (0.013) | 0.088 (0.001) | duckdb pass (209 crates); networkx pass (209 crates) |
| blast_radius | 0.083 | 0.038 (0.011) | 0.122 (0.000) | duckdb pass (1 crates); networkx pass (1 crates) |
| pagerank | 0.062 | **unsupported** | 0.096 (0.019) | networkx pass (max rel diff 6.1e-16) |
| louvain | 0.062 | **unsupported** | 0.382 (0.302) | networkx pass (Q 0.4634 (ursa 0.4686)) |
