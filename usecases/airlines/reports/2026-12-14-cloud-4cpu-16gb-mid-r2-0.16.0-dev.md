## Airline networks: mid, ursa 0.16.0-dev (97c1ff17b)

- Data: `https://data.ursagraph.dev/usecases/airlines/v1/mid`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-14T03:50:36Z; total 42.1 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 1.85 | 0.03 | 0.01 | 0.05 |  |  |
| 01-busiest-hubs | ok | 2.56 | 0.07 | 0.01 | 0.07 | DEN Denver, CO United States 438 0.01... |  |
| 02-bridges | ok | 2.62 | 0.09 | 0.01 | 0.07 | ANC Anchorage, AK United States 141 1... |  |
| 03-fewest-flights | ok | 2.46 | 0.04 | 0.01 | 0.06 |  |  |
| 04-shortest-distance | ok | 2.98 | 0.05 | 0.01 | 0.07 |  |  |
| 05-denver-stranded | ok | 3.50 | 0.04 | 0.01 | 0.07 | AIA Alliance Municipal Airport Allian... |  |
| 06-denver-reach | ok | 2.71 | 0.04 | 0.01 | 0.07 | ASE Aspen, CO 17 16 374 348 |  |
| 07-regions | ok | 3.38 | 0.06 | 0.01 | 0.07 | 191 ANC United States |  |
| 08-weighted-hubs | ok | 2.76 | 0.09 | 0.01 | 0.07 | 1 ORD Chicago, IL 3 0.01975396888001425 |  |
| 09-one-way-routes | ok | 3.21 | 0.07 | 0.01 | 0.07 | (all)  3814 15382 |  |
| 10-network-shape | ok | 2.33 | 0.04 | 0.01 | 0.06 | 735 15382 4 0.028512 9 3.1298 0.6163 |  |
| 11-hub-and-spoke | ok | 2.29 | 0.06 | 0.01 | 0.08 | WN 3574 128 DEN 0.054 |  |
| 12-single-carrier | ok | 2.17 | 0.05 | 0.01 | 0.07 | PGD Punta Gorda, FL 110 110 1.0 |  |
| 13-country-network | ok | 3.18 | 0.06 | 0.01 | 0.07 | United States 4 0.3867268957738306 16.0 |  |
| 14-route-map | ok | 2.13 | 0.35 | 0.01 | 0.07 | 06A   -109.244934 112.80934 |  |
| 15-worst-closure | ok | 1.97 | 0.02 | 0.01 | 0.07 | ANC Anchorage, AK United States 5 15 |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
