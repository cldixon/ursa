## Corporate ownership, ultimate parents and sanctions exposure: sample, ursa 0.17.0-dev (e00425e16)

- Data: `usecases/ownership/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T16:18:37Z; total 1.7 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.12 | 0.02 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 0.06 | 0.02 | 0.00 | 0.07 | gleif direct 24 24 19 0 | pass |
| 02-ultimate-parent | ok | 0.10 | 0.04 | 0.01 | 0.07 | lei:TEST00FIXTURE000A502 lei:TEST00FI... | pass |
| 03-check-against-gleif | ok | 0.11 | 0.05 | 0.01 | 0.07 | 1 same ultimate parent 18 1 | pass |
| 04-disagreements | ok | 0.14 | 0.06 | 0.01 | 0.07 | 1 the record names a company part-way... | pass |
| 05-group-size | ok | 0.07 | 0.04 | 0.01 | 0.07 | lei:TEST00FIXTURE000A017 Fixture Comp... | pass |
| 06-cycles | ok | 0.13 | 0.05 | 0.01 | 0.07 | lei:TEST00FIXTURE000D121 3 15 > 16 > ... | pass |
| 07-exposure | ok | 0.07 | 0.03 | 0.01 | 0.07 | held by a sanctioned party 1 3 | pass |
| 08-exposed-entities | ok | 0.08 | 0.04 | 0.01 | 0.07 | gb:ZZ000020 lei:TEST00FIXTURE000F061 1 | pass |
| 09-exposure-paths | ok | 0.09 | 0.04 | 0.01 | 0.07 | 0 0 lei:TEST00FIXTURE000F449 lei:TEST... | pass |
| 10-chokepoints | ok | 0.09 | 0.03 | 0.01 | 0.07 | lei:TEST00FIXTURE000F352 | pass |
| 11-hidden-groups | ok | 0.08 | 0.03 | 0.01 | 0.07 | lei:TEST00FIXTURE000J038 3 5 | pass |
| 12-who-joins-them | ok | 0.09 | 0.03 | 0.01 | 0.07 | person:14c9eacdf808058c person 3 50.0 | pass |
| 13-disagreeing-tops | ok | 0.17 | 0.08 | 0.01 | 0.07 | lei:TEST00FIXTURE000B084 Fixture Comp... | pass |
| 14-levels | ok | 0.10 | 0.04 | 0.01 | 0.07 | 1 10 8 | pass |
| 15-why-no-parent | ok | 0.08 | 0.03 | 0.01 | 0.07 | gives a direct parent 24 21 | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
