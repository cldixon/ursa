## The standard graphs: email-Eu-core, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/email-Eu-core`: the real files, by `fetch.py` and `prep.py --size email-Eu-core`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T00:22:49Z; total 2.4 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.12 | 0.01 | 0.00 | 0.05 |  |  |
| 01-shape | ok | 0.39 | 0.02 | 0.01 | 0.07 | email-Eu-core true false 1005 24929 3... |  |
| 02-pagerank-ldbc | ok | 0.29 | 0.01 | 0.00 | 0.06 | 160 0.007495549878289142 |  |
| 03-pagerank | ok | 0.27 | 0.03 | 0.00 | 0.06 | 160 0.007496144537332764 |  |
| 04-weak-components | ok | 0.24 | 0.02 | 0.01 | 0.06 | 20 986 19 |  |
| 05-strong-components | ok | 0.10 | 0.01 | 0.01 | 0.07 | 203 803 202 |  |
| 06-triangles | ok | 0.10 | 0.01 | 0.00 | 0.06 | 105461 0.26739242877040204 |  |
| 07-louvain | ok | 0.12 | 0.03 | 0.01 | 0.07 | 8 261 0.42702978331782493 |  |
| 08-bfs | ok | 0.12 | 0.02 | 0.01 | 0.07 | 1 0 1 |  |
| 10-betweenness | ok | 0.29 | 0.15 | 0.01 | 0.06 | 160 72626.49703228386 |  |

<details><summary>Notices</summary>

```
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
