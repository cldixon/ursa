## The standard graphs: web-Google, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/web-Google`: the real files, by `fetch.py` and `prep.py --size web-Google`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T00:25:48Z; total 14.0 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.05 | 0.02 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 3.58 | 2.65 | 0.34 | 0.40 | web-Google true false 875713 5105039 ... |  |
| 02-pagerank-ldbc | ok | 1.09 | 0.81 | 0.06 | 0.18 | 597621 0.000922579443176473 |  |
| 03-pagerank | ok | 3.26 | 3.04 | 0.06 | 0.18 | 597621 0.0009237260740048868 |  |
| 04-weak-components | ok | 0.28 | 0.15 | 0.02 | 0.15 | 2746 855802 0 |  |
| 05-strong-components | ok | 1.04 | 0.81 | 0.05 | 0.17 | 371764 434818 358890 |  |
| 06-triangles | ok | 0.95 | 0.94 | 0.05 | 0.17 | 13391903 0.0552306264884374 |  |
| 07-louvain | ok | 2.51 | 2.05 | 0.11 | 0.24 | 3231 9854 0.9795626443585852 |  |
| 08-bfs | ok | 1.17 | 0.77 | 0.23 | 0.36 | 1 0 1 |  |

<details><summary>Notices</summary>

```
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
