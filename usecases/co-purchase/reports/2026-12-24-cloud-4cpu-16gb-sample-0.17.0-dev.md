## Product co-purchase, customers also bought: sample, ursa 0.17.0-dev (e00425e16)

- Data: `usecases/co-purchase/sample`
- Other jobs were running on the machine: read the times as upper bounds
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T15:15:24Z; total 4.4 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.09 | 0.01 | 0.01 | 0.06 |  |  |
| 01-catalogue | ok | 0.08 | 0.03 | 0.01 | 0.07 | 3004 121 14415 2883 55 0.1272 0.1497 ... | pass |
| 02-also-bought | ok | 0.12 | 0.05 | 0.02 | 0.08 | 1 781 Generated Jazz Music 0781 Music... | pass |
| 03-hidden-links | ok | 2.89 | 3.04 | 0.57 | 0.64 | walk, restarts (0.3) 500 172 0.344 0.... | pass |
| 04-communities | ok | 0.16 | 0.08 | 0.01 | 0.08 | Leiden 0.9422 0.9854 24 164 0.8158 | pass |
| 05-across-shelves | ok | 0.12 | 0.05 | 0.01 | 0.08 | 156 Book / Science Fiction & Fantasy ... | pass |
| 06-like-with-like | ok | 0.07 | 0.01 | 0.01 | 0.07 | department 0.6248 0.7791 | pass |
| 07-shelf-pairs | ok | 0.08 | 0.03 | 0.01 | 0.07 | Book / Health, Mind & Body Video / Fi... | pass |
| 08-bridges | ok | 0.27 | 0.25 | 0.02 | 0.09 | 912 Generated Gardening Book 0912 Boo... | pass |
| 09-features | ok | 0.12 | 0.04 | 0.01 | 0.08 | 3004 | pass |
| 10-features-check | ok | 0.05 | 0.01 | 0.00 | 0.07 | Book 1648 1648 0 1.0 5.034 0.1843 0.7492 | pass |
| 11-snapshots | ok | 0.16 | 0.08 | 0.01 | 0.08 | 2003-03-02 2914 13701 5 4.702 0.1355 ... | pass |
| 12-snapshot-links | ok | 0.07 | 0.04 | 0.01 | 0.07 | 2003-03-02 2003-06-01 29.2 10434 3267... | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
