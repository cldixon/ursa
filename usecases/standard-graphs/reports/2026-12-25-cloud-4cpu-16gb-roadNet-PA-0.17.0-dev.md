## The standard graphs: roadNet-PA, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/roadNet-PA`: the real files, by `fetch.py` and `prep.py --size roadNet-PA`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T00:22:51Z; total 10.0 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.25 | 0.01 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 4.47 | 3.64 | 0.26 | 0.33 | roadNet-PA false false 1088092 308379... |  |
| 02-pagerank-ldbc | ok | 0.31 | 0.31 | 0.07 | 0.17 | 859326 2.726938181318254e-6 |  |
| 03-pagerank | ok | 0.76 | 1.02 | 0.07 | 0.18 | 859326 2.778583087788777e-6 |  |
| 04-weak-components | ok | 0.12 | 0.10 | 0.02 | 0.13 | 206 1087562 0 |  |
| 05-strong-components | ok | 1.23 | 2.04 | 0.07 | 0.19 | 206 1087562 0 |  |
| 06-triangles | ok | 0.27 | 0.22 | 0.05 | 0.16 | 67150 0.05941308892911041 |  |
| 07-louvain | ok | 1.63 | 1.64 | 0.10 | 0.21 | 491 7676 0.9892850851495952 |  |
| 08-bfs | ok | 0.82 | 0.55 | 0.43 | 0.58 | 1 0 1 |  |

<details><summary>Notices</summary>

```
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
