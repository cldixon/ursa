## Money-laundering rings in transfer data: sample, ursa 0.17.0-dev (e00425e16)

- Data: `usecases/aml/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T15:05:28Z; total 3.2 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.11 | 0.02 | 0.00 | 0.05 |  |  |
| 01-ledger | ok | 0.07 | 0.02 | 0.01 | 0.07 | 1996 10566 2022-09-01 2022-09-30 341 ... | pass |
| 02-cycles | ok | 0.48 | 0.24 | 0.04 | 0.10 | 2 25 5 5 5 0.2 1.0 50 10 | pass |
| 03-does-time-matter | ok | 1.28 | 1.05 | 0.03 | 0.09 | 2 87 87 25 | pass |
| 04-ring-evidence | ok | 0.33 | 0.14 | 0.03 | 0.10 | 6 2022-09-15T00:48:00 57.5 20706.33 1... | pass |
| 05-scatter-gather | ok | 0.25 | 0.14 | 0.03 | 0.09 | 8 8 8 8 1.0 1.0 96 96 | pass |
| 06-gather-scatter | ok | 0.20 | 0.14 | 0.02 | 0.09 | 9 8 8 8 0.889 1.0 107 94 | pass |
| 07-pass-through | ok | 0.17 | 0.07 | 0.02 | 0.08 | 3 2 2 2 2 1.0 1.0 6 6 | pass |
| 08-money-trail | ok | 0.09 | 0.03 | 0.01 | 0.07 | 1 636 116 | pass |
| 09-communities | ok | 0.09 | 0.03 | 0.01 | 0.07 | 10 156 38 24.4 1.58 | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
