## Social network pattern queries on LDBC's data sets: mid, ursa 0.17.0-dev (579b96504)

Scale factor 1, not the scale factor 10 that the size `mid` stands for. Times are rough: a shared machine, one run each, every process under a 4.5 GB address-space limit. This is not an LDBC benchmark result: nothing was audited.

- Data: `~/.cache/ursa-usecases/ldbc-snb/sf1`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-25T00:54:15Z; total 57.1 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.12 | 0.09 | 0.01 | 0.06 |  |  |
| 01-ic1-friends-by-name | ok | 0.45 | 0.47 | 0.18 | 0.25 | 2199023256467 Ahmad 2 1982-03-08 2010... |  |
| 02-ic2-recent-messages-by-friends | ok | 1.06 | 1.43 | 0.38 | 0.45 | 28587302326380 Sam Carter 23364646123... |  |
| 03-ic3-friends-in-two-countries | ok | 1.44 | 1.45 | 0.43 | 0.53 | 4398046519825 Ahmad Rafiq Akbar 4 4 8 |  |
| 04-ic4-new-topics | ok | 0.78 | 0.80 | 0.27 | 0.33 | Rick_Springfield 161 |  |
| 05-ic5-new-groups | ok | 2.17 | 2.56 | 0.56 | 0.65 | 962072736431 Group for Augustine_of_H... |  |
| 06-ic6-tags-together | ok | 1.02 | 1.49 | 0.50 | 0.57 | John_F._Kennedy 66 |  |
| 07-ic7-recent-likers | ok | 9.20 | 9.09 | 0.68 | 0.74 | 21990232559659 Baruch Dego 2012-11-25... |  |
| 08-ic8-recent-replies | ok | 1.89 | 2.23 | 0.37 | 0.44 | 2199023256462 Emperor of Brazil Dom P... |  |
| 09-ic9-recent-messages-by-circle | ok | 1.05 | 1.41 | 0.41 | 0.48 | 13194139540435 Alexei Basov 233646682... |  |
| 10-ic10-friend-recommendation | ok | 1.01 | 1.28 | 0.26 | 0.33 | 2199023256381 Asha-Rose Mtengeti Boma... |  |
| 11-ic11-job-referral | ok | 0.10 | 0.06 | 0.01 | 0.08 | 2199023263342 Arjun Khan MDLR_Airline... |  |
| 12-ic12-expert-search | ok | 1.61 | 2.17 | 0.46 | 0.52 | 21990232559659 Baruch Dego Abbasid_Ca... |  |
| 13-ic13-shortest-path | ok | 0.08 | 0.04 | 0.01 | 0.07 | 3 |  |
| 14-ic14-trusted-paths | ok | 2.21 | 2.57 | 0.63 | 0.70 | 4398046514865;28587302326380;21990232... |  |
| 15-ic14v2-cheapest-path | ok | 0.74 | 1.12 | 0.24 | 0.31 | 4398046514865;3470;6575;1539316279530... |  |
| 16-bi3-topics-in-a-country | ok | 5.07 | 6.88 | 0.77 | 0.84 | 274877932867 Wall of Abhishek Sharma ... |  |
| 17-bi5-active-posters | ok | 2.10 | 2.93 | 0.55 | 0.62 | 8796093023472 2 176 1 1765 |  |
| 18-bi7-related-topics | ok | 0.66 | 1.05 | 0.14 | 0.21 | Humayun 10 |  |
| 19-bi9-thread-starters | ok | 5.75 | 7.04 | 1.00 | 1.16 | 8796093032299 Robert Brown 144 2001 |  |
| 20-bi10-experts | ok | 1.29 | 1.75 | 0.35 | 0.42 | 2199023257601 Ralph_Vaughan_Williams 3 |  |
| 21-bi11-friend-triangles | ok | 2.02 | 1.56 | 0.95 | 1.01 | 718 |  |
| 22-bi14-international-dialogue | ok | 4.59 | 7.05 | 1.23 | 1.30 | 2199023266161 2199023259897 Cavite_Ci... |  |
| 23-bi15-paths-through-forums | ok | 3.16 | 4.10 | 0.49 | 0.57 | 4.0 |  |
| 24-bi17-information-spread | ok | 5.95 | 7.75 | 0.58 | 0.74 | 15393162792105 2 |  |
| 25-bi18-friends-to-suggest | ok | 0.36 | 0.29 | 0.14 | 0.21 | 2199023256539 24189255821523 31 |  |
| 26-bi19-path-between-cities | ok | 0.46 | 0.31 | 0.02 | 0.09 | 24189255818627 26388279072272 39 |  |
| 27-bi20-recruitment | ok | 0.22 | 0.11 | 0.02 | 0.08 | 24189255819104 3 |  |
| 28-ic14-next-best-paths | ok | 0.10 | 0.07 | 0.01 | 0.08 | 1 4398046514865;3470;6575;15393162795... |  |
| 29-bi18-by-similarity | ok | 0.23 | 0.14 | 0.03 | 0.10 | 2199023256539 24189255821523 31 |  |

<details><summary>Notices</summary>

```
23-bi15-paths-through-forums: ursa: building the index for forum_trust…
23-bi15-paths-through-forums: ursa: built the index for forum_trust (346.0K edges) in 3.1 s; stored in /tmp/ursa-ldbc-snb-1r25_bys/usecase.ursa (2.9 MiB; about 4.3 MiB if an algorithm adds the reverse adjacency)
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
