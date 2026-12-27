## The standard graphs: wiki-Talk, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/wiki-Talk`: the real files, by `fetch.py` and `prep.py --size wiki-Talk`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T00:23:01Z; total 16.6 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.35 | 0.01 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 8.63 | 7.68 | 0.48 | 0.55 | wiki-Talk true false 2394385 5021410 ... |  |
| 02-pagerank-ldbc | ok | 0.71 | 0.79 | 0.13 | 0.29 | 33 0.00025539210720152973 |  |
| 03-pagerank | ok | 1.29 | 2.19 | 0.13 | 0.29 | 33 0.00025541066380167885 |  |
| 04-weak-components | ok | 0.14 | 0.22 | 0.02 | 0.20 | 2555 2388953 0 |  |
| 05-strong-components | ok | 0.53 | 0.58 | 0.21 | 0.37 | 2281879 111881 2281311 |  |
| 06-triangles | ok | 0.76 | 1.14 | 0.09 | 0.25 | 9203519 0.0021924411673549167 |  |
| 07-louvain | ok | 2.68 | 3.10 | 0.22 | 0.38 | 2744 269303 0.5651290155628904 |  |
| 08-bfs | ok | 1.08 | 0.81 | 0.71 | 0.86 | 1 0 1 |  |

<details><summary>Notices</summary>

```
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
