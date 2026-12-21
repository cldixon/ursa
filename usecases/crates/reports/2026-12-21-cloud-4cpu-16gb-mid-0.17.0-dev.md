## Supply-chain blast radius on crates.io: mid, ursa 0.17.0-dev (0e4726f12)

- Data: `<cache>/mid` (crates.io index at 2129856, advisory-db at 6fe4086, db dump of 2026-12-21T02:00:18Z)
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-21T12:19:00Z; total 8.4 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.04 | 0.01 | 0.01 | 0.05 |  |  |
| 01-ecosystem | ok | 0.29 | 0.40 | 0.19 | 0.26 | 418236 409212 2886665 2552048 64681 2... |  |
| 02-load-bearing | ok | 1.06 | 2.54 | 0.30 | 0.43 | proc-macro2 1.0.107 0.053623512765028... |  |
| 03-blast-radius | ok | 0.27 | 0.48 | 0.05 | 0.19 | 1 123689 117207 811 779 |  |
| 04-widest-advisories | ok | 0.23 | 0.42 | 0.07 | 0.16 | RUSTSEC-2026-0620 curve25519-dalek 20... |  |
| 05-held-back | ok | 0.12 | 0.12 | 0.04 | 0.10 | older release line (^) 55729 15412 463 |  |
| 06-path-to-advisory | ok | 0.35 | 0.54 | 0.06 | 0.21 | 1 reifydb-core 0.10.6 reifydb-value ^... |  |
| 07-unmaintained | ok | 0.78 | 1.97 | 0.06 | 0.19 | chrono 0.4.46 RUSTSEC-2026-0543 2026-... |  |
| 08-stale-load-bearing | ok | 0.45 | 1.07 | 0.07 | 0.18 | hex 0.4.3 2021-03-03 14750 0.00095806... |  |
| 09-communities | ok | 2.08 | 3.81 | 0.12 | 0.22 | 73438 serde_json, thiserror, tokio |  |
| 10-chokepoints | ok | 1.82 | 5.57 | 0.09 | 0.25 | reqwest 0.13.5 1521742.0 33521 |  |
| 11-abandonment-risk | ok | 0.90 | 2.10 | 0.18 | 0.33 | proc-macro2 1.0.107 2026-07-19 224701... |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.

## Answers (mid)

Every row of every query's answer, from `answers.py`.

### 01-ecosystem

| crates | live_crates | edges | required_edges | depend_on_nothing | nothing_depends_on | largest_component | largest_component_pct |
|---|---|---|---|---|---|---|---|
| 418236 | 409212 | 2886665 | 2552048 | 64681 | 230912 | 363378 | 99.0 |

### 02-load-bearing

| name | version | pagerank | dependents | transitive |
|---|---|---|---|---|
| proc-macro2 | 1.0.107 | 0.05362351276502875 | 17735 | 279648 |
| unicode-ident | 1.0.27 | 0.052531795709641935 | 310 | 279902 |
| serde | 1.0.230 | 0.03389650758207126 | 152136 | 196242 |
| serde_derive | 1.0.230 | 0.03317469176961065 | 5902 | 197330 |
| quote | 1.0.47 | 0.029311387505765552 | 19483 | 279081 |
| syn | 3.0.10 | 0.022829682958687463 | 20164 | 278243 |
| serde_core | 1.0.230 | 0.020996628773101426 | 283 | 197324 |
| rustc-std-workspace-core | 1.0.1 | 0.014885387759090322 | 93 | 0 |
| serde_json | 1.0.157 | 0.012532103344899924 | 123689 | 155592 |
| thiserror | 2.0.21 | 0.01030322287148314 | 88102 | 175288 |
| libc | 0.2.192 | 0.008860796392123801 | 20819 | 187728 |
| thiserror-impl | 2.0.21 | 0.008758661875285446 | 4 | 175289 |
| log | 0.4.35 | 0.007915392935290894 | 33305 | 129216 |
| tokio | 1.55.0 | 0.006033653534659366 | 75331 | 106163 |
| clap | 4.6.10 | 0.004974757833640016 | 52689 | 58555 |

### 03-blast-radius

| hop | naive | naive_required | exposed | exposed_required |
|---|---|---|---|---|
| 1 | 123689 | 117207 | 811 | 779 |
| 2 | 59064 | 31468 | 301 | 271 |
| 3 | 38312 | 5435 | 84 | 78 |
| 4 | 38328 | 1092 | 20 | 18 |
| 5 | 26074 | 311 | 2 | 1 |
| 6 | 16077 | 65 | 0 | 0 |
| 7 | 4623 | 13 | 0 | 0 |
| 8 | 3192 | 1 | 0 | 0 |
| 9 | 503 | 0 | 0 | 0 |
| 10 | 55 | 0 | 0 | 0 |
| 11 | 15 | 0 | 0 | 0 |
| 12 | 1 | 0 | 0 | 0 |
|  | 309933 | 155592 | 1218 | 1147 |

### 04-widest-advisories

| advisory | package | date | fixed | direct | reach | title |
|---|---|---|---|---|---|---|
| RUSTSEC-2026-0620 | curve25519-dalek | 2026-11-29 | true | 444 | 5600 | Scalar Multiplication Arithmetic Bug in AVX-512 Backend |
| RUSTSEC-2026-0548 | zip | 2026-10-17 | true | 2808 | 4923 | `ZipStreamReader` extracts entries under local-header names that can differ from the central directory |
| RUSTSEC-2026-0367 | zip | 2026-10-09 | true | 2804 | 4917 | Insecure Preservation of SUID/SGID Bits during ZIP Extraction Leading to Potential Privilege Escalation |
| RUSTSEC-2026-0368 | zip | 2026-10-09 | true | 2804 | 4917 | zip: `ZipArchive::extract` creates symbolic links whose attacker-controlled targets are outside the destination directory |
| RUSTSEC-2026-0369 | zip | 2026-10-10 | true | 2804 | 4917 | ZipStreamReader::extract() and ZipArchive::extract() apply Unix permissions through symlinks without confining the target |
| RUSTSEC-2026-0429 | zip | 2026-10-22 | true | 2804 | 4917 | zip: `ZipArchive::extract` aborts the process on a symlink entry with a large declared size |
| RUSTSEC-2026-0545 | zip | 2026-10-22 | true | 2566 | 4476 | AES entries returned without checking their authentication code when the data ends early or is empty |
| RUSTSEC-2026-0194 | quick-xml | 2026-06-29 | true | 1467 | 3150 | Quadratic run time when checking a start tag for duplicate attribute names |
| RUSTSEC-2026-0195 | quick-xml | 2026-06-29 | true | 1467 | 3150 | Unbounded namespace-declaration allocation in `NsReader` enables memory-exhaustion denial of service |
| RUSTSEC-2023-0071 | rsa | 2023-11-22 | true | 771 | 1885 | Marvin Attack: potential key recovery through timing sidechannels |
| RUSTSEC-2021-0124 | tokio | 2021-11-16 | true | 1054 | 1851 | Data race when sending and receiving after closing a `oneshot` channel |
| RUSTSEC-2026-0547 | zip | 2026-10-22 | true | 909 | 1717 | Legacy Shrink, Reduce and Implode decoders preallocate the declared uncompressed size |

### 05-held-back

| shape | exposures | crates | advisories |
|---|---|---|---|
| older release line (^) | 55729 | 15412 | 463 |
| exact pin (=) | 5192 | 1467 | 354 |
| tilde (~) | 363 | 192 | 81 |
| upper bound (<) | 229 | 75 | 123 |
| other | 174 | 170 | 18 |

### 06-path-to-advisory

| step | crate | version | depends_on | req | resolved |
|---|---|---|---|---|---|
| 1 | reifydb-core | 0.10.6 | reifydb-value | ^0.10.6 | 0.10.6 |
| 2 | reifydb-value | 0.10.6 | serde_json | =1.0.151 | 1.0.151 |

### 07-unmaintained

| name | version | advisory | flagged | pagerank | dependents | transitive |
|---|---|---|---|---|---|---|
| chrono | 0.4.46 | RUSTSEC-2026-0543 | 2026-09-14 | 0.0031385124483440715 | 38584 | 60044 |
| bincode | 3.0.0 | RUSTSEC-2025-0141 | 2025-12-16 | 0.0006073633458179565 | 5079 | 10663 |
| paste | 1.0.15 | RUSTSEC-2024-0436 | 2024-10-07 | 0.00041712745072106734 | 2695 | 16593 |
| structopt | 0.3.26 | RUSTSEC-2022-0104 | 2022-02-08 | 0.0002971839729328745 | 2665 | 2757 |
| failure | 0.1.8 | RUSTSEC-2020-0036 | 2020-05-02 | 0.00020051962106206782 | 1634 | 2250 |
| async-std | 1.13.2 | RUSTSEC-2025-0052 | 2025-08-24 | 0.00014293277510838253 | 1328 | 1329 |
| tokio-io | 0.1.13 | RUSTSEC-2026-0058 | 2026-03-20 | 0.00013814911411665155 | 217 | 566 |
| proc-macro-error | 1.0.4 | RUSTSEC-2024-0370 | 2024-09-01 | 0.00010926846408214732 | 596 | 4975 |
| rustc-serialize | 0.3.25 | RUSTSEC-2025-0025 | 2025-04-28 | 0.00010299780718091407 | 544 | 1001 |
| chrono-tz | 0.10.4 | RUSTSEC-2026-0555 | 2026-09-14 | 0.00010118472161546615 | 1237 | 2790 |
| unsafe-libyaml | 0.2.11 | RUSTSEC-2024-0449 | 2024-03-25 | 0.00008953279614035302 | 28 | 13424 |
| ansi_term | 0.12.1 | RUSTSEC-2021-0139 | 2021-08-18 | 0.0000861841394721182 | 674 | 979 |

### 08-stale-load-bearing

| name | version | last_release | dependents | pagerank | flagged_unmaintained |
|---|---|---|---|---|---|
| hex | 0.4.3 | 2021-03-03 | 14750 | 0.000958066026402686 | false |
| winapi | 0.3.9 | 2020-06-26 | 1581 | 0.0005905074888402263 | false |
| rustc-std-workspace-std | 1.0.1 | 2019-09-09 | 5 | 0.0004273454043134544 | false |
| scopeguard | 1.2.0 | 2023-07-17 | 509 | 0.0003736398241681082 | false |
| owning_ref | 0.4.1 | 2020-02-27 | 64 | 0.00030293182627553003 | false |
| structopt | 0.3.26 | 2022-01-18 | 2665 | 0.0002971839729328745 | true |
| void | 1.0.2 | 2016-04-18 | 286 | 0.0002596913752044902 | false |
| winapi-i686-pc-windows-gnu | 0.4.0 | 2018-01-18 | 3 | 0.0002523904819871173 | false |
| winapi-x86_64-pc-windows-gnu | 0.4.0 | 2018-01-18 | 3 | 0.0002523904819871173 | false |
| failure | 0.1.8 | 2020-05-02 | 1634 | 0.00020051962106206782 | true |
| static_assertions | 1.1.0 | 2019-11-03 | 986 | 0.00019036158944428055 | false |
| vcell | 0.1.3 | 2021-01-01 | 839 | 0.0001777811326461294 | false |
| same-file | 1.0.6 | 2020-01-11 | 464 | 0.00016291402912828803 | false |
| ascii | 1.1.0 | 2022-09-18 | 113 | 0.0001595673996362589 | false |
| option-ext | 0.2.0 | 2023-01-11 | 1 | 0.0001569567983413955 | false |

### 09-communities

| crates | anchors |
|---|---|
| 73438 | serde_json, thiserror, tokio |
| 69201 | serde_derive, libc, log |
| 34766 | cfg-if, windows-link, windows-sys |
| 33119 | rand, getrandom, sha2 |
| 26094 | memchr, sval, num-traits |
| 26054 | proc-macro2, unicode-ident, quote |
| 24960 | serde, schemars, serde_test |
| 10582 | serde_core, rustc-std-workspace-core, portable-atomic |
| 7998 | cc, bindgen, pkg-config |
| 6340 | rustc-hash, signal-hook-registry, equivalent |

### 10-chokepoints

| name | version | betweenness | dependents |
|---|---|---|---|
| reqwest | 0.13.5 | 1521742.0 | 33521 |
| url | 2.5.9 | 1455739.0 | 19645 |
| idna | 1.1.0 | 1362818.0 | 307 |
| idna_adapter | 1.2.2 | 1090922.0 | 60 |
| icu_properties | 2.4.0 | 714224.0 | 215 |
| serde_json | 1.0.157 | 662435.0 | 123689 |
| thiserror | 2.0.21 | 462988.0 | 88102 |
| wasm-bindgen | 0.2.130 | 408012.0 | 6578 |
| serde_core | 1.0.230 | 356308.0 | 283 |
| serde | 1.0.230 | 308988.0 | 152136 |
| sha2 | 0.11.3 | 308214.0 | 29173 |
| thiserror-impl | 2.0.21 | 284316.0 | 4 |

### 11-abandonment-risk

| name | version | last_release | downloads | pagerank | dependents | transitive |
|---|---|---|---|---|---|---|
| proc-macro2 | 1.0.107 | 2026-07-19 | 2247011942 | 0.05362351276502875 | 17735 | 279648 |
| unicode-ident | 1.0.27 | 2026-10-12 | 1998185290 | 0.052531795709641935 | 310 | 279902 |
| quote | 1.0.47 | 2026-07-19 | 2260222752 | 0.029311387505765552 | 19483 | 279081 |
| syn | 3.0.10 | 2026-11-09 | 3611001147 | 0.022829682958687463 | 20164 | 278243 |
| rustc-std-workspace-core | 1.0.1 | 2024-11-04 | 3260668 | 0.014885387759090322 | 93 | 0 |
| thiserror | 2.0.21 | 2026-09-23 | 2179552352 | 0.01030322287148314 | 88102 | 175288 |
| libc | 0.2.192 | 2026-12-20 | 2273115491 | 0.008860796392123801 | 20819 | 187728 |
| thiserror-impl | 2.0.21 | 2026-09-23 | 2179678628 | 0.008758661875285446 | 4 | 175289 |
| log | 0.4.35 | 2026-10-30 | 1776212813 | 0.007915392935290894 | 33305 | 129216 |
| portable-atomic | 1.15.0 | 2026-08-09 | 706558301 | 0.004483857877280931 | 601 | 40375 |
| memchr | 2.8.4 | 2026-12-06 | 2026400099 | 0.00441880479934326 | 3116 | 183975 |
| anyhow | 1.0.105 | 2026-11-23 | 1348758782 | 0.004224263927605729 | 52714 | 74017 |
| cfg-if | 1.0.5 | 2026-09-16 | 2044855908 | 0.004159915330855098 | 2725 | 176226 |
| windows-link | 0.101.0 | 2026-11-30 | 694640014 | 0.004033040388173412 | 64 | 137616 |
| sval | 2.22.0 | 2026-08-31 | 49764460 | 0.0037685357414096567 | 22 | 15 |

