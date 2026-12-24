## Corporate ownership, ultimate parents and sanctions exposure: mid, ursa 0.17.0-dev (e00425e16)

- Data: `<cache>/mid` (GLEIF golden copy published 2026-12-24 08:00 UTC, all of it; no other source)
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T16:15:18Z; total 5.4 s. The machine was shared with other work, so times are rough

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.23 | 0.04 | 0.01 | 0.05 |  |  |
| 01-shape | ok | 0.16 | 0.10 | 0.04 | 0.10 | gleif branch 2023 2023 1491 0 |  |
| 02-ultimate-parent | ok | 0.70 | 0.91 | 0.31 | 0.38 | lei:54930026L42F0R06CU47 lei:6SHGI4ZS... |  |
| 03-check-against-gleif | ok | 0.37 | 0.68 | 0.10 | 0.28 | 1 same ultimate parent 115512 31934 |  |
| 04-disagreements | ok | 0.76 | 1.39 | 0.12 | 0.30 | 1 the record names a company part-way... |  |
| 05-group-size | ok | 0.59 | 1.05 | 0.83 | 1.02 | lei:IGJSJL3JD5P30I6NJZ34 MORGAN STANL... |  |
| 06-cycles | ok | 1.23 | 2.35 | 0.59 | 0.66 | lei:5493003WY5Z3H8SNIN46 2 1287992 > ... |  |
| 13-disagreeing-tops | ok | 0.80 | 1.52 | 0.20 | 0.39 | lei:549300RJIC678ZPVWG08 MORGAN STANL... |  |
| 14-levels | ok | 0.15 | 0.19 | 0.03 | 0.22 | 1 100315 42720 |  |
| 15-why-no-parent | ok | 0.27 | 0.56 | 0.08 | 0.14 | NATURAL_PERSONS 1248373 5 |  |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.

## Skipped

- `07-exposure`: needs opensanctions, which this data was built without.
- `08-exposed-entities`: needs opensanctions, which this data was built without.
- `09-exposure-paths`: needs opensanctions, which this data was built without.
- `10-chokepoints`: needs opensanctions, which this data was built without.
- `11-hidden-groups`: needs psc, which this data was built without.
- `12-who-joins-them`: needs psc, which this data was built without.

## Answers

### 01-shape

| source | relation | links | held | holders | with_a_share |
| --- | --- | --- | --- | --- | --- |
| gleif | branch | 2023 | 2023 | 1491 | 0 |
| gleif | direct | 128107 | 128107 | 52645 | 0 |
| gleif | fund | 227964 | 163742 | 21337 | 0 |
| gleif | ultimate | 134298 | 134298 | 39362 | 0 |

### 02-ultimate-parent

| entity | ultimate_parent | ultimate_parent_name | levels |
| --- | --- | --- | --- |
| lei:54930026L42F0R06CU47 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 9 |
| lei:549300BJIXZ71FFMJJ46 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 9 |
| lei:549300K4B04A7LZKOB78 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 9 |
| lei:549300L2J7A36CA16L31 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 9 |
| lei:549300QAYFK0267GSJ26 | lei:U4LOSYZ7YG4W3S5F2G91 | STANDARD CHARTERED PLC | 9 |
| lei:5493001CI2FXPXJJNO42 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 8 |
| lei:5493001PB08FDPLMNX72 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 8 |
| lei:5493004M2NZ5BJV2SO04 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 8 |
| lei:549300B8EF8PT7W8LJ51 | lei:U4LOSYZ7YG4W3S5F2G91 | STANDARD CHARTERED PLC | 8 |
| lei:549300EDK725PZ5VWX13 | lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 8 |

### 03-check-against-gleif

| outcome | entities | with_a_lapsed_lei |
| --- | --- | --- |
| 1 same ultimate parent | 115512 | 31934 |
| 2 different ultimate parent | 5034 | 2449 |
| 3 walk finds one, GLEIF records none | 7557 | 2950 |
| 4 walk never ends (a cycle) | 4 | 3 |
| 5 GLEIF records one, but no direct parent | 13751 | 4687 |

### 04-disagreements

| reason | entities | walked_tops | with_a_lapsed_lei | top_parent_has_no_lei | top_parent_not_public | top_says_it_is_the_top |
| --- | --- | --- | --- | --- | --- | --- |
| 1 the record names a company part-way up the walk | 320 | 149 | 255 | 60 | 3 | 257 |
| 2 the walked top records the same ultimate parent, but no direct one | 2569 | 923 | 702 | 1826 | 742 | 1 |
| 3 the walked top records another ultimate parent | 36 | 22 | 27 | 20 | 16 | 0 |
| 4 the recorded top is elsewhere under the walked top | 10 | 6 | 9 | 4 | 0 | 6 |
| 5 the recorded top has a parent of its own | 4 | 4 | 3 | 1 | 1 | 2 |
| 6 the walked top records no parent, and the recorded one is in a separate group | 2095 | 1249 | 1453 | 238 | 249 | 1429 |

### 05-group-size

| ultimate_parent | name | entities_under_it | levels | countries |
| --- | --- | --- | --- | --- |
| lei:IGJSJL3JD5P30I6NJZ34 | MORGAN STANLEY | 778 | 8 | 39 |
| lei:9DJT3UXIJIZJI4WXO774 | BANK OF AMERICA CORPORATION | 722 | 5 | 15 |
| lei:6SHGI4ZSSLCXXQSBB395 | CITIGROUP INC. | 704 | 9 | 68 |
| lei:W38RGI023J3WT1HWRP32 | Siemens Aktiengesellschaft | 565 | 3 | 72 |
| lei:R0MUWSFPU8MPRO8K5P83 | BNP PARIBAS | 519 | 6 | 56 |
| lei:MLU0ZO3ML4LN2LL2TL39 | HSBC HOLDINGS PLC | 447 | 7 | 47 |
| lei:784F5XWPLTWKTBV3E584 | THE GOLDMAN SACHS GROUP, INC. | 438 | 7 | 31 |
| lei:529900K9B0N5BT694847 | Allianz SE | 406 | 4 | 55 |
| lei:7LTWFZYICNSX8D621K86 | DEUTSCHE BANK AKTIENGESELLSCHAFT | 404 | 3 | 45 |
| lei:O2RNE8IBXP4R0TD8PU41 | SOCIETE GENERALE | 368 | 4 | 66 |
| lei:0TMBS544NMO7GLCE7H90 | ABERDEEN GROUP PLC | 365 | 4 | 25 |
| lei:549300PPXHEU2JF0AM85 | LLOYDS BANKING GROUP PLC | 344 | 4 | 15 |
| lei:2138005O9XJIJN4JPN90 | NATWEST GROUP PLC | 315 | 7 | 31 |
| lei:549300TRUWO2CD2G5692 | UNICREDIT, SOCIETA' PER AZIONI | 307 | 3 | 22 |
| lei:F5WCUMTUM4RKZ1MAIE39 | AXA | 304 | 7 | 28 |
| lei:O4QK7KMMK83ITNTHUG69 | Aegon Ltd. | 285 | 4 | 14 |
| lei:549300X5UKJVE386ZB61 | ASSICURAZIONI GENERALI SOCIETA' PER AZIONI | 269 | 4 | 29 |
| lei:529900MUF4C20K50JS49 | Münchener Rückversicherungs-Gesellschaft Aktiengesellschaft in München | 268 | 3 | 36 |
| lei:2138001YYBULX5SZ2H24 | SCHRODERS LIMITED | 262 | 5 | 28 |
| lei:9695005MSX1OYEMGDF46 | BPCE | 247 | 5 | 26 |

### 06-cycles

| entity | hops | route_by_id |
| --- | --- | --- |
| lei:5493003WY5Z3H8SNIN46 | 2 | 1287992 > 1478062 > 1287992 |
| lei:549300EYI6SKBDJ6MN91 | 2 | 1444905 > 1545257 > 1444905 |
| lei:549300GQIS1PNPSKCJ58 | 2 | 1478062 > 1287992 > 1478062 |
| lei:549300LFMTIIB6GGZG53 | 2 | 1545257 > 1444905 > 1545257 |

### 13-disagreeing-tops

| by_walking | by_walking_name | by_gleif_record | by_gleif_record_name | reason | entities |
| --- | --- | --- | --- | --- | --- |
| lei:549300RJIC678ZPVWG08 | MORGAN STANLEY DOMESTIC HOLDINGS, LLC | lei:IGJSJL3JD5P30I6NJZ34 | MORGAN STANLEY | 2 the walked top records the same ultimate parent, but no direct one | 199 |
| lei:549300DROSYZFL55QA16 | SREIT MULTIFAMILY HOLDINGS, L.L.C. | lei:5493001K8NJSB0VWJ635 | STARWOOD REAL ESTATE INCOME TRUST, INC. | 2 the walked top records the same ultimate parent, but no direct one | 102 |
| lei:FY3O3L8GSDIMQ51Q5H26 | TRANSAMERICA CORPORATION | lei:O4QK7KMMK83ITNTHUG69 | Aegon Ltd. | 2 the walked top records the same ultimate parent, but no direct one | 68 |
| lei:378900D8BACEFA2DF321 | Sanlam Collective Investments (RF) Pty Ltd | lei:37890014418406D9FC23 | Sanlam Limited | 2 the walked top records the same ultimate parent, but no direct one | 60 |
| lei:8945004GFMMRBOR2Q659 | BEKKEN INVEST AS | lei:5967007LIEEXZX8NJK85 | BEVEST ASA | 1 the record names a company part-way up the walk | 42 |
| lei:2549005ZR4OE30SSQ633 | GRUPO FINANCIERO BBVA BANCOMER, S.A. DE C.V. | lei:K8MS7FD7N5Z2WQ51AZ71 | BANCO BILBAO VIZCAYA ARGENTARIA SOCIEDAD ANONIMA | 6 the walked top records no parent, and the recorded one is in a separate group | 40 |
| lei:4469000001C3UL0OG539 | SURA INVESTMENT MANAGEMENT MEXICO SA DE CV SOCIEDAD OPERADORA DE FONDOS DE INVERSION | lei:549300AC1Q176TZL0305 | GRUPO DE INVERSIONES SURAMERICANA S.A. | 2 the walked top records the same ultimate parent, but no direct one | 36 |
| lei:5493004SHNXEHHZ58X76 | Santander Consumer USA Holdings Inc. | lei:5493006QMFDDMYWIAM13 | BANCO SANTANDER S.A. | 6 the walked top records no parent, and the recorded one is in a separate group | 35 |
| lei:254900CX4GZFMWROXU45 | EQUITY WEALTH SOLUTIONS LIMITED | lei:254900W7U7O00MW85O90 | Ganado Trustees & Fiduciaries Limited | 6 the walked top records no parent, and the recorded one is in a separate group | 33 |
| lei:300300E1006744000068 | 中信证券股份有限公司 | lei:2549006I3Q3M98KHOT11 | CITIC Limited | 2 the walked top records the same ultimate parent, but no direct one | 30 |
| lei:259400LHRL5AUI6F1F70 | ECHO INVESTMENT SPÓŁKA AKCYJNA | lei:529900M6CHQ9RL7DMZ45 | DAYTON-Invest Korlátolt Felelősségű Társaság | 2 the walked top records the same ultimate parent, but no direct one | 26 |
| lei:549300ZQEL7AUTEFKT81 | BSREP III-A Pegasus Sub L.P. | lei:C6J3FGIWG6MBDGTE8F80 | BROOKFIELD CORPORATION | 6 the walked top records no parent, and the recorded one is in a separate group | 24 |
| lei:969500J9PSXBYNQBKB95 | TQN SOLAR | lei:529900S21EQ1BO4ESM68 | TotalEnergies SE | 2 the walked top records the same ultimate parent, but no direct one | 23 |
| lei:549300HOGQ7E0TY86138 | RSA INSURANCE GROUP LIMITED | lei:5493009LXGE7Y4U9OY43 | Intact Financial Corporation | 6 the walked top records no parent, and the recorded one is in a separate group | 22 |
| lei:4469000001C52XYRGF66 | SCOTIA FONDOS SOCIEDAD ANONIMA DE CAPITAL VARIABLE SOCIEDAD OPERADORA DE FONDOS DE INVERSION GRUPO FINANCIERO SCOTIABANK INVERLAT | lei:L3I9ZG2KFGXZ61BMYR72 | THE BANK OF NOVA SCOTIA | 2 the walked top records the same ultimate parent, but no direct one | 20 |
| lei:549300U86HFZCO8DHK93 | Skanska Central Europe Holding AB | lei:549300UINV5RINHGMG07 | Skanska AB | 6 the walked top records no parent, and the recorded one is in a separate group | 20 |
| lei:54930028FJ1J7W7Q9G29 | BORALEX | lei:5493004UT7HNQU2SVR90 | BORALEX INC. | 6 the walked top records no parent, and the recorded one is in a separate group | 19 |
| lei:5299001JPPT2QFTV5D76 | ams-OSRAM AG | lei:549300UH52ZS8O00MO03 | OSRAM GmbH | 1 the record names a company part-way up the walk | 18 |
| lei:5493006TOYTR4U3F8345 | Castleblack Mezz Borrower A, LLC | lei:549300XG87L902AGBO89 | DIGITALBRIDGE GROUP, INC. | 2 the walked top records the same ultimate parent, but no direct one | 18 |
| lei:254900CIGWSUUJPAXP93 | Amazon Data Services, Inc. | lei:ZXTILKJKG63JELOEG630 | AMAZON.COM, INC. | 2 the walked top records the same ultimate parent, but no direct one | 17 |

### 14-levels

| levels | entities | groups |
| --- | --- | --- |
| 1 | 100315 | 42720 |
| 2 | 20353 | 5325 |
| 3 | 4685 | 916 |
| 4 | 1980 | 212 |
| 5 | 470 | 61 |
| 6 | 199 | 19 |
| 7 | 56 | 8 |
| 8 | 40 | 3 |
| 9 | 5 | 2 |

### 15-why-no-parent

| says | entities | records_an_ultimate_parent |
| --- | --- | --- |
| NATURAL_PERSONS | 1248373 | 5 |
| NON_CONSOLIDATING | 1125364 | 22 |
| NO_KNOWN_PERSON | 675484 | 3 |
| NO_LEI | 128500 | 9963 |
| gives a direct parent | 128107 | 120547 |
| no parent and no reason | 121813 | 27 |
| NON_PUBLIC | 110159 | 3730 |
| CONSENT_NOT_OBTAINED | 1383 | 1 |
| BINDING_LEGAL_COMMITMENTS | 182 | 0 |
| DETRIMENT_NOT_EXCLUDED | 162 | 0 |
| DISCLOSURE_DETRIMENTAL | 149 | 0 |
| LEGAL_OBSTACLES | 111 | 0 |
