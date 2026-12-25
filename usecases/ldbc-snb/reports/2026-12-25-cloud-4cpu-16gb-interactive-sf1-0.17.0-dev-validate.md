## LDBC SNB interactive reads against LDBC's expected answers

Scale factor 1, not the scale factor 10 that the size `mid` stands for. Times are rough: a shared machine, one run each, every process under a 4.5 GB address-space limit. This is not an LDBC benchmark result: nothing was audited.

- Data: LDBC's Interactive v1 data set, scale factor 1, and `validation_params-sf1.csv`
- Versions: ursa 0.17.0-dev (579b96504), duckdb 2.0.1
- 60 rounds; inserts made on the way: 15 comment, 12 like, 31 membership

Each cell is answers equal to LDBC's, of answers asked for. `With rows` counts LDBC's answers that are not empty.

| Read | Oracle (DuckDB SQL) | With rows | Ursa | With rows | Ursa, slowest |
|---|---:|---:|---:|---:|---:|
| IC1 | 60 of 60 | 60 | 5 of 5 | 5 | 0.92 s |
| IC2 | 60 of 60 | 60 | 5 of 5 | 5 | 2.02 s |
| IC3 | 60 of 60 | 12 | 5 of 5 | 2 | 1.86 s |
| IC4 | 60 of 60 | 43 | 5 of 5 | 5 | 0.95 s |
| IC5 | 60 of 60 | 51 | 5 of 5 | 4 | 2.49 s |
| IC6 | 60 of 60 | 60 | 5 of 5 | 5 | 1.69 s |
| IC7 | 60 of 60 | 60 | 5 of 5 | 5 | 1.97 s |
| IC8 | 60 of 60 | 60 | 5 of 5 | 5 | 2.68 s |
| IC9 | 60 of 60 | 60 | 5 of 5 | 5 | 1.54 s |
| IC10 | 60 of 60 | 60 | 5 of 5 | 5 | 1.45 s |
| IC11 | 60 of 60 | 43 | 5 of 5 | 4 | 0.13 s |
| IC12 | 60 of 60 | 59 | 5 of 5 | 5 | 2.55 s |
| IC13 | 60 of 60 | 60 | 5 of 5 | 5 | 0.13 s |
| IC14 | 60 of 60 | 60 | 5 of 5 | 5 | 2.87 s |
