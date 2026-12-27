## An organisation's email: mid, ursa 0.17.0-dev (2e07b4b93)

- Data: `/root/.cache/ursa-usecases/email/mid`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-25T00:41:21Z; total 31.9 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.19 | 0.03 | 0.01 | 0.06 |  |  |
| 01-shape | ok | 0.47 | 0.26 | 0.04 | 0.10 | departments 42 |  |
| 02-like-with-like | ok | 0.11 | 0.04 | 0.01 | 0.07 | 8645 24929 0.3468 0.0477 0.3141 |  |
| 03-department-pairs | ok | 0.11 | 0.04 | 0.01 | 0.07 | 22 28 25 8 62 8.62 |  |
| 04-brokers | ok | 0.24 | 0.20 | 0.01 | 0.08 | 1 160 0.0086 317.1 0.919 544 36 72626... |  |
| 05-broker-agreement | ok | 0.63 | 0.60 | 0.01 | 0.08 | effective size 0.926 39 |  |
| 06-broker-roles | ok | 0.24 | 0.17 | 0.02 | 0.09 | liaison: between two departments, in ... |  |
| 07-conversation | ok | 4.05 | 4.66 | 0.07 | 0.13 | cycles of three 115900.0 20 59750.85 ... |  |
| 08-triples | ok | 1.06 | 1.21 | 0.05 | 0.11 | 021C 0 2 1 58745 778900.9 0.08 |  |
| 09-news-from-one | ok | 0.88 | 0.83 | 0.14 | 0.22 | 0.0 0.0 964 964 9.6 361.3 519.3 4 12 ... |  |
| 10-news-from-anyone | ok | 8.10 | 6.83 | 0.17 | 0.23 | 792429 769894 0.9716 2.65 7.4 7 23 0.... |  |
| 11-cut-off-by-time | ok | 8.24 | 6.74 | 0.08 | 0.16 | 238 964 1 0.001 1 344.8 344.8 |  |
| 12-the-last-to-hear | ok | 0.17 | 0.10 | 0.02 | 0.09 | 1 0.59 0.59 2 |  |
| 13-who-to-tell-first | ok | 4.36 | 6.07 | 0.02 | 0.09 | 0.01 chosen by simulation at 1% 44.0 ... |  |
| 14-spread-control | ok | 0.10 | 0.05 | 0.01 | 0.07 | 965 965 0 0 1.0 |  |
| 15-communities | ok | 0.32 | 0.24 | 0.02 | 0.09 | Leiden 8 0.4284 0.5885 0.3438 0.4493 |  |
| 16-departments-found | ok | 0.24 | 0.08 | 0.01 | 0.08 | 4 107 13 58 0.54 63 0.92 |  |
| 17-inside-departments | ok | 2.21 | 1.51 | 0.04 | 0.10 | 1 309 61046 0.721 0.535 14441 0.949 0... |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.

The machine was shared with other jobs, so the times are rough.

## Preparation

What `prep.py --size mid` printed:

| Count | |
|---|---:|
| people | 1005 |
| departments | 42 |
| links | 25571 |
| self_emails | 642 |
| timed_people | 986 |
| timed_emails | 332334 |
| timed_repeated_rows | 4998 |
| timed_links | 24929 |
| timed_self_emails | 0 |
| inside_emails | 168175 |

## Do the two files number people alike?

No. Counted from SNAP's files with plain Python, self-emails left out. Read under the same ids, the
two files share no more links than chance gives, yet they have the same number of links and the same
six largest pairs of counts (people written to, people heard from).

| Count | |
|---|---:|
| links in email-Eu-core | 24929 |
| links in email-Eu-core-temporal | 24929 |
| links in both, if an id meant one person | 571 |
| links in both, expected by chance | 616 |
| share of links inside a department, email-Eu-core | 0.3468 |
| the same for the timed links, if an id meant one person | 0.0487 |

## Checks on these files

- `temporal_reach` against one pass over the time-sorted emails in plain Python, from each of the 986
  people: 769,894 arrival times, none different.
- The rest is in the comparison report of the same date.

## Answers

Every answer in full. `run.py` keeps five rows of an unchecked answer, so these are from a second run
of the same queries, binary and files right after; its first rows are the same as the timed run's in
every query. Ids are SNAP's anonymous numbers.

### 01-shape

| what | amount |
|---|---|
| departments | 42 |
| links: one member ever emailed another | 24929 |
| members | 1005 |
| members in the largest connected group | 986 |
| members with no email to or from a colleague | 19 |
| timed network: day the longest silence starts | 525 |
| timed network: days from first email to last | 803 |
| timed network: days of the longest silence | 271 |
| timed network: emails after the longest silence | 2424 |
| timed network: emails sent in the same second as another | 164368 |
| timed network: emails, one a recipient | 332334 |
| timed network: links | 24929 |
| timed network: people | 986 |

### 02-like-with-like

| links_inside | links | share_inside | expected | assortativity |
|---|---|---|---|---|
| 8645 | 24929 | 0.3468 | 0.0477 | 0.3141 |

### 03-department-pairs

| department | other | people | other_people | linked_pairs | times_expected |
|---|---|---|---|---|---|
| 22 | 28 | 25 | 8 | 62 | 8.62 |
| 1 | 39 | 65 | 3 | 33 | 7.63 |
| 15 | 29 | 55 | 5 | 40 | 7.56 |
| 10 | 12 | 39 | 3 | 21 | 5.2 |
| 21 | 32 | 61 | 9 | 91 | 5.16 |
| 21 | 22 | 61 | 25 | 194 | 5.02 |
| 1 | 31 | 65 | 8 | 31 | 4.42 |
| 27 | 36 | 10 | 22 | 52 | 3.91 |
| 11 | 13 | 29 | 26 | 127 | 3.69 |
| 20 | 22 | 14 | 25 | 44 | 3.53 |

### 04-brokers

| place | id | constraint | effective_size | efficiency | links | departments | betweenness | betweenness_rank | links_rank |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 160 | 0.0086 | 317.1 | 0.919 | 544 | 36 | 72626.5 | 1 | 1 |
| 2 | 86 | 0.0109 | 194.1 | 0.899 | 354 | 31 | 37695.4 | 2 | 5 |
| 3 | 13 | 0.0119 | 160.5 | 0.902 | 231 | 34 | 10873.7 | 21 | 21 |
| 4 | 62 | 0.0119 | 186.0 | 0.869 | 367 | 36 | 24683.0 | 5 | 4 |
| 5 | 5 | 0.0119 | 152.7 | 0.903 | 278 | 36 | 27174.0 | 3 | 9 |
| 6 | 64 | 0.0125 | 148.4 | 0.883 | 247 | 32 | 18796.2 | 7 | 14 |
| 7 | 121 | 0.0125 | 198.2 | 0.854 | 377 | 39 | 24704.1 | 4 | 2 |
| 8 | 107 | 0.0128 | 187.3 | 0.855 | 371 | 37 | 22011.1 | 6 | 3 |
| 9 | 533 | 0.013 | 138.0 | 0.879 | 208 | 29 | 12982.6 | 15 | 32 |
| 10 | 301 | 0.013 | 117.8 | 0.914 | 201 | 29 | 11459.6 | 20 | 36 |

### 05-broker-agreement

| measure | rank_correlation | shared_top_50 |
|---|---|---|
| effective size | 0.926 | 39 |
| links | 0.925 | 40 |
| constraint | 0.898 | 37 |

### 06-broker-roles

| role | open_chains | share | people | most_by_one | who |
|---|---|---|---|---|---|
| liaison: between two departments, in neither | 676721 | 0.6252 | 665 | 58759 | 160 |
| gatekeeper: lets others into their department | 165435 | 0.1528 | 679 | 4031 | 129 |
| representative: speaks for their department | 155867 | 0.144 | 650 | 3836 | 129 |
| coordinator: all three in one department | 62683 | 0.0579 | 617 | 2020 | 129 |
| consultant: an outsider between two of one department | 21641 | 0.02 | 497 | 1335 | 160 |

### 07-conversation

| measure | office | copies | chance_mean | chance_min | chance_max | times_chance |
|---|---|---|---|---|---|---|
| cycles of three | 115900.0 | 20 | 59750.85 | 58813.0 | 60884.0 | 1.94 |
| feed-forward triangles | 373386.0 | 20 | 190773.3 | 188299.0 | 194446.0 | 1.96 |
| links that are answered | 0.7112 | 20 | 0.13 | 0.1264 | 0.1353 | 5.47 |
| triples that close into a triangle | 0.2674 | 20 | 0.1425 | 0.141 | 0.1441 | 1.88 |

### 08-triples

| triad | both_ways | one_way | silent | office | chance_mean | times_chance |
|---|---|---|---|---|---|---|
| 021C | 0 | 2 | 1 | 58745 | 778900.9 | 0.08 |
| 021D | 0 | 2 | 1 | 81896 | 475002.55 | 0.17 |
| 021U | 0 | 2 | 1 | 38347 | 355909.6 | 0.11 |
| 030C | 0 | 3 | 0 | 419 | 24627.2 | 0.02 |
| 030T | 0 | 3 | 0 | 5639 | 82424.95 | 0.07 |
| 111D | 1 | 1 | 1 | 145903 | 141730.65 | 1.03 |
| 111U | 1 | 1 | 1 | 262008 | 183872.85 | 1.42 |
| 120C | 1 | 2 | 0 | 7455 | 23526.05 | 0.32 |
| 120D | 1 | 2 | 0 | 6984 | 11228.45 | 0.62 |
| 120U | 1 | 2 | 0 | 11123 | 13786.3 | 0.81 |
| 201 | 2 | 0 | 1 | 279934 | 22082.5 | 12.68 |
| 210 | 2 | 1 | 0 | 39656 | 9845.3 | 4.03 |
| 300 | 3 | 0 | 0 | 34185 | 876.15 | 39.02 |

### 09-news-from-one

| emails_sent_before | told_on_day | by_links | in_time | days_to_half | days_to_nine_tenths | days_to_last | most_steps_by_links | most_steps_in_time | mean_steps_in_time |
|---|---|---|---|---|---|---|---|---|---|
| 0.0 | 0.0 | 964 | 964 | 9.6 | 361.3 | 519.3 | 4 | 12 | 5.48 |
| 0.25 | 150.3 | 964 | 927 | 7.1 | 231.3 | 369.0 | 4 | 12 | 5.07 |
| 0.5 | 274.5 | 964 | 894 | 23.0 | 150.0 | 244.8 | 4 | 12 | 5.6 |
| 0.75 | 424.8 | 964 | 833 | 16.5 | 46.5 | 375.7 | 4 | 11 | 5.28 |
| 0.95 | 508.3 | 964 | 709 | 4.3 | 11.3 | 295.3 | 4 | 12 | 6.33 |

### 10-news-from-anyone

| pairs_by_links | pairs_in_time | share_in_time | mean_steps_by_links | mean_steps_in_time | most_steps_by_links | most_steps_in_time | share_in_30_days | median_days | most_days | median_days_after_their_first_email |
|---|---|---|---|---|---|---|---|---|---|---|
| 792429 | 769894 | 0.9716 | 2.65 | 7.4 | 7 | 23 | 0.3909 | 51.6 | 803.6 | 10.2 |

### 11-cut-off-by-time

| id | by_links | in_time | share | emails | first_day | last_day |
|---|---|---|---|---|---|---|
| 238 | 964 | 1 | 0.001 | 1 | 344.8 | 344.8 |
| 452 | 964 | 1 | 0.001 | 1 | 161.3 | 161.3 |
| 827 | 964 | 1 | 0.001 | 3 | 518.8 | 518.9 |
| 860 | 964 | 1 | 0.001 | 1 | 441.3 | 441.3 |
| 54 | 964 | 514 | 0.5332 | 1 | 429.4 | 429.4 |
| 177 | 964 | 615 | 0.638 | 13 | 513.7 | 521.4 |
| 403 | 964 | 671 | 0.6961 | 9 | 512.5 | 524.8 |
| 876 | 964 | 685 | 0.7106 | 5 | 161.3 | 514.6 |
| 675 | 964 | 699 | 0.7251 | 1 | 507.3 | 507.3 |
| 154 | 964 | 734 | 0.7614 | 5 | 494.5 | 520.5 |

### 12-the-last-to-hear

| step | day | days_waited | steps_by_links |
|---|---|---|---|
| 1 | 0.59 | 0.59 | 2 |
| 2 | 1.26 | 0.67 | 2 |
| 3 | 1.46 | 0.2 | 2 |
| 4 | 1.56 | 0.1 | 2 |
| 5 | 2.3 | 0.74 | 2 |
| 6 | 2.34 | 0.04 | 2 |
| 7 | 2.68 | 0.34 | 2 |
| 8 | 519.33 | 516.64 | 2 |

### 13-who-to-tell-first

| chance | told | people_reached | sd_between_runs | standard_error | worst_ten | best_ten |
|---|---|---|---|---|---|---|
| 0.01 | chosen by simulation at 1% | 44.0 | 10.0 | 0.22 | 44.0 | 44.0 |
| 0.01 | elected apart (VoteRank) | 43.8 | 10.0 | 0.22 | 43.8 | 43.8 |
| 0.01 | write to the most people | 43.8 | 9.8 | 0.22 | 43.8 | 43.8 |
| 0.01 | highest betweenness | 41.8 | 9.8 | 0.22 | 41.8 | 41.8 |
| 0.01 | lowest constraint | 41.3 | 10.0 | 0.22 | 41.3 | 41.3 |
| 0.01 | drawn at random | 15.8 | 5.9 | 0.18 | 12.2 | 20.6 |
| 0.05 | drawn at random | 471.4 | 25.3 | 1.65 | 462.6 | 473.3 |
| 0.05 | lowest constraint | 466.8 | 17.6 | 0.39 | 466.8 | 466.8 |
| 0.05 | chosen by simulation at 1% | 466.7 | 17.6 | 0.39 | 466.7 | 466.7 |
| 0.05 | elected apart (VoteRank) | 466.7 | 17.7 | 0.39 | 466.7 | 466.7 |
| 0.05 | write to the most people | 466.6 | 17.7 | 0.39 | 466.6 | 466.6 |
| 0.05 | highest betweenness | 466.5 | 17.6 | 0.39 | 466.5 | 466.5 |

### 14-spread-control

| reached_by_links | reached_at_certainty | disagreements | at_another_step | size_at_zero_chance |
|---|---|---|---|---|
| 965 | 965 | 0 | 0 | 1.0 |

### 15-communities

| how | groups | modularity | links_inside | agreement | in_their_groups_main_department |
|---|---|---|---|---|---|
| Leiden | 8 | 0.4284 | 0.5885 | 0.3438 | 0.4493 |
| Leiden, resolution 3 | 40 | 0.3627 | 0.4083 | 0.5858 | 0.6937 |
| Louvain | 8 | 0.427 | 0.5976 | 0.3286 | 0.4533 |
| the departments | 42 | 0.299 | 0.3468 | 1.0 | 1.0 |

### 16-departments-found

| department | members | spread_over_groups | in_main_group | share_in_main_group | main_group_size | share_of_main_group |
|---|---|---|---|---|---|---|
| 4 | 107 | 13 | 58 | 0.54 | 63 | 0.92 |
| 14 | 91 | 5 | 84 | 0.92 | 84 | 1.0 |
| 1 | 62 | 7 | 44 | 0.71 | 59 | 0.75 |
| 21 | 56 | 5 | 49 | 0.88 | 87 | 0.56 |
| 15 | 54 | 12 | 38 | 0.7 | 47 | 0.81 |
| 0 | 49 | 6 | 41 | 0.84 | 48 | 0.85 |
| 7 | 49 | 3 | 47 | 0.96 | 61 | 0.77 |
| 10 | 39 | 3 | 30 | 0.77 | 38 | 0.79 |
| 17 | 34 | 4 | 31 | 0.91 | 32 | 0.97 |
| 9 | 31 | 6 | 25 | 0.81 | 32 | 0.78 |
| 11 | 29 | 1 | 29 | 1.0 | 69 | 0.42 |
| 19 | 29 | 2 | 28 | 0.97 | 30 | 0.93 |

### 17-inside-departments

| dept | people | emails | answered | closed_triples | pairs_by_links | share_in_time | share_in_30_days | median_days |
|---|---|---|---|---|---|---|---|---|
| 1 | 309 | 61046 | 0.721 | 0.535 | 14441 | 0.949 | 0.319 | 83.3 |
| 2 | 162 | 46772 | 0.821 | 0.721 | 3710 | 0.976 | 0.44 | 46.3 |
| 3 | 89 | 12216 | 0.708 | 0.457 | 6952 | 0.978 | 0.275 | 56.2 |
| 4 | 142 | 48141 | 0.788 | 0.735 | 3412 | 0.967 | 0.431 | 45.1 |

## Question 13 with other draws

The same query with the seed of the choice (1) and of the scoring (2) replaced.

### seeds 13 and 23

| chance | told | people_reached | sd_between_runs | standard_error | worst_ten | best_ten |
|---|---|---|---|---|---|---|
| 0.01 | chosen by simulation at 1% | 43.7 | 9.9 | 0.22 | 43.7 | 43.7 |
| 0.01 | elected apart (VoteRank) | 43.7 | 9.9 | 0.22 | 43.7 | 43.7 |
| 0.01 | write to the most people | 43.7 | 9.9 | 0.22 | 43.7 | 43.7 |
| 0.01 | highest betweenness | 41.8 | 9.7 | 0.22 | 41.8 | 41.8 |
| 0.01 | lowest constraint | 40.8 | 9.8 | 0.22 | 40.8 | 40.8 |
| 0.01 | drawn at random | 15.8 | 5.8 | 0.18 | 12.5 | 20.7 |
| 0.05 | drawn at random | 470.9 | 26.0 | 1.62 | 463.0 | 472.7 |
| 0.05 | lowest constraint | 466.5 | 17.6 | 0.39 | 466.5 | 466.5 |
| 0.05 | chosen by simulation at 1% | 466.3 | 17.6 | 0.39 | 466.3 | 466.3 |
| 0.05 | elected apart (VoteRank) | 466.3 | 17.6 | 0.39 | 466.3 | 466.3 |
| 0.05 | write to the most people | 466.3 | 17.6 | 0.39 | 466.3 | 466.3 |
| 0.05 | highest betweenness | 466.2 | 17.6 | 0.39 | 466.2 | 466.2 |

### seeds 14 and 24

| chance | told | people_reached | sd_between_runs | standard_error | worst_ten | best_ten |
|---|---|---|---|---|---|---|
| 0.01 | chosen by simulation at 1% | 44.1 | 10.2 | 0.23 | 44.1 | 44.1 |
| 0.01 | write to the most people | 43.9 | 10.1 | 0.23 | 43.9 | 43.9 |
| 0.01 | elected apart (VoteRank) | 43.8 | 10.2 | 0.23 | 43.8 | 43.8 |
| 0.01 | highest betweenness | 42.2 | 9.8 | 0.22 | 42.2 | 42.2 |
| 0.01 | lowest constraint | 41.4 | 9.8 | 0.22 | 41.4 | 41.4 |
| 0.01 | drawn at random | 15.9 | 6.0 | 0.19 | 12.5 | 21.3 |
| 0.05 | drawn at random | 470.6 | 26.6 | 1.65 | 462.3 | 472.7 |
| 0.05 | lowest constraint | 466.3 | 17.7 | 0.39 | 466.3 | 466.3 |
| 0.05 | chosen by simulation at 1% | 466.2 | 17.7 | 0.4 | 466.2 | 466.2 |
| 0.05 | elected apart (VoteRank) | 466.2 | 17.7 | 0.4 | 466.2 | 466.2 |
| 0.05 | write to the most people | 466.1 | 17.7 | 0.4 | 466.1 | 466.1 |
| 0.05 | highest betweenness | 466.0 | 17.7 | 0.4 | 466.0 | 466.0 |

### seeds 15 and 25

| chance | told | people_reached | sd_between_runs | standard_error | worst_ten | best_ten |
|---|---|---|---|---|---|---|
| 0.01 | chosen by simulation at 1% | 44.6 | 10.2 | 0.23 | 44.6 | 44.6 |
| 0.01 | elected apart (VoteRank) | 44.4 | 10.3 | 0.23 | 44.4 | 44.4 |
| 0.01 | write to the most people | 44.2 | 10.1 | 0.23 | 44.2 | 44.2 |
| 0.01 | highest betweenness | 42.4 | 10.2 | 0.23 | 42.4 | 42.4 |
| 0.01 | lowest constraint | 41.5 | 10.1 | 0.23 | 41.5 | 41.5 |
| 0.01 | drawn at random | 15.8 | 5.8 | 0.19 | 12.4 | 21.1 |
| 0.05 | drawn at random | 469.9 | 27.0 | 1.76 | 460.0 | 471.8 |
| 0.05 | lowest constraint | 465.5 | 17.7 | 0.4 | 465.5 | 465.5 |
| 0.05 | chosen by simulation at 1% | 465.4 | 17.7 | 0.4 | 465.4 | 465.4 |
| 0.05 | elected apart (VoteRank) | 465.4 | 17.7 | 0.4 | 465.4 | 465.4 |
| 0.05 | write to the most people | 465.4 | 17.8 | 0.4 | 465.4 | 465.4 |
| 0.05 | highest betweenness | 465.3 | 17.7 | 0.4 | 465.3 | 465.3 |
