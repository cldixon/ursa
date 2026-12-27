## LDBC SNB reads: Ursa, DuckDB, DuckPGQ and NetworkX

Scale factor 1, not the scale factor 10 that the size `mid` stands for. Times are rough: a shared machine, one run each, every process under a 4.5 GB address-space limit. This is not an LDBC benchmark result: nothing was audited.

- Data: `~/.cache/ursa-usecases/ldbc-snb/sf1`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (579b96504), duckdb 2.0.1, duckpgq 7e300af593 on DuckDB 2.0.1, networkx 3.7

Seconds / peak memory in GB, rough: one run each on a shared machine. Ursa: the whole process, reading Parquet, with the views and graphs already defined. DuckDB and DuckPGQ: the query alone, on tables already loaded in a database file. NetworkX: the algorithm alone, on a graph already in memory; its peak includes that graph. `-`: not asked.

Loading took duckdb 2.4 s, duckpgq 4.7 s. Limit per question: 600 s; DuckDB's memory limit: 3GB.

| Question | ursa | duckdb | duckpgq | networkx | checked against Ursa |
|---|---:|---:|---:|---:|---|
| 01-ic1-friends-by-name | 0.62 / 0.26 | 0.06 / 0.11 | 0.13 / 0.15 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 02-ic2-recent-messages-by-friends | 1.47 / 0.45 | 0.15 / 0.19 | 0.16 / 0.23 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 03-ic3-friends-in-two-countries | 1.53 / 0.54 | 0.07 / 0.14 | 0.27 / 0.39 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 04-ic4-new-topics | 0.74 / 0.34 | 0.05 / 0.14 | 0.08 / 0.17 | - | duckdb pass (10 rows); duckpgq pass (10 rows) |
| 05-ic5-new-groups | 2.39 / 0.64 | 0.15 / 0.18 | 0.36 / 0.32 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 06-ic6-tags-together | 0.80 / 0.55 | 0.08 / 0.15 | 0.10 / 0.17 | - | duckdb pass (10 rows); duckpgq pass (10 rows) |
| 07-ic7-recent-likers | 8.48 / 0.76 | 0.07 / 0.17 | 0.11 / 0.25 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 08-ic8-recent-replies | 1.48 / 0.44 | 0.06 / 0.19 | 0.10 / 0.21 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 09-ic9-recent-messages-by-circle | 0.89 / 0.43 | 0.10 / 0.19 | 0.68 / 0.96 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 10-ic10-friend-recommendation | 0.86 / 0.33 | 0.10 / 0.17 | 0.15 / 0.24 | - | duckdb pass (10 rows); duckpgq pass (10 rows) |
| 11-ic11-job-referral | 0.11 / 0.08 | 0.02 / 0.08 | 0.06 / 0.12 | - | duckdb pass (10 rows); duckpgq pass (10 rows) |
| 12-ic12-expert-search | 1.19 / 0.51 | 0.06 / 0.14 | 0.10 / 0.18 | - | duckdb pass (19 rows); duckpgq pass (19 rows) |
| 13-ic13-shortest-path | 0.06 / 0.07 | 0.04 / 0.10 | 0.79 / 0.21 | 0.00 / 1.47 | duckdb pass (1 rows); duckpgq pass (1 rows); networkx pass (1 rows) |
| 14-ic14-trusted-paths | 1.76 / 0.71 | 0.26 / 0.29 | - | 0.10 / 1.43 | duckdb pass (466 rows); networkx pass (466 rows) |
| 15-ic14v2-cheapest-path | 0.64 / 0.32 | 1.30 / 0.39 | - | 0.02 / 1.48 | duckdb pass (1 rows, costs); networkx pass (1 rows, costs) |
| 16-bi3-topics-in-a-country | 5.30 / 0.82 | 0.30 / 0.26 | 4.00 / 0.51 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 17-bi5-active-posters | 1.62 / 0.61 | 0.81 / 0.61 | 0.17 / 0.23 | - | duckdb pass (100 rows); duckpgq pass (100 rows) |
| 18-bi7-related-topics | 0.49 / 0.20 | 0.05 / 0.11 | 0.08 / 0.14 | - | duckdb pass (100 rows); duckpgq pass (100 rows) |
| 19-bi9-thread-starters | 5.23 / 1.16 | 0.76 / 0.74 | 1.04 / 0.80 | - | duckdb pass (100 rows); duckpgq pass (100 rows) |
| 20-bi10-experts | 1.13 / 0.42 | 0.08 / 0.15 | 0.49 / 0.42 | - | duckdb pass (100 rows); duckpgq pass (100 rows) |
| 21-bi11-friend-triangles | 1.88 / 1.03 | 0.17 / 0.24 | 0.06 / 0.13 | - | duckdb pass (1 rows); duckpgq pass (1 rows) |
| 22-bi14-international-dialogue | 3.32 / 1.31 | 0.49 / 0.55 | 1.01 / 0.50 | - | duckdb pass (27 rows); duckpgq pass (27 rows) |
| 23-bi15-paths-through-forums | 2.18 / 0.57 | 2.61 / 0.60 | - | - | duckdb pass (1 rows) |
| 24-bi17-information-spread | 6.57 / 0.72 | 0.63 / 0.76 | 0.79 / 0.91 | - | duckdb pass (2 rows); duckpgq pass (2 rows) |
| 25-bi18-friends-to-suggest | 0.31 / 0.21 | 0.03 / 0.09 | 0.51 / 0.68 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 26-bi19-path-between-cities | 0.33 / 0.09 | 1.01 / 0.40 | - | - | duckdb pass (1 rows) |
| 27-bi20-recruitment | 0.12 / 0.08 | 0.04 / 0.11 | - | - | duckdb pass (1 rows) |
| 28-ic14-next-best-paths | 0.08 / 0.08 | - | - | 0.86 / 1.43 | networkx pass (5 rows, costs) |
| 29-bi18-by-similarity | 0.23 / 0.10 | 0.08 / 0.09 | 0.59 / 0.68 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
