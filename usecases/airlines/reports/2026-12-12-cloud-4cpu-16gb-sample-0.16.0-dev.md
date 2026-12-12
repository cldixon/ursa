## Airline networks: sample, ursa 0.16.0-dev (2ceba7342-dirty)

- Data: `usecases/airlines/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-12T18:14:53Z; total 1.1 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.04 | 0.01 | 0.00 | 0.05 |  |  |
| 01-busiest-hubs | ok | 0.04 | 0.02 | 0.01 | 0.07 | ATL Atlanta United States 433 0.00487... | pass |
| 02-bridges | ok | 0.25 | 0.79 | 0.01 | 0.07 | CDG Paris France 470 673093.0 | pass |
| 03-fewest-flights | ok | 0.04 | 0.02 | 0.01 | 0.07 | 1 USH Ushuaia EZE Buenos Aires | pass |
| 04-shortest-distance | ok | 0.04 | 0.01 | 0.01 | 0.08 | 1 USH EZE 2350.3 2350.3 | pass |
| 05-denver-stranded | ok | 0.06 | 0.03 | 0.01 | 0.08 | AIA Alliance Municipal Airport Alliance | pass |
| 06-denver-reach | ok | 0.04 | 0.02 | 0.01 | 0.07 | ASE Aspen 2 1 231 147 | pass |
| 07-regions | ok | 0.06 | 0.04 | 0.01 | 0.08 | 694 ATL United States, Canada, Mexico | pass |
| 08-route-map | ok | 0.45 | 1.37 | 0.01 | 0.07 | AAE 7.809174 36.822201 5.5285053 2.75... |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
