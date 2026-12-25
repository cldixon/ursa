## LDBC SNB reads: Ursa, DuckDB, DuckPGQ and NetworkX

- Data: `usecases/ldbc-snb/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (579b96504), duckdb 2.0.1, duckpgq 7e300af593 on DuckDB 2.0.1, networkx 3.7

Seconds / peak memory in GB, rough: one run each on a shared machine. Ursa: the whole process, reading Parquet, with the views and graphs already defined. DuckDB and DuckPGQ: the query alone, on tables already loaded in a database file. NetworkX: the algorithm alone, on a graph already in memory; its peak includes that graph. `-`: not asked.

Loading took duckdb 0.2 s, duckpgq 0.3 s. Limit per question: 600 s.

| Question | ursa | duckdb | duckpgq | networkx | checked against Ursa |
|---|---:|---:|---:|---:|---|
| 01-ic1-friends-by-name | 0.25 / 0.08 | 0.02 / 0.09 | 0.07 / 0.12 | - | duckdb pass (2 rows); duckpgq pass (2 rows) |
| 02-ic2-recent-messages-by-friends | 0.13 / 0.07 | 0.01 / 0.08 | 0.03 / 0.11 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 03-ic3-friends-in-two-countries | 0.19 / 0.08 | 0.02 / 0.08 | 0.06 / 0.11 | - | duckdb pass (2 rows); duckpgq pass (2 rows) |
| 04-ic4-new-topics | 0.15 / 0.08 | 0.02 / 0.08 | 0.05 / 0.11 | - | duckdb pass (9 rows); duckpgq pass (9 rows) |
| 05-ic5-new-groups | 0.16 / 0.08 | 0.02 / 0.08 | 0.04 / 0.11 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 06-ic6-tags-together | 0.13 / 0.08 | 0.04 / 0.08 | 0.07 / 0.11 | - | duckdb pass (10 rows); duckpgq pass (10 rows) |
| 07-ic7-recent-likers | 0.13 / 0.07 | 0.01 / 0.08 | 0.05 / 0.11 | - | duckdb pass (1 rows); duckpgq pass (1 rows) |
| 08-ic8-recent-replies | 0.11 / 0.07 | 0.01 / 0.08 | 0.05 / 0.10 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 09-ic9-recent-messages-by-circle | 0.15 / 0.08 | 0.01 / 0.08 | 0.05 / 0.11 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 10-ic10-friend-recommendation | 0.22 / 0.08 | 0.04 / 0.08 | 0.06 / 0.11 | - | duckdb pass (9 rows); duckpgq pass (9 rows) |
| 11-ic11-job-referral | 0.10 / 0.07 | 0.01 / 0.08 | 0.04 / 0.11 | - | duckdb pass (2 rows); duckpgq pass (2 rows) |
| 12-ic12-expert-search | 0.25 / 0.08 | 0.04 / 0.08 | 0.04 / 0.11 | - | duckdb pass (2 rows); duckpgq pass (2 rows) |
| 13-ic13-shortest-path | 0.11 / 0.07 | 0.01 / 0.08 | 0.04 / 0.11 | 0.00 / 0.12 | duckdb pass (1 rows); duckpgq pass (1 rows); networkx pass (1 rows) |
| 14-ic14-trusted-paths | 0.11 / 0.08 | 0.03 / 0.08 | - | 0.00 / 0.12 | duckdb pass (24 rows); networkx pass (24 rows) |
| 15-ic14v2-cheapest-path | 0.10 / 0.07 | 0.03 / 0.08 | - | 0.00 / 0.12 | duckdb pass (1 rows, costs); networkx pass (1 rows, costs) |
| 16-bi3-topics-in-a-country | 0.23 / 0.09 | 0.02 / 0.08 | 0.08 / 0.11 | - | duckdb pass (6 rows); duckpgq pass (6 rows) |
| 17-bi5-active-posters | 0.16 / 0.08 | 0.02 / 0.08 | 0.05 / 0.11 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 18-bi7-related-topics | 0.09 / 0.07 | 0.02 / 0.08 | 0.04 / 0.11 | - | duckdb pass (39 rows); duckpgq pass (39 rows) |
| 19-bi9-thread-starters | 0.15 / 0.08 | 0.02 / 0.08 | 0.05 / 0.11 | - | duckdb pass (100 rows); duckpgq pass (100 rows) |
| 20-bi10-experts | 0.19 / 0.08 | 0.04 / 0.08 | 0.07 / 0.11 | - | duckdb pass (100 rows); duckpgq pass (100 rows) |
| 21-bi11-friend-triangles | 0.13 / 0.07 | 0.02 / 0.08 | 0.05 / 0.11 | - | duckdb pass (1 rows); duckpgq pass (1 rows) |
| 22-bi14-international-dialogue | 0.21 / 0.08 | 0.04 / 0.08 | 0.05 / 0.11 | - | duckdb pass (10 rows); duckpgq pass (10 rows) |
| 23-bi15-paths-through-forums | 0.15 / 0.08 | 0.03 / 0.09 | - | - | duckdb pass (1 rows) |
| 24-bi17-information-spread | 0.21 / 0.08 | 0.02 / 0.08 | 0.04 / 0.12 | - | duckdb pass (5 rows); duckpgq pass (5 rows) |
| 25-bi18-friends-to-suggest | 0.10 / 0.07 | 0.02 / 0.08 | 0.05 / 0.11 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
| 26-bi19-path-between-cities | 0.22 / 0.07 | 0.02 / 0.08 | - | - | duckdb pass (1 rows) |
| 27-bi20-recruitment | 0.18 / 0.08 | 0.02 / 0.08 | - | - | duckdb pass (1 rows) |
| 28-ic14-next-best-paths | 0.11 / 0.07 | - | - | 0.00 / 0.12 | networkx pass (5 rows, costs) |
| 29-bi18-by-similarity | 0.12 / 0.07 | 0.01 / 0.08 | 0.05 / 0.11 | - | duckdb pass (20 rows); duckpgq pass (20 rows) |
