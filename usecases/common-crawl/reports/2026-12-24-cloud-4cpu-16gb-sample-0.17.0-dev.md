## The web graph from Common Crawl: sample, ursa 0.17.0-dev (e00425e16)

- Data: `usecases/common-crawl/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T14:45:09Z; total 1.3 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.09 | 0.02 | 0.00 | 0.05 |  |  |
| 01-shape | ok | 0.09 | 0.04 | 0.01 | 0.07 | 3227 30382 1897 48 688 59 3144 1940 1143 | pass |
| 02-pagerank | ok | 0.07 | 0.03 | 0.01 | 0.07 | 1 invalid.farm-target 0.0133417345496... | pass |
| 03-pagerank-check | ok | 0.09 | 0.04 | 0.01 | 0.08 | 10 10 10 1.0 0.0 0.0 | pass |
| 04-harmonic-check | ok | 0.10 | 0.02 | 0.01 | 0.07 | 10 10 9 1.0 | pass |
| 05-communities | ok | 0.17 | 0.07 | 0.01 | 0.08 | 408 example 0.998 example.books-213, ... | pass |
| 06-reach | ok | 0.07 | 0.02 | 0.01 | 0.07 | 1 example.platform-0 9 91 610 | pass |
| 07-propped-up | ok | 0.19 | 0.05 | 0.01 | 0.07 | invalid.farm-target 1 3005 120 0.0 | pass |
| 08-home-turf | ok | 0.07 | 0.02 | 0.01 | 0.07 | example 16296 0.8826 0.5633 | pass |
| 09-web-map | ok | 0.32 | 0.19 | 0.01 | 0.07 | example.platform-0 -15.17 2.08 0 206 1 |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
