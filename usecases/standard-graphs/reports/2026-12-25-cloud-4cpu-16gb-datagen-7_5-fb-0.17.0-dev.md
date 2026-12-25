## The standard graphs: datagen-7_5-fb, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/datagen-7_5-fb`: the real files, by `fetch.py` and `prep.py --size datagen-7_5-fb`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T00:24:05Z; total 103.1 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.29 | 0.01 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 10.88 | 11.05 | 2.24 | 2.30 | datagen-7_5-fb false true 633432 6837... |  |
| 02-pagerank-ldbc | ok | 2.95 | 3.89 | 0.30 | 0.92 | 8796093110740 0.00005259031931400364 |  |
| 03-pagerank | ok | 4.33 | 6.00 | 0.30 | 0.92 | 8796093110740 0.00005261658339365396 |  |
| 04-weak-components | ok | 0.49 | 0.64 | 0.01 | 0.64 | 1 633432 0 |  |
| 05-strong-components | ok | 1.16 | 1.64 | 0.03 | 0.65 | 1 633432 0 |  |
| 06-triangles | ok | 13.14 | 19.92 | 0.30 | 0.92 | 124732038 0.029499092304725433 |  |
| 07-louvain | ok | 49.10 | 46.43 | 0.66 | 1.28 | 44 38981 0.49566969415133766 |  |
| 08-bfs | ok | 1.86 | 1.33 | 0.22 | 0.61 | 1 0 1 |  |
| 09-sssp | ok | 18.41 | 17.13 | 2.53 | 3.16 | 1 633432 5.44446 3.3048512025444174 |  |

<details><summary>Notices</summary>

```
01-shape: ursa: building the index for g (68.4M edges)…
01-shape: ursa: built the index for g (68.4M edges) in 6.2 s; stored in /tmp/ursa-standard-graphs-c72g8y06/usecase.ursa (537.3 MiB; about 803.0 MiB if an algorithm adds the reverse adjacency)
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
