## Supply chain on crates.io: Ursa, DuckDB and NetworkX

- Data: `<cache>/mid` (crates.io index at 2129856, advisory-db at 6fe4086)
- Host: Linux-6.18.44-fc-v3140-x86_64-with-glibc2.39, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (0e4726f12), duckdb 2.0.1, networkx 3.7

Seconds. Ursa: the whole process, file to answer. DuckDB and NetworkX: file to answer, kernel alone in brackets, imports not timed.

| Question | ursa | duckdb | networkx | check |
|---|---:|---:|---:|---|
| reach | 0.226 | 1.204 (1.177) | 8.008 (0.762) | duckdb pass (155,592 crates); networkx pass (155,592 crates) |
| blast_radius | 0.309 | 0.771 (0.742) | 9.088 (0.001) | duckdb pass (1,147 crates); networkx pass (1,147 crates) |
| pagerank | 0.513 | **unsupported** | 11.372 (4.279) | networkx pass (max rel diff 2.0e-08) |
| louvain | 0.941 | **unsupported** | 98.914 (91.473) | networkx pass (Q 0.4397 (ursa 0.4371)) |
