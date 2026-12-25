## An organisation's email: sample, ursa 0.17.0-dev (2e07b4b93)

- Data: `usecases/email/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-25T00:39:31Z; total 6.5 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.14 | 0.06 | 0.01 | 0.06 |  |  |
| 01-shape | ok | 0.10 | 0.05 | 0.01 | 0.08 | departments 6 | pass |
| 02-like-with-like | ok | 0.07 | 0.04 | 0.01 | 0.07 | 929 1259 0.7379 0.1924 0.6754 | pass |
| 03-department-pairs | ok | 0.08 | 0.03 | 0.01 | 0.07 | 2 4 24 17 22 0.51 | pass |
| 04-brokers | ok | 0.08 | 0.03 | 0.01 | 0.07 | 1 115 0.0481 28.0 0.933 60 6 1884.2 2 1 | pass |
| 05-broker-agreement | ok | 0.11 | 0.06 | 0.01 | 0.08 | constraint 0.777 37 | pass |
| 06-broker-roles | ok | 0.10 | 0.04 | 0.01 | 0.08 | coordinator: all three in one departm... | pass |
| 07-conversation | ok | 1.81 | 1.98 | 0.04 | 0.11 | cycles of three 1145.0 20 591.45 560.... | pass |
| 08-triples | ok | 0.20 | 0.09 | 0.02 | 0.08 | 021C 0 2 1 560 9189.45 0.06 | pass |
| 09-news-from-one | ok | 0.21 | 0.14 | 0.02 | 0.09 | 0.0 0.0 123 119 11.5 21.4 38.8 6 7 3.45 | pass |
| 10-news-from-anyone | ok | 0.71 | 0.38 | 0.01 | 0.08 | 14400 13590 0.9438 2.53 4.88 8 14 0.8... | pass |
| 11-cut-off-by-time | ok | 0.74 | 0.41 | 0.01 | 0.08 | 41 3 1 0.3333 1 40.0 40.0 | pass |
| 12-the-last-to-hear | ok | 0.14 | 0.06 | 0.01 | 0.08 | 1 3.05 3.05 2 | pass |
| 13-who-to-tell-first | ok | 1.05 | 0.97 | 0.02 | 0.09 | 0.01 chosen by simulation at 1% 12.0 ... | pass |
| 14-spread-control | ok | 0.09 | 0.04 | 0.01 | 0.07 | 124 124 0 0 1.0 | pass |
| 15-communities | ok | 0.27 | 0.17 | 0.02 | 0.09 | Leiden 9 0.562 0.7395 0.8695 0.9683 | pass |
| 16-departments-found | ok | 0.08 | 0.04 | 0.01 | 0.08 | 0 27 5 12 0.44 12 1.0 | pass |
| 17-inside-departments | ok | 0.33 | 0.21 | 0.02 | 0.08 | 1 27 658 0.746 0.494 702 1.0 1.0 10.7 | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
