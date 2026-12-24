## Corporate ownership: Ursa, DuckDB and NetworkX

- Data: `<cache>/mid` (GLEIF golden copy published 2026-12-24 08:00 UTC, all of it; no other source)
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), duckdb 2.0.1, networkx 3.7

Seconds, from one run on a machine shared with other work, so rough. Ursa: the whole process, file to answer. DuckDB and NetworkX: file to answer, kernel alone in brackets, imports not timed.

| Question | ursa | duckdb | networkx | check |
|---|---:|---:|---:|---|
| ultimate_parent | 1.020 | 0.411 (0.283) | 14.428 (2.421) | duckdb pass (128,103 rows); networkx pass (128,103 rows) |
| check | 1.190 | 0.569 (0.541) | 14.860 (0.427) | duckdb pass (141,858 rows); networkx pass (141,858 rows) |
| disagreements | 1.867 | 0.684 (0.649) | 14.819 (0.560) | duckdb pass (5,034 rows); networkx pass (5,034 rows) |
| cycles | 1.572 | 0.359 (0.326) | 17.326 (3.048) | duckdb pass (4 rows); networkx pass (4 rows) |
| exposure | | | | skipped: this data has no opensanctions |
| hidden_groups | | | | skipped: this data has no psc |
