## Zachary's karate club: sample, ursa 0.16.0-dev (3ac6b1d92)

- Data: `usecases/karate/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-13T19:20:22Z; total 0.1 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.02 | 0.01 | 0.00 | 0.05 |  |  |
| 01-leaders | ok | 0.02 | 0.01 | 0.00 | 0.07 | 33 Officer 17 0.10091918232295749 | pass |
| 02-the-split | ok | 0.02 | 0.00 | 0.00 | 0.07 | 0 11 11 0 | pass |
| 03-brokers | ok | 0.02 | 0.01 | 0.00 | 0.07 | 0 Mr. Hi 231.0714 true 3 6 | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
