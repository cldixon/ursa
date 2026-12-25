## Bluesky, a network growing up: sample, ursa 0.17.0-dev (3178872af)

- Data: `usecases/bluesky/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-25T03:08:05Z; total 1.3 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.04 | 0.02 | 0.00 | 0.06 |  |  |
| 01-growth | ok | 0.08 | 0.04 | 0.02 | 0.08 | 2023-09-01 1767 6853 3.88 0.157 | pass |
| 02-communities-by-cut | ok | 0.10 | 0.10 | 0.01 | 0.08 | 2023-09-01 1 648 0 first cut   | pass |
| 03-leiden-or-louvain | ok | 0.24 | 0.30 | 0.02 | 0.09 | 2023-09-01 leiden 0.4967 0.8147 68 648 | pass |
| 04-reach | ok | 0.06 | 0.03 | 0.01 | 0.08 | 1 most followed followers 388 388 109... | pass |
| 05-returned-follows | ok | 0.06 | 0.06 | 0.01 | 0.08 | 43497 27590 13795 15907 0.634297 0.63... | pass |
| 06-who-follows-back | ok | 0.06 | 0.04 | 0.02 | 0.08 | 0 98 98 0 0.0  | pass |
| 07-triads | ok | 0.06 | 0.04 | 0.01 | 0.08 | 021C 99036 1197332 0.083 | pass |
| 08-bridges | ok | 0.12 | 0.23 | 0.01 | 0.09 | 25003023 4 1 108 0.537 21098.0 32 | pass |
| 09-dense-core | ok | 0.10 | 0.11 | 0.01 | 0.08 | k-core 19 20 380 1.0 1.0 1 | pass |
| 10-follow-or-engage | ok | 0.20 | 0.23 | 0.02 | 0.09 | 1 200 200 1.0 1 0.9049 | pass |
| 11-engagement-kinds | ok | 0.08 | 0.04 | 0.01 | 0.08 | like 7159 6869 0.0443 0.9651 | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
