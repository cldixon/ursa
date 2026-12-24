## LDBC SNB reads: Ursa, DuckDB, DuckPGQ and NetworkX

- Data: `usecases/ldbc-snb/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), duckdb 2.0.1, networkx 3.7

Seconds. Ursa: the whole process, with the views and graphs already defined. The others: file to answer, the query alone in brackets, Python's start and imports not timed. `-`: not asked.

| Question | ursa | duckdb | duckpgq | networkx | checked against Ursa |
|---|---:|---:|---:|---:|---|
| 01-ic1-friends-by-name | 0.193 | 0.043 (0.015) | unsupported here | - | duckdb pass (2 rows) |
| 02-ic2-recent-messages-by-friends | 0.097 | 0.071 (0.011) | unsupported here | - | duckdb pass (20 rows) |
| 03-ic3-friends-in-two-countries | 0.108 | 0.041 (0.012) | unsupported here | - | duckdb pass (2 rows) |
| 04-ic4-new-topics | 0.086 | 0.070 (0.013) | unsupported here | - | duckdb pass (9 rows) |
| 05-ic5-new-groups | 0.198 | 0.046 (0.010) | unsupported here | - | duckdb pass (20 rows) |
| 06-ic6-tags-together | 0.105 | 0.104 (0.019) | unsupported here | - | duckdb pass (10 rows) |
| 07-ic7-recent-likers | 0.126 | 0.114 (0.021) | unsupported here | - | duckdb pass (1 rows) |
| 08-ic8-recent-replies | 0.150 | 0.105 (0.014) | unsupported here | - | duckdb pass (20 rows) |
| 09-ic9-recent-messages-by-circle | 0.178 | 0.055 (0.012) | unsupported here | - | duckdb pass (20 rows) |
| 10-ic10-friend-recommendation | 0.221 | 0.097 (0.021) | unsupported here | - | duckdb pass (9 rows) |
| 11-ic11-job-referral | 0.136 | 0.062 (0.015) | unsupported here | - | duckdb pass (2 rows) |
| 12-ic12-expert-search | 0.143 | 0.047 (0.011) | unsupported here | - | duckdb pass (2 rows) |
| 13-ic13-shortest-path | 0.166 | 0.055 (0.012) | unsupported here | 0.111 (0.001) | duckdb pass (1 rows); networkx pass (1 rows) |
| 14-ic14-trusted-paths | 0.112 | 0.065 (0.014) | - | 0.049 (0.001) | duckdb pass (24 rows); networkx pass (24 rows) |
| 15-ic14v2-cheapest-path | 0.115 | 0.102 (0.015) | - | 0.077 (0.010) | duckdb pass (1 rows, costs); networkx pass (1 rows, costs) |
| 16-bi3-topics-in-a-country | 0.208 | 0.078 (0.016) | unsupported here | - | duckdb pass (6 rows) |
| 17-bi5-active-posters | 0.121 | 0.105 (0.016) | unsupported here | - | duckdb pass (20 rows) |
| 18-bi7-related-topics | 0.109 | 0.114 (0.047) | unsupported here | - | duckdb pass (39 rows) |
| 19-bi9-thread-starters | 0.102 | 0.114 (0.020) | unsupported here | - | duckdb pass (100 rows) |
| 20-bi10-experts | 0.184 | 0.103 (0.019) | unsupported here | - | duckdb pass (100 rows) |
| 21-bi11-friend-triangles | 0.138 | 0.097 (0.016) | unsupported here | - | duckdb pass (1 rows) |
| 22-bi14-international-dialogue | 0.200 | 0.121 (0.027) | unsupported here | - | duckdb pass (10 rows) |
| 23-bi15-paths-through-forums | 0.113 | 0.096 (0.028) | - | - | duckdb pass (1 rows) |
| 24-bi17-information-spread | 0.348 | 0.071 (0.023) | unsupported here | - | duckdb pass (5 rows) |
| 25-bi18-friends-to-suggest | 0.070 | 0.079 (0.013) | unsupported here | - | duckdb pass (20 rows) |
| 26-bi19-path-between-cities | 0.194 | 0.064 (0.020) | - | - | duckdb pass (1 rows) |
| 27-bi20-recruitment | 0.124 | 0.057 (0.016) | - | - | duckdb pass (1 rows) |
| 28-ic14-next-best-paths | 0.095 | - | - | 0.079 (0.007) | networkx pass (5 rows, costs) |
| 29-bi18-by-similarity | 0.073 | 0.078 (0.016) | unsupported here | - | duckdb pass (20 rows) |

DuckPGQ could not be installed on this machine:

```text
IO Error: Failed to download extension "duckpgq" at URL "http://community-extensions.duckdb.org/v2.0.1/linux_amd64/duckpgq.duckdb_extension.gz"

Candidate extensions: "ducklake", "quack", "odbc", "uc_catalog", "autocomplete"
For more info, visit https://duckdb.org/docs/current/extensions/troubleshooting?version=v2.0.1&platform=linux_amd64&extension=duckpgq (ERROR Could not establish connection)
```
