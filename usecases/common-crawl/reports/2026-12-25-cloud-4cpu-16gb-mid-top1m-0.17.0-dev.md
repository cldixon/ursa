## The web graph from Common Crawl: mid, ursa 0.17.0-dev (579b96504)

- Data: `/root/.cache/ursa-usecases/common-crawl/mid`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Size: `mid` is a cut (top1m), not the whole domain graph. Every step under `ulimit -v 4500000`; the machine was shared, so timings are rough
- Started 2026-12-25T00:32:11Z; total 287.3 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.09 | 0.01 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 25.96 | 28.10 | 2.76 | 2.83 | 1000000 93294164 298153 0 476672 1 10... |  |
| 02-pagerank | ok | 31.65 | 31.93 | 0.42 | 1.25 | 1 com.google 0.01764512832597466 2 3 |  |
| 03-pagerank-check | ok | 58.67 | 68.24 | 0.68 | 1.52 | 10 10 8 0.866667 0.115133 0.636508 |  |
| 04-harmonic-check | ok | 20.75 | 52.63 | 0.40 | 0.48 | 10 10 8 0.6 |  |
| 05-communities | ok | 45.79 | 63.48 | 1.06 | 1.90 | 311382 com 0.476 com.googleapis, com.... |  |
| 06-reach | ok | 0.51 | 0.41 | 0.12 | 1.36 | 1 com.googleapis 4381 999999 999999 |  |
| 07-propped-up | ok | 92.03 | 99.10 | 1.57 | 2.78 | (name left out by hand) 33 365731 1959 0.2037 |  |
| 08-home-turf | ok | 3.40 | 3.24 | 0.11 | 0.58 | com 38240963 0.5627 0.4613 |  |
| 09-web-map | ok | 7.99 | 12.19 | 0.81 | 0.99 | com.googleapis 7179.09 919.65 1 29568 1 |  |

<details><summary>Notices</summary>

```
01-shape: ursa: building the index for web (93.3M edges)…
01-shape: ursa: built the index for web (93.3M edges) in 8.9 s; stored in /tmp/ursa-common-crawl-t_ku1qol/usecase.ursa (736.6 MiB; about 1.1 GiB if an algorithm adds the reverse adjacency)
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
