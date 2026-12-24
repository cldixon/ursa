## Product co-purchase: a GENERATED network of 400,113 products, ursa 0.17.0-dev (e00425e16)

- **GENERATED data, not Amazon's**: `generate.py --products 400000`, run through `prep.py --size mid`, to see that the queries hold at the size of the real catalogue. Its answers say nothing about real shoppers.
- Other jobs were running on the machine (load average 6 to 10 on 4 CPUs): read the times as upper bounds.
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T15:03:58Z; total 142.3 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.11 | 0.03 | 0.01 | 0.06 |  |  |
| 01-catalogue | ok | 0.63 | 0.63 | 0.14 | 0.20 | 400113 14932 1925905 385181 65 0.126 ... |  |
| 02-also-bought | ok | 1.76 | 1.98 | 0.30 | 0.39 | 1 268073 Generated Space Opera DVD 26... |  |
| 03-hidden-links | ok | 43.41 | 75.84 | 1.65 | 1.75 | walk, stays near (q=4) 500 182 0.364 ... |  |
| 04-communities | ok | 8.27 | 12.66 | 0.37 | 0.46 | Leiden 0.9913 0.9921 1309 563 0.4294 |  |
| 05-across-shelves | ok | 9.22 | 8.36 | 0.14 | 0.23 | 165 Book / Health, Mind & Body 0.485 ... |  |
| 06-like-with-like | ok | 0.70 | 0.55 | 0.16 | 0.25 | department 0.6106 0.7683 |  |
| 07-shelf-pairs | ok | 0.88 | 0.44 | 0.12 | 0.20 | Book / Science Fiction & Fantasy DVD ... |  |
| 08-bridges | ok | 63.46 | 82.28 | 0.42 | 0.51 | 178178 Generated Programming Book 178... |  |
| 09-features | ok | 4.86 | 4.76 | 0.37 | 0.48 | 400113 |  |
| 10-features-check | ok | 0.22 | 0.11 | 0.06 | 0.13 | Book 221670 221670 0 1.0 4.995 0.1822... |  |
| 11-snapshots | ok | 7.84 | 7.73 | 0.42 | 0.48 | 2003-03-02 400023 1880161 5 4.7 0.136... |  |
| 12-snapshot-links | ok | 0.86 | 0.77 | 0.39 | 0.46 | 2003-03-02 2003-06-01 30.3 1435161 44... |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.

### 03-hidden-links, 04-communities

3,343 communities were planted.

|            method            | hidden | found_in_first_ten | hit_rate |  mrr   |
|------------------------------|-------:|-------------------:|---------:|-------:|
| walk, stays near (q=4)       | 500    | 182                | 0.364    | 0.1344 |
| walk, restarts (0.3)         | 500    | 178                | 0.356    | 0.1389 |
| walk                         | 500    | 175                | 0.35     | 0.1396 |
| Adamic-Adar                  | 500    | 173                | 0.346    | 0.146  |
| two hops (shared neighbours) | 500    | 163                | 0.326    | 0.1436 |
| walk, roams (q=0.25)         | 500    | 154                | 0.308    | 0.1247 |
| Jaccard                      | 500    | 144                | 0.288    | 0.1154 |
| most linked-to               | 500    | 0                  | 0.0      | 0.0    |

|       split        | modularity | coverage | groups | largest | same_shelf |
|--------------------|-----------:|---------:|-------:|--------:|-----------:|
| Leiden             | 0.9913     | 0.9921   | 1309   | 563     | 0.4294     |
| Louvain            | 0.9913     | 0.9921   | 1322   | 759     | 0.4295     |
| Leiden, by density | 0.9842     | 0.9845   | 3343   | 166     | 0.7983     |
| store shelf        | 0.6546     | 0.7068   | 22     | 23952   | 1.0        |
| store department   | 0.3637     | 0.7685   | 4      | 221670  | 0.2162     |

