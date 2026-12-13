## Airline networks: sample, ursa 0.16.0-dev (2ceba7342-dirty)

- Data: `usecases/airlines/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-12T18:55:48Z; total 1.6 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.04 | 0.02 | 0.00 | 0.05 |  |  |
| 01-busiest-hubs | ok | 0.04 | 0.03 | 0.01 | 0.07 | ATL Atlanta United States 433 0.00487... | pass |
| 02-bridges | ok | 0.27 | 0.83 | 0.01 | 0.07 | CDG Paris France 470 673093.0 | pass |
| 03-fewest-flights | ok | 0.04 | 0.01 | 0.01 | 0.06 | 1 USH Ushuaia EZE Buenos Aires | pass |
| 04-shortest-distance | ok | 0.04 | 0.02 | 0.01 | 0.07 | 1 USH EZE 2350.3 2350.3 | pass |
| 05-denver-stranded | ok | 0.06 | 0.05 | 0.01 | 0.07 | AIA Alliance Municipal Airport Alliance | pass |
| 06-denver-reach | ok | 0.04 | 0.03 | 0.01 | 0.07 | ASE Aspen 2 1 231 147 | pass |
| 07-regions | ok | 0.06 | 0.03 | 0.01 | 0.07 | 694 ATL United States, Canada, Mexico | pass |
| 08-weighted-hubs | ok | 0.06 | 0.04 | 0.01 | 0.07 | 1 ATL Atlanta 1 0.009673922796093089 | pass |
| 09-one-way-routes | ok | 0.06 | 0.03 | 0.01 | 0.07 | (all)  821 37123 | pass |
| 10-network-shape | ok | 0.17 | 0.52 | 0.01 | 0.06 | 3265 37123 7 0.003483 13 3.996 0.4878 | pass |
| 11-hub-and-spoke | ok | 0.06 | 0.06 | 0.01 | 0.07 | FR 2484 176 STN 0.1 | pass |
| 12-single-carrier | ok | 0.10 | 0.20 | 0.01 | 0.07 | CIA Rome 100 100 1.0 | pass |
| 13-country-network | ok | 0.06 | 0.05 | 0.01 | 0.07 | United States 93 0.05483975688936093 ... | pass |
| 14-route-map | ok | 0.45 | 1.39 | 0.01 | 0.06 | AAE 7.809174 36.822201 5.5285053 2.75... |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
