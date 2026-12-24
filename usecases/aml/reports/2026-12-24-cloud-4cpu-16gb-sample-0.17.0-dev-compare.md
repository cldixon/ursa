## Laundering patterns: Ursa, duckdb, networkx, python, duckpgq

- Data: `/home/user/ursa/usecases/aml/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Versions: ursa 0.17.0-dev (e00425e16), duckdb 2.0.1, networkx 3.7, python 3.12.3

Seconds. Ursa: the whole process, file to answer. The others: file to answer, kernel alone in brackets, imports not timed.

| Question | ursa | duckdb | networkx | python | duckpgq | check |
|---|---:|---:|---:|---:|---:|---|
| cycles | 0.568 | 0.361 (0.120) | 28.287 (28.137) | 0.178 (0.073) | **unavailable** | duckdb pass (52 matches); networkx pass (52 matches); python pass (52 matches) |
| scatter_gather | 0.233 | 0.077 (0.038) | **unsupported** | 0.159 (0.067) | **not written** | duckdb pass (8 matches); python pass (8 matches) |
| gather_scatter | 0.197 | 0.071 (0.043) | **unsupported** | 0.122 (0.033) | **not written** | duckdb pass (9 matches); python pass (9 matches) |
| pass_through | 0.208 | 0.051 (0.020) | **unsupported** | 0.109 (0.019) | **not written** | duckdb pass (10 matches); python pass (10 matches) |

duckpgq, cycles:

```text
    sys.exit(main())
             ^^^^^^
  File "/home/user/ursa/usecases/aml/compare/compare.py", line 403, in main
    cell(engine, question, data, a.answer)
  File "/home/user/ursa/usecases/aml/compare/compare.py", line 295, in cell
    con.execute("INSTALL duckpgq FROM community")
_duckdb.IOException: IO Error: Failed to download extension "duckpgq" at URL "http://community-extensions.duckdb.org/v2.0.1/linux_amd64/duckpgq.duckdb_extension.gz"

Candidate extensions: "ducklake", "quack", "odbc", "uc_catalog", "autocomplete"
For more info, visit https://duckdb.org/docs/current/extensions/troubleshooting?version=v2.0.1&platform=linux_amd64&extension=duckpgq (ERROR Could not establish connection)
```
