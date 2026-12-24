## Product co-purchase, customers also bought: mid, ursa 0.17.0-dev (e00425e16)

- Data: `<cache>/mid`: SNAP's real files, by `fetch.py` and `prep.py --size mid`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Another job shared the machine (load average 1.3 before the run, 2.8 after): the times are rough.
- Started 2026-12-24T16:21:14Z; total 92.4 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.07 | 0.02 | 0.01 | 0.06 |  |  |
| 01-catalogue | ok | 0.31 | 0.55 | 0.11 | 0.18 | 548552 5868 1231439 366997 549 0.3955... |  |
| 02-also-bought | ok | 1.00 | 1.21 | 0.19 | 0.29 | Rich Dad, Poor Dad: What the Rich Tea... |  |
| 03-hidden-links | ok | 21.45 | 78.25 | 1.10 | 1.21 | walk, roams (q=0.25) 500 470 385 0.77... |  |
| 04-communities | ok | 4.84 | 15.94 | 0.86 | 0.95 | Leiden 0.9449 0.9556 6246 11468 2724 ... |  |
| 05-across-shelves | ok | 6.41 | 10.02 | 0.29 | 0.40 | 176 Book / Literature & Fiction 0.58 ... |  |
| 06-like-with-like | ok | 0.35 | 0.64 | 0.19 | 0.28 | department 0.893 0.9568 |  |
| 07-shelf-pairs | ok | 0.43 | 0.41 | 0.15 | 0.23 | Music / Hard Rock & Metal Video / Har... |  |
| 08-bridges | ok | 40.98 | 145.92 | 0.59 | 0.68 | 265965 Chronicles, Vol. 1 Book / Biog... |  |
| 09-features | ok | 2.42 | 4.71 | 0.31 | 0.43 | 548552 |  |
| 10-features-check | ok | 0.17 | 0.15 | 0.09 | 0.15 | Book 393561 393561 0 1.0 2.327 0.2761... |  |
| 11-snapshots | ok | 11.52 | 19.32 | 0.94 | 1.01 | 2003-03-02 262111 1234877 5 4.711 0.5... |  |
| 12-snapshot-links | ok | 2.40 | 6.92 | 0.84 | 0.90 | 2003-03-02 1234877 0.5716 0.5652 3857... |  |

<details><summary>Notices</summary>

```
06-like-with-like: ursa: mixing_matrix() left out 23435 of 987942 edges, with an end that has no value
06-like-with-like: ursa: mixing_matrix() left out 39 of 987942 edges, with an end that has no value
06-like-with-like: ursa: assortativity() left out 39 of 987942 edges, with an end that has no value
06-like-with-like: ursa: assortativity() left out 23435 of 987942 edges, with an end that has no value
07-shelf-pairs: ursa: mixing_matrix() left out 23435 of 987942 edges, with an end that has no value
07-shelf-pairs: ursa: mixing_matrix() left out 23435 of 987942 edges, with an end that has no value
07-shelf-pairs: ursa: mixing_matrix() left out 23435 of 987942 edges, with an end that has no value
```

</details>

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.

## Preparation

What `prep.py --size mid` printed:

| Count | |
|---|---:|
| products | 548552 |
| products_without_metadata | 5868 |
| products_without_shelf | 22903 |
| products_on_several_shelves | 312967 |
| links | 1231439 |
| links_outside_catalogue | 557286 |
| self_links | 0 |
| amazon0302_links | 1234877 |
| amazon0312_links | 3200440 |
| amazon0505_links | 3356824 |
| amazon0601_links | 3387388 |

## Answers

Every answer in full. `run.py` keeps five rows of an unchecked answer, so these are from a second
run of the same queries, binary and files right after; its first five rows are the same as the
timed run's in every query. Product titles are from SNAP's `amazon-meta`.

### 01-catalogue

| products | no_metadata | links | linked | most_links_in | two_way | closed | largest_component |
|---|---|---|---|---|---|---|---|
| 548552 | 5868 | 1231439 | 366997 | 549 | 0.3955 | 0.215 | 334859 |

### 02-also-bought

| product | walk_rank | id | recommended | category | visits | shared_neighbours | two_hop_rank | links_here |
|---|---|---|---|---|---|---|---|---|
| Rich Dad, Poor Dad: What the Rich Teach Their Kids About Money--That the Poor and Middle Class Do Not! | 1 | 226952 | Richest Man in Babylon | Book / Business & Investing | 504 | 24 | 1 | true |
| Rich Dad, Poor Dad: What the Rich Teach Their Kids About Money--That the Poor and Middle Class Do Not! | 2 | 347579 | The Millionaire Next Door | Book / Business & Investing | 288 | 13 | 3 | true |
| Rich Dad, Poor Dad: What the Rich Teach Their Kids About Money--That the Poor and Middle Class Do Not! | 3 | 525623 | Rich Dad's Prophecy: Why the Biggest Stock Market Crash in History Is Still Coming... and How You Can Prepare Yourself and Profit from It! | Book / Business & Investing | 286 | 10 | 5 | true |
| Rich Dad, Poor Dad: What the Rich Teach Their Kids About Money--That the Poor and Middle Class Do Not! | 4 | 497361 | The Millionaire Mind | Book / Business & Investing | 239 | 12 | 4 | true |
| Rich Dad, Poor Dad: What the Rich Teach Their Kids About Money--That the Poor and Middle Class Do Not! | 5 | 53885 | How to Win Friends & Influence People | Book / Business & Investing | 214 | 13 | 2 | false |
| Pride and Prejudice (Special Edition) | 1 | 533148 | Jane Eyre | DVD / Art House & International | 220 | 3 | 19 | true |
| Pride and Prejudice (Special Edition) | 2 | 266215 | Charles Dickens Four Complete Novels (Great Expectations, Hard Times, A Christmas Carol, A Tale of Two Cities) | Book / Literature & Fiction | 202 | 4 | 10 | false |
| Pride and Prejudice (Special Edition) | 3 | 282832 | Mansfield Park | Video / Comedy | 189 | 4 | 11 | true |
| Pride and Prejudice (Special Edition) | 4 | 122948 | Sense and Sensibility | Video / Comedy | 182 | 4 | 8 | true |
| Pride and Prejudice (Special Edition) | 5 | 87658 | The Importance of Being Earnest | DVD / Art House & International | 181 | 2 | 24 | true |
| "Creedence Clearwater Revival - Chronicle, Vol. 1: The 20 Greatest Hits" | 1 | 128175 | Tom Petty & the Heartbreakers - Greatest Hits | Music / Rock | 262 | 7 | 2 | true |
| "Creedence Clearwater Revival - Chronicle, Vol. 1: The 20 Greatest Hits" | 2 | 459864 | Steve Miller Band - Greatest Hits 1974-1978 | Music / Rock | 207 | 7 | 4 | true |
| "Creedence Clearwater Revival - Chronicle, Vol. 1: The 20 Greatest Hits" | 3 | 78416 | ZZ Top - Greatest Hits | Music / Rock | 193 | 8 | 1 | true |
| "Creedence Clearwater Revival - Chronicle, Vol. 1: The 20 Greatest Hits" | 4 | 162779 | The Eagles Greatest Hits, Vol. 2 | Music / Classic Rock | 149 | 6 | 5 | true |
| "Creedence Clearwater Revival - Chronicle, Vol. 1: The 20 Greatest Hits" | 5 | 58663 | The Best Of The Doors | Music / Alternative Rock | 142 | 4 | 9 | true |
| Sesame Street - Learning About Letters | 1 | 186851 | Sesame Street - Kids' Favorite Songs | DVD / Kids & Family | 466 | 9 | 1 | false |
| Sesame Street - Learning About Letters | 2 | 497025 | Sesame Street - Learning to Share | Video / Kids & Family | 414 | 8 | 2 | true |
| Sesame Street - Learning About Letters | 3 | 377647 | Sesame Street - Get Up and Dance | Video / Kids & Family | 380 | 4 | 16 | true |
| Sesame Street - Learning About Letters | 4 | 398486 | Sesame Songs - Sing Yourself Silly! | Video / Kids & Family | 316 | 5 | 6 | true |
| Sesame Street - Learning About Letters | 5 | 273889 | Sesame Street - Play-Along Games and Songs | Video / Kids & Family | 308 | 3 | 31 | true |

### 03-hidden-links

| method | hidden | scored | found_in_first_ten | hit_rate | mrr |
|---|---|---|---|---|---|
| walk, roams (q=0.25) | 500 | 470 | 385 | 0.77 | 0.4469 |
| walk, stays near (q=4) | 500 | 461 | 384 | 0.768 | 0.4569 |
| walk | 500 | 469 | 384 | 0.768 | 0.4567 |
| walk, restarts (0.3) | 500 | 459 | 378 | 0.756 | 0.4418 |
| Adamic-Adar | 500 | 417 | 331 | 0.662 | 0.3792 |
| two hops (shared neighbours) | 500 | 417 | 325 | 0.65 | 0.3619 |
| Jaccard | 500 | 417 | 215 | 0.43 | 0.192 |
| most linked-to | 500 | 7 | 0 | 0.0 | 0.0 |

### 04-communities

| split | modularity | coverage | groups | largest | typical | same_shelf |
|---|---|---|---|---|---|---|
| Leiden | 0.9449 | 0.9556 | 6246 | 11468 | 2724 | 0.5358 |
| Louvain | 0.9407 | 0.9526 | 6084 | 11806 | 3537 | 0.5212 |
| Leiden, density 0.001 | 0.9078 | 0.9082 | 9748 | 614 | 112 | 0.6391 |
| Leiden, density 0.01 | 0.8619 | 0.862 | 19687 | 205 | 30 | 0.7009 |
| Leiden, density 0.1 | 0.7391 | 0.7392 | 48573 | 50 | 9 | 0.7751 |
| store shelf | 0.627 | 0.6637 | 163 | 32242 | 10076 | 1.0 |
| store department | 0.378 | 0.9635 | 6 | 264973 | 264973 | 0.1242 |

### 05-across-shelves

| products | first_shelf | first_share | second_shelf | second_share | links_inside | best_known | crossing | of_all |
|---|---|---|---|---|---|---|---|---|
| 176 | Book / Literature & Fiction | 0.58 | Book / Children's Books | 0.341 | 0.595 | 20,000 Leagues Under the Sea | 4060 | 7312 |
| 163 | Book / Nonfiction | 0.601 | Book / Literature & Fiction | 0.227 | 0.494 | The Prince | 4060 | 7312 |
| 148 | DVD / Comedy | 0.243 | Video / Comedy | 0.196 | 0.697 | Juice | 4060 | 7312 |
| 147 | Book / Medicine | 0.728 | Book / Reference | 0.102 | 0.653 | Physiology (Board Review Series) | 4060 | 7312 |
| 139 | DVD / Science Fiction & Fantasy | 0.309 | Video / Science Fiction & Fantasy | 0.259 | 0.727 | The Crawling Eye (Widescreen European Edition) | 4060 | 7312 |
| 122 | Book / Health, Mind & Body | 0.516 | Book / Medicine | 0.18 | 0.747 | Beating Cancer With Nutrition - Revised | 4060 | 7312 |
| 120 | DVD / Sports | 0.517 | Video / Sports | 0.483 | 0.952 | WWE Survivor Series 2001 - Winner Take All | 4060 | 7312 |
| 118 | Book / Religion & Spirituality | 0.737 | Book / Entertainment | 0.119 | 0.749 | Tarot for Your Self : A Workbook for Personal Transformation Second Edition | 4060 | 7312 |
| 112 | Book / History | 0.652 | Book / Arts & Photography | 0.107 | 0.806 | The Oxford History of Ancient Egypt (Oxford Illustrated Histories) | 4060 | 7312 |
| 112 | Book / Nonfiction | 0.661 | Book / Business & Investing | 0.134 | 0.534 | Research Design: Qualitative, Quantitative, and Mixed Methods Approaches | 4060 | 7312 |
| 112 | Book / Nonfiction | 0.393 | Book / Professional & Technical | 0.33 | 0.609 | The Death and Life of Great American Cities (Vintage) | 4060 | 7312 |
| 112 | Book / Religion & Spirituality | 0.732 | Book / Health, Mind & Body | 0.179 | 0.836 | Chart Interpretation Handbook: Guidelines for Understanding the Essentials of the Birth Chart | 4060 | 7312 |
| 111 | Book / Nonfiction | 0.739 | Book / Business & Investing | 0.126 | 0.612 | Comparative Historical Analysis in the Social Sciences (Cambridge Studies in Comparative Politics) | 4060 | 7312 |
| 108 | Book / Literature & Fiction | 0.611 | Book / Science Fiction & Fantasy | 0.259 | 0.755 | The Silmarillion | 4060 | 7312 |
| 107 | Book / Home & Garden | 0.645 | Book / Arts & Photography | 0.318 | 0.819 | High Fashion Sewing Secrets from the World's Best Designers : A Step-By-Step Guide to Sewing Stylish Seams, Buttonholes, Pockets, Collars, Hems, And More (Rodale Sewing Book) | 4060 | 7312 |

### 06-like-with-like

| kind | assortativity | links_inside |
|---|---|---|
| department | 0.893 | 0.9568 |
| shelf | 0.6527 | 0.6662 |

### 07-shelf-pairs

| shelf | other_shelf | links | lift |
|---|---|---|---|
| Music / Hard Rock & Metal | Video / Hard Rock & Metal | 20 | 25.72 |
| DVD / Hard Rock & Metal | Music / Hard Rock & Metal | 35 | 21.35 |
| DVD / Alternative Rock | Music / Alternative Rock | 38 | 14.39 |
| DVD / Country | Music / Country | 25 | 10.65 |
| DVD / International | Music / International | 31 | 9.86 |
| DVD / Musicals & Performing Arts | Music / Broadway & Vocalists | 42 | 9.16 |
| Book / Sports | Video / Sports | 61 | 4.51 |
| DVD / Musicals & Performing Arts | Music / Soundtracks | 37 | 3.61 |
| Book / Sports | DVD / Special Interests | 31 | 3.31 |
| DVD / Comedy | Music / Soundtracks | 228 | 2.97 |

### 08-bridges

| id | title | category | betweenness | rank_again | links_across | bundle_with | other_shelf |
|---|---|---|---|---|---|---|---|
| 265965 | Chronicles, Vol. 1 | Book / Biographies & Memoirs | 2613.5 | 3 | 5 | The Bootleg Series, Vol. 4: Bob Dylan Live, 1966: The "Royal Albert Hall Concert" | Music / Folk |
| 502784 | Brown Bear, Brown Bear, What Do You See? | Book / Children's Books | 2231.4 | 22 | 22 | The Very Busy Spider (Board Book) | Book / Children's Books |
| 89000 | The Tipping Point: How Little Things Can Make a Big Difference | Book / Business & Investing | 1752.1 | 1 | 9 | Good to Great: Why Some Companies Make the Leap... and Others Don't | Book / Business & Investing |
| 154855 | Good to Great: Why Some Companies Make the Leap... and Others Don't | Book / Business & Investing | 1569.8 | 4 | 8 | Who Moved My Cheese? An Amazing Way to Deal with Change in Your Work and in Your Life | Book / Business & Investing |
| 537519 | To Kill a Mockingbird | Book / Literature & Fiction | 1313.9 | 13 | 9 | Anne Frank: The Diary of a Young Girl | Book / Biographies & Memoirs |
| 239327 | Confessions (Oxford World's Classics) | Book / Biographies & Memoirs | 939.8 | 7 | 16 | The Canterbury Tales (Bantam Classics) | Book / Literature & Fiction |
| 548091 | Laura | DVD / Mystery & Suspense | 938.5 | 5 | 20 | I Know Where I'm Going! - Criterion Collection | DVD / Art House & International |
| 69693 | The Elements of Style, Fourth Edition | Book / Reference | 930.6 | 96 | 8 | The Chicago Manual of Style | Book / Reference |
| 239107 | The Prince | Book / Literature & Fiction | 788.3 | 12 | 13 | Wealth of Nations (Great Minds Series) | Book / Business & Investing |
| 222074 | Publication Manual of the American Psychological Association, Fifth Edition | Book / Health, Mind & Body | 782.0 | 2 | 10 | Understanding Nursing Research | Book / Medicine |

### 09-features

| count |
|---|
| 548552 |

### 10-features-check

| department | products | ids | gaps | pagerank_total | links_in | clustering | same_shelf |
|---|---|---|---|---|---|---|---|
| Book | 393561 | 393561 | 0 | 1.0 | 2.327 | 0.2761 | 0.6711 |
| Music | 103144 | 103144 | 0 | 1.0 | 1.981 | 0.2605 | 0.7487 |
| Video | 26131 | 26131 | 0 | 1.0 | 0.927 | 0.2948 | 0.3116 |
| DVD | 19828 | 19828 | 0 | 1.0 | 4.377 | 0.2885 | 0.4654 |
| (no metadata) | 5868 | 5868 | 0 | 1.0 | 0.007 | 0.0005 |  |
| Toy | 8 | 8 | 0 | 1.0 | 1.75 | 0.1319 | 0.4222 |
| Software | 5 | 5 | 0 | 1.0 | 0.4 | 0.2 | 0.0 |
| CE | 4 | 4 | 0 | 1.0 | 0.0 | 0.0 |  |
| Baby Product | 1 | 1 | 0 | 1.0 | 0.0 | 0.0 |  |
| Sports | 1 | 1 | 0 | 1.0 | 0.0 | 0.0 | 0.0 |
| Video Games | 1 | 1 | 0 | 1.0 | 1.0 | 0.0 | 0.0 |

### 11-snapshots

| snapshot | products | links | most_links_out | links_per_product | two_way | closed | in_largest_piece | communities |
|---|---|---|---|---|---|---|---|---|
| 2003-03-02 | 262111 | 1234877 | 5 | 4.711 | 0.5427 | 0.2361 | 1.0 | 8845 |
| 2003-03-12 | 400727 | 3200440 | 10 | 7.987 | 0.5315 | 0.1605 | 1.0 | 9141 |
| 2003-05-05 | 410236 | 3356824 | 10 | 8.183 | 0.5466 | 0.1623 | 1.0 | 9275 |
| 2003-06-01 | 403394 | 3387388 | 10 | 8.397 | 0.5573 | 0.1656 | 0.9999 | 8758 |

### 12-snapshot-links

| file | links | same_department | by_chance | links_in_next | links_in_next_shifted |
|---|---|---|---|---|---|
| 2003-03-02 | 1234877 | 0.5716 | 0.5652 | 38577 | 38268 |
| 2003-03-12 | 3200440 | 0.5788 | 0.5716 | 82798 | 82487 |
| 2003-05-05 | 3356824 | 0.5795 | 0.5723 | 90038 | 90301 |
| 2003-06-01 | 3387388 | 0.5791 | 0.5715 |  |  |
| catalogue | 1231439 | 0.9635 | 0.5851 |  |  |
