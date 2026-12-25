## The standard graphs: cit-Patents, ursa 0.17.0-dev (579b96504)

- Data: `<cache>/cit-Patents`: the real files, by `fetch.py` and `prep.py --size cit-Patents`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Other jobs shared this machine, and each process had 4.5 GB of address space (`ulimit -v 4500000`): the times are rough, and not claims.
- Started 2026-12-25T00:23:18Z; total 46.6 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.29 | 0.02 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 17.77 | 14.77 | 0.84 | 0.91 | cit-Patents true false 3774768 165189... |  |
| 02-pagerank-ldbc | ok | 1.44 | 2.71 | 0.22 | 0.51 | 4237224 0.00008717378540018456 |  |
| 03-pagerank | ok | 1.95 | 3.55 | 0.22 | 0.51 | 4237224 0.00008716654420036713 |  |
| 04-weak-components | ok | 0.47 | 0.68 | 0.05 | 0.34 | 3627 3764117 0 |  |
| 05-strong-components | ok | 1.17 | 1.92 | 0.32 | 0.62 | 3774768 1 3774768 |  |
| 06-triangles | ok | 2.92 | 6.04 | 0.19 | 0.47 | 7515023 0.06714212736932473 |  |
| 07-louvain | ok | 19.92 | 43.01 | 0.46 | 0.75 | 3696 303981 0.811055736288034 |  |
| 08-bfs | ok | 0.39 | 0.11 | 0.06 | 0.29 | 1 0 1 |  |

<details><summary>Notices</summary>

```
01-shape: ursa: degree() followed out-edges, the default direction, and no edge of g is stored both ways; if its edges are undirected, pass direction => 'both'
02-pagerank-ldbc: ursa: pagerank() followed out-edges, the default direction, and no edge of g is stored both ways; if its edges are undirected, pass direction => 'both'
02-pagerank-ldbc: ursa: pagerank() did not converge in 10 iterations (max_iter => 10), so its scores are approximate; pass a larger max_iter, such as max_iter => 100
03-pagerank: ursa: pagerank() followed out-edges, the default direction, and no edge of g is stored both ways; if its edges are undirected, pass direction => 'both'
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
