## Airline networks: mid, ursa 0.16.0-dev (97c1ff17b)

- Data: `/tmp/ucache2/mid`
- Host: Linux-6.18.44-fc-v1607-x86_64-with-glibc2.39, 4 CPUs, 16.87 GB
- Started 2026-12-14T03:28:24Z; total 1.0 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.04 | 0.02 | 0.00 | 0.05 |  |  |
| 01-busiest-hubs | ok | 0.04 | 0.05 | 0.01 | 0.07 | DEN Denver, CO United States 427 0.01... |  |
| 02-bridges | ok | 0.04 | 0.06 | 0.01 | 0.07 | ANC Anchorage, AK United States 133 1... |  |
| 03-fewest-flights | ok | 0.04 | 0.01 | 0.01 | 0.06 |  |  |
| 04-shortest-distance | ok | 0.04 | 0.02 | 0.01 | 0.07 |  |  |
| 05-denver-stranded | ok | 0.06 | 0.03 | 0.01 | 0.07 | AIA Alliance Municipal Airport Allian... |  |
| 06-denver-reach | ok | 0.04 | 0.03 | 0.00 | 0.07 | ASE Aspen, CO 17 16 369 341 |  |
| 07-regions | ok | 0.06 | 0.05 | 0.01 | 0.07 | 171 DEN United States, American Samoa |  |
| 08-weighted-hubs | ok | 0.06 | 0.05 | 0.01 | 0.07 | 1 ORD Chicago, IL 3 0.020875145783422585 |  |
| 09-one-way-routes | ok | 0.06 | 0.04 | 0.01 | 0.07 | (all)  3296 14314 |  |
| 10-network-shape | ok | 0.04 | 0.04 | 0.01 | 0.06 | 721 14314 5 0.027574 8 3.1362 0.6103 |  |
| 11-hub-and-spoke | ok | 0.06 | 0.05 | 0.01 | 0.07 | WN 3278 123 DEN 0.058 |  |
| 12-single-carrier | ok | 0.06 | 0.04 | 0.01 | 0.07 | PGD Punta Gorda, FL 107 107 1.0 |  |
| 13-country-network | ok | 0.06 | 0.04 | 0.01 | 0.07 | United States 4 0.3856312556724792 16.0 |  |
| 14-route-map | ok | 0.14 | 0.31 | 0.01 | 0.06 | 06A   60.499718 149.0339 |  |
| 15-worst-closure | ok | 0.04 | 0.02 | 0.00 | 0.06 | ANC Anchorage, AK United States 5 15 |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
