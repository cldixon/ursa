## The standard graphs: ca-GrQc, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/ca-GrQc`: the real files, by `fetch.py` and `prep.py --size ca-GrQc`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T00:22:46Z; total 2.1 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.10 | 0.01 | 0.00 | 0.05 |  |  |
| 01-shape | ok | 0.35 | 0.03 | 0.01 | 0.07 | ca-GrQc false false 5242 28968 81 81 1 1 |  |
| 02-pagerank-ldbc | ok | 0.09 | 0.02 | 0.00 | 0.06 | 14265 0.0014522066600279378 |  |
| 03-pagerank | ok | 0.16 | 0.03 | 0.00 | 0.06 | 14265 0.0014431246263292344 |  |
| 04-weak-components | ok | 0.15 | 0.01 | 0.01 | 0.07 | 355 4158 1 |  |
| 05-strong-components | ok | 0.12 | 0.02 | 0.01 | 0.07 | 355 4158 1 |  |
| 06-triangles | ok | 0.12 | 0.01 | 0.00 | 0.06 | 48260 0.6298424741263426 |  |
| 07-louvain | ok | 0.22 | 0.03 | 0.01 | 0.07 | 391 306 0.8614605930142534 |  |
| 08-bfs | ok | 0.12 | 0.03 | 0.01 | 0.07 | 1 0 1 |  |
| 10-betweenness | ok | 0.64 | 1.32 | 0.01 | 0.06 | 13801 1016870.7080220599 |  |

<details><summary>Notices</summary>

```
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
