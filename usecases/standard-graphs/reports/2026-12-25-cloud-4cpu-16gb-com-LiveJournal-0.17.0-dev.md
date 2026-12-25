## The standard graphs: com-LiveJournal, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/com-LiveJournal`: the real files, by `fetch.py` and `prep.py --size com-LiveJournal`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T01:18:31Z; total 103.5 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.07 | 0.00 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 20.92 | 23.29 | 2.52 | 2.58 | com-LiveJournal false false 3997962 6... |  |
| 02-pagerank-ldbc | ok | 5.08 | 6.44 | 0.43 | 1.14 | 9766 0.00018746453130655735 |  |
| 03-pagerank | ok | 15.75 | 22.23 | 0.43 | 1.14 | 9766 0.00018755148467956425 |  |
| 04-weak-components | ok | 0.94 | 1.21 | 0.05 | 0.77 | 1 3997962 0 |  |
| 05-strong-components | ok | 2.36 | 3.60 | 0.12 | 0.84 | 1 3997962 0 |  |
| 06-triangles | ok | 13.07 | 20.63 | 0.43 | 1.14 | 177820130 0.12534996399163606 |  |
| 07-louvain | ok | 40.04 | 62.26 | 0.87 | 1.59 | 2001 596021 0.7565519338819513 |  |
| 08-bfs | ok | 4.97 | 4.00 | 1.78 | 2.25 | 1 0 1 |  |

<details><summary>Notices</summary>

```
01-shape: ursa: building the index for g (69.4M edges)…
01-shape: ursa: built the index for g (69.4M edges) in 4.0 s; stored in /tmp/ursa-standard-graphs-vz7vhe7w/usecase.ursa (628.3 MiB; about 923.4 MiB if an algorithm adds the reverse adjacency)
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
