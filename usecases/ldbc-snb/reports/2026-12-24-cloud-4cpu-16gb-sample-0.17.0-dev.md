## Social network pattern queries on LDBC's data sets: sample, ursa 0.17.0-dev (e00425e16)

- Data: `usecases/ldbc-snb/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T15:02:08Z; total 4.7 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.26 | 0.06 | 0.01 | 0.05 |  |  |
| 01-ic1-friends-by-name | ok | 0.15 | 0.07 | 0.01 | 0.08 | 8796093022220 Alonso 2 1987-09-18 201... | pass |
| 02-ic2-recent-messages-by-friends | ok | 0.14 | 0.04 | 0.01 | 0.07 | 94 K. Sen 274877909135 ok 2010-10-13T... | pass |
| 03-ic3-friends-in-two-countries | ok | 0.17 | 0.05 | 0.01 | 0.08 | 2199023255711 David Alonso 1 1 2 | pass |
| 04-ic4-new-topics | ok | 0.18 | 0.06 | 0.02 | 0.08 | George_Frideric_Handel 1 | pass |
| 05-ic5-new-groups | ok | 0.16 | 0.05 | 0.01 | 0.08 | 137438954228 Group for Laurence_Olivi... | pass |
| 06-ic6-tags-together | ok | 0.10 | 0.04 | 0.01 | 0.08 | Al_Pacino 1 | pass |
| 07-ic7-recent-likers | ok | 0.18 | 0.05 | 0.01 | 0.07 | 8796093022390 Abdullah Koksal 2010-10... | pass |
| 08-ic8-recent-replies | ok | 0.13 | 0.05 | 0.01 | 0.07 | 2199023255574 Ken Yamada 2010-11-13T0... | pass |
| 09-ic9-recent-messages-by-circle | ok | 0.11 | 0.05 | 0.01 | 0.07 | 8796093022452 Patricia Alvarez 343597... | pass |
| 10-ic10-friend-recommendation | ok | 0.13 | 0.07 | 0.01 | 0.08 | 4398046511151 Tissa Perera 0 male Nug... | pass |
| 11-ic11-job-referral | ok | 0.09 | 0.04 | 0.01 | 0.07 | 8796093022238 Joakim Larsson Scandjet... | pass |
| 12-ic12-expert-search | ok | 0.13 | 0.06 | 0.01 | 0.08 | 94 K. Sen Augustus;Genghis_Khan;Mahmu... | pass |
| 13-ic13-shortest-path | ok | 0.10 | 0.04 | 0.01 | 0.07 | 2 | pass |
| 14-ic14-trusted-paths | ok | 0.15 | 0.06 | 0.01 | 0.08 | 2199023255787;4398046511333;659706976... | pass |
| 15-ic14v2-cheapest-path | ok | 0.15 | 0.06 | 0.01 | 0.07 | 2199023255787;4398046511333;659706976... | pass |
| 16-bi3-topics-in-a-country | ok | 0.23 | 0.12 | 0.02 | 0.09 | 137438953810 Wall of Arjun Kumar 2010... | pass |
| 17-bi5-active-posters | ok | 0.15 | 0.07 | 0.01 | 0.07 | 6597069766759 1 29 1 293 | pass |
| 18-bi7-related-topics | ok | 0.13 | 0.06 | 0.01 | 0.07 | John_Ford 3 | pass |
| 19-bi9-thread-starters | ok | 0.15 | 0.08 | 0.01 | 0.08 | 4398046511232 Aditya Khan 64 64 | pass |
| 20-bi10-experts | ok | 0.15 | 0.09 | 0.01 | 0.08 | 2199023255713 Barack_Obama 2 | pass |
| 21-bi11-friend-triangles | ok | 0.13 | 0.08 | 0.01 | 0.07 | 25 | pass |
| 22-bi14-international-dialogue | ok | 0.22 | 0.12 | 0.01 | 0.08 | 4398046511327 96 Anantapur_district 11 | pass |
| 23-bi15-paths-through-forums | ok | 0.11 | 0.06 | 0.01 | 0.07 | 0.7678571428571428 | pass |
| 24-bi17-information-spread | ok | 0.26 | 0.14 | 0.06 | 0.12 | 143 1 | pass |
| 25-bi18-friends-to-suggest | ok | 0.13 | 0.06 | 0.01 | 0.07 | 2199023255629 4398046511146 8 | pass |
| 26-bi19-path-between-cities | ok | 0.20 | 0.10 | 0.01 | 0.07 | 6597069766747 2199023255779 77 | pass |
| 27-bi20-recruitment | ok | 0.15 | 0.07 | 0.01 | 0.08 | 8796093022379 5 | pass |
| 28-ic14-next-best-paths | ok | 0.14 | 0.06 | 0.01 | 0.07 | 1 2199023255787;4398046511333;6597069... | pass |
| 29-bi18-by-similarity | ok | 0.14 | 0.05 | 0.01 | 0.07 | 2199023255629 4398046511146 8 | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.
