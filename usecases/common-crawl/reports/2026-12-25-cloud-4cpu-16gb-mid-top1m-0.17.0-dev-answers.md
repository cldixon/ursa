## The web graph from Common Crawl: answers on the cut

- Data: `/root/.cache/ursa-usecases/common-crawl/mid`: 1,000,000 domains and the 93,294,164 links among them
- ursa 0.17.0-dev (579b96504)
- A cut is not the web: scores and communities are those of this graph only.
- Written by `compare/cut.py`. Names are reversed, as Common Crawl publishes them.

### 01-shape

| domains | links | dangling | unlinked | most_linked | weak_components | largest_weak | strong_components | strong_core |
|---|---|---|---|---|---|---|---|---|
| 1000000 | 93294164 | 298153 | 0 | 476672 | 1 | 1000000 | 305585 | 694357 |

### 02-pagerank

| position | name | pagerank | published_position | harmonic_position |
|---|---|---|---|---|
| 1 | com.google | 0.01764512832597466 | 2 | 3 |
| 2 | com.googleapis | 0.014528200730690536 | 1 | 1 |
| 3 | com.facebook | 0.008897113485537915 | 3 | 2 |
| 4 | com.googletagmanager | 0.008522684332873304 | 4 | 5 |
| 5 | com.cloudflare | 0.007483621359233084 | 5 | 11 |
| 6 | com.youtube | 0.0074712601531327335 | 10 | 6 |
| 7 | com.instagram | 0.006619025991900248 | 6 | 4 |
| 8 | com.apple | 0.006358338559460865 | 15 | 13 |
| 9 | com.gstatic | 0.005936181789192221 | 7 | 7 |
| 10 | com.twitter | 0.005611550786594425 | 13 | 8 |
| 11 | com.linkedin | 0.00471962997977161 | 12 | 9 |
| 12 | com.cloudflareinsights | 0.004527289117516295 | 8 | 23 |
| 13 | net.jsdelivr | 0.002759376080585105 | 16 | 18 |
| 14 | com.x | 0.002566115043500971 | 23 | 19 |
| 15 | org.gmpg | 0.0025434255516372005 | 11 | 10 |
| 16 | com.github | 0.0023716757161184113 | 27 | 30 |
| 17 | com.microsoft | 0.001985800404030011 | 39 | 25 |
| 18 | org.wikipedia | 0.001929970461409252 | 41 | 14 |
| 19 | be.youtu | 0.0018514249352841851 | 43 | 17 |
| 20 | com.godaddy | 0.0018365196682520119 | 9 | 96 |

### 03-pagerank-check

| k | compared | in_both | rank_correlation | median_gap | worst_gap |
|---|---|---|---|---|---|
| 10 | 10 | 8 | 0.866667 | 0.115133 | 0.636508 |
| 100 | 100 | 76 | 0.776922 | 0.357774 | 2.010534 |
| 1000 | 1000 | 724 | 0.762126 | 0.666881 | 3.261327 |
| 10000 | 10000 | 7408 | 0.813224 | 0.990327 | 6.315977 |
| 100000 | 100000 | 87497 | 0.827299 | 2.907279 | 78.150902 |
| 1000000 | 1000000 | 1000000 | 0.867076 | 9.069096 | 159.171497 |

### 04-harmonic-check

| k | compared | in_both | rank_correlation |
|---|---|---|---|
| 10 | 10 | 8 | 0.6 |
| 100 | 100 | 76 | 0.664314 |
| 1000 | 1000 | 618 | 0.704379 |
| 10000 | 10000 | 7635 | 0.623835 |
| 50000 | 50000 | 50000 | 0.794029 |

### 05-communities

| domains | main_tld | tld_share | top_domains |
|---|---|---|---|
| 311382 | com | 0.476 | com.googleapis, com.google, com.facebook, com.googletagmanager, com.cloudflare |
| 201389 | com | 0.531 | com.squarespace, com.amazonaws, net.secureserver, com.oversightboard, com.livestream |
| 107898 | com | 0.583 | com.godaddy, com.shopify, com.adobe, com.github, com.fb |
| 75913 | de | 0.295 | eu.europa, org.creativecommons, de.strato, org.doi, de.google |
| 54134 | com | 0.305 | com.wordpress, co.t, ly.bit, com.twimg, com.flickr |
| 43289 | jp | 0.401 | cn.gov.miit, com.qq, la.51, com.baidu, com.alicdn |
| 37659 | uk | 0.381 | com.list-manage, uk.org.ico, uk.gov.www, microsoft.cloud, uk.co.bbc |
| 32340 | ru | 0.396 | ru.yandex, me.t, com.vk, com.tildacdn, me.telegram |
| 31888 | fr | 0.364 | net.akamaihd, com.ovh, fr.cnil, com.odoo, fr.gouv.legifrance |
| 26752 | com | 0.451 | com.fbsbx, dev.r2, site.cargo, com.digitaloceanspaces, net.behance |
| 20689 | fi | 0.218 | com.loopia, se.loopia, dk.datatilsynet, com.cookieinformation, se.imy |
| 19218 | it | 0.658 | watch.fb, com.iubenda, it.aruba, it.google, it.garanteprivacy |
| 14405 | com | 0.707 | com.soundcloud, ee.linktr, com.bandcamp, com.bigcartel, to.lnk |
| 12230 | nl | 0.687 | nl.9292, nl.autoriteitpersoonsgegevens, nl.rijksoverheid, com.readspeaker, nl.jouwweb |
| 10814 | ca | 0.548 | ca.canada, ca.kidshelpphone, ca.mediasmarts, ca.nedic, ca.ywcacanada |

### 06-reach

| harmonic_position | name | linked | within_two | within_three |
|---|---|---|---|---|
| 1 | com.googleapis | 4381 | 999999 | 999999 |
| 11 | com.cloudflare | 4973 | 999997 | 999999 |
| 124 | com.npmjs | 46 | 734077 | 999999 |

### 07-propped-up

| pagerank_position | harmonic_position | linked_by | trust_kept |
|---|---|---|---|
| 33 | 365731 | 1959 | 0.2037 |
| 68 | 406299 | 13 | 0.3055 |
| 14 | 148 | 11176 | 0.3059 |
| 82 | 8546 | 2874 | 0.3319 |
| 62 | 3737 | 1275 | 0.3412 |
| 22 | 359 | 13996 | 0.3441 |
| 2168 | 910 | 2101 | 0.3556 |
| 139 | 379964 | 5903 | 0.3807 |
| 508 | 487655 | 319 | 0.381 |
| 74 | 220 | 48424 | 0.386 |
| 121 | 553654 | 283 | 0.3985 |
| 56 | 352045 | 16834 | 0.3999 |
| 135 | 2220 | 1553 | 0.4022 |
| 252 | 16936 | 367 | 0.4046 |
| 99 | 2079 | 3683 | 0.4118 |

Names left out on purpose; run the query to see them.

### 08-home-turf

| tld | links_out | stays_inside | expected |
|---|---|---|---|
| com | 38240963 | 0.5627 | 0.4613 |
| org | 14482899 | 0.2297 | 0.1451 |
| net | 3021947 | 0.0382 | 0.0291 |
| de | 3020297 | 0.4056 | 0.0265 |
| edu | 2682097 | 0.0699 | 0.0253 |
| jp | 2224786 | 0.4724 | 0.0215 |
| uk | 1967793 | 0.2801 | 0.028 |
| ru | 1646849 | 0.3882 | 0.0135 |
| it | 1459495 | 0.3167 | 0.0115 |
| fr | 1432981 | 0.3045 | 0.0155 |

### reach of well-known sites

| name | linked | within_two | within_three |
|---|---|---|---|
| com.github | 49429 | 999999 | 999999 |
| com.nytimes | 0 | 0 | 0 |
| org.arxiv | 6377 | 999909 | 999999 |
| org.commoncrawl | 286 | 945991 | 999999 |
| org.wikipedia | 609992 | 999999 | 999999 |
| uk.co.bbc | 0 | 0 | 0 |

### Checked without Ursa (SciPy and NumPy)

| Check | Result | |
|---|---|---|
| 01: the nine counts | pass | equal |
| PageRank, every domain | pass | worst relative difference 1e-12 |
| 03: top 10 | pass | 8 in both, correlation 0.866667 |
| 03: top 100 | pass | 76 in both, correlation 0.776922 |
| 03: top 1,000 | pass | 724 in both, correlation 0.762126 |
| 03: top 10,000 | pass | 7,408 in both, correlation 0.813224 |
| 03: top 100,000 | pass | 87,497 in both, correlation 0.827299 |
| 03: top 1,000,000 | pass | 1,000,000 in both, correlation 0.867076 |
| reach of com.github | pass | equal |
| reach of com.nytimes | pass | equal |
| reach of org.arxiv | pass | equal |
| reach of org.commoncrawl | pass | equal |
| reach of org.wikipedia | pass | equal |
| reach of uk.co.bbc | pass | equal |
| reach of com.googleapis | pass | equal |
| reach of com.cloudflare | pass | equal |
| reach of com.npmjs | pass | equal |
