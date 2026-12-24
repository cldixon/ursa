## Money-laundering patterns on a generated ledger of 1,000,672 transfers

**Generated data, not IBM's.** `generate.py --accounts 100000 --background
1000000`, read by `prep.py --size mid` as if it were HI-Small: the same 51
planted attempts as the sample in a hundred times the background. It shows how
the queries scale, not how they do on a bank's data. `03-does-time-matter` was
left out (it timed out at 200 s in an earlier run). The machine was
shared with other jobs (load average about 8), so times are rough.

- Data: generated, see above
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T15:11:57Z; total 110.9 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.10 | 0.04 | 0.01 | 0.05 |  |  |
| 01-ledger | ok | 0.28 | 0.17 | 0.04 | 0.11 | 100000 990766 2022-09-01 2022-09-30 3... |  |
| 02-cycles | ok | 39.68 | 58.11 | 0.86 | 0.93 | 2 65 5 5 5 0.077 1.0 130 10 |  |
| 04-ring-evidence | ok | 39.81 | 37.22 | 7.25 | 7.32 | 6 2022-09-01T19:44:00 67.3 1101.85 47... |  |
| 05-scatter-gather | ok | 14.36 | 20.14 | 0.80 | 0.87 | 8 8 8 8 1.0 1.0 96 96 |  |
| 06-gather-scatter | ok | 8.67 | 11.54 | 0.50 | 0.56 | 2765 8 8 8 0.003 1.0 29609 99 |  |
| 07-pass-through | ok | 5.33 | 6.78 | 0.21 | 0.28 | 3 6 3 2 2 0.5 1.0 18 9 |  |
| 08-money-trail | ok | 0.28 | 0.19 | 0.03 | 0.14 | 1 2282 214 |  |
| 09-communities | ok | 2.31 | 2.04 | 0.07 | 0.15 | 14 178 10 5.6 17.23 |  |

<details><summary>Notices</summary>

```
04-ring-evidence: ursa: reading about 2.0M rows to build the index for money…
04-ring-evidence: ursa: built the index for money (2.2M edges) in 2.0 s; stored in /tmp/ursa-aml-ee4b0sf8/usecase.ursa (41.3 MiB; about 57.2 MiB if an algorithm adds the reverse adjacency)
07-pass-through: ursa: reading about 2.0M rows to build the index for relay…
07-pass-through: ursa: built the index for relay (1.5K edges) in 1.8 s; stored in /tmp/ursa-aml-ee4b0sf8/usecase.ursa (20.8 MiB; about 28.4 MiB if an algorithm adds the reverse adjacency)
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.

### Answers

`02-cycles`:

| size | found | right | planted | caught | precision | recall | flagged | laundering |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 2 | 65 | 5 | 5 | 5 | 0.077 | 1.0 | 130 | 10 |
| 3 | 52 | 5 | 5 | 5 | 0.096 | 1.0 | 156 | 15 |
| 4 | 53 | 5 | 5 | 5 | 0.094 | 1.0 | 212 | 21 |
| 5 | 24 | 5 | 5 | 5 | 0.208 | 1.0 | 120 | 25 |
| 6 | 19 | 5 | 5 | 5 | 0.263 | 1.0 | 114 | 30 |

`05-scatter-gather`:

| found | right | planted | caught | precision | recall | flagged | laundering |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 8 | 8 | 8 | 8 | 1.0 | 1.0 | 96 | 96 |

`06-gather-scatter`:

| found | right | planted | caught | precision | recall | flagged | laundering |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 2765 | 8 | 8 | 8 | 0.003 | 1.0 | 29609 | 99 |

`07-pass-through`:

| size | found | right | planted | caught | precision | recall | flagged | laundering |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 3 | 6 | 3 | 2 | 2 | 0.5 | 1.0 | 18 | 9 |
| 4 | 3 | 3 | 2 | 2 | 1.0 | 1.0 | 12 | 12 |
| 5 | 2 | 2 | 2 | 2 | 1.0 | 1.0 | 10 | 10 |
| 6 | 2 | 2 | 2 | 2 | 1.0 | 1.0 | 12 | 12 |
| 7 | 1 | 1 | 1 | 1 | 1.0 | 1.0 | 7 | 7 |

`08-money-trail`:

| step | on_paper | in_time |
|---:|---:|---:|
| 1 | 2282 | 214 |
| 2 | 28176 | 421 |
| 3 | 61777 | 942 |
| 4 | 6707 | 1957 |
| 5 | 137 | 3775 |

(`07` shows the first five lengths; the results file keeps no more.)

### Where the time window is written

Rings of four, counted with one `GRAPH_TABLE` pattern, one run each. Both
return 53 (before `ALL_DIFFERENT`, which neither has).

| Window condition | Wall s |
|---|---:|
| Only on the last transfer: `e4.ts <= e1.ts + INTERVAL '72' HOUR` | 23.3 |
| On every transfer after the first | 6.2 |

### Comparison

Time limit 180 s. Seconds. Ursa: the whole process, file to answer. The others: file to answer, kernel alone in brackets, imports not timed.

| Question | ursa | duckdb | networkx | python | check |
|---|---:|---:|---:|---:|---|
| cycles | 36.359 | 30.147 (29.721) | **timeout** | 24.939 (23.910) | duckdb pass (213 matches); python pass (213 matches) |
| scatter_gather | 5.635 | 1.425 (1.101) | **unsupported** | 10.187 (9.578) | duckdb pass (8 matches); python pass (8 matches) |
| gather_scatter | 4.040 | 1.737 (1.426) | **unsupported** | 4.539 (3.831) | duckdb pass (2,765 matches); python pass (2,765 matches) |
| pass_through | 6.600 | 0.726 (0.435) | **unsupported** | 5.927 (5.236) | duckdb pass (15 matches); python pass (15 matches) |
