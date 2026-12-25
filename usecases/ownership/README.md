# Corporate ownership, ultimate parents and sanctions exposure

Who really owns this company? Which companies are one group? How close is a
customer to a sanctioned party? Compliance, know-your-customer and credit teams
ask these every day, and usually answer them with a graph database or a data
vendor. This use case asks them in SQL, over three public sources: GLEIF's
register of legal entities and their parents, the UK register of people with
significant control (PSC), and OpenSanctions.

> **What is real here.** The `mid` run is all of GLEIF, published on 2026-12-24:
> 3,539,787 entities. OpenSanctions was added to it on 2026-12-25 (queries 07 to
> 10, [below](#what-opensanctions-adds)). The UK register has not been run, so
> hidden groups (queries 11 and 12) have only been tested on invented data. The
> committed sample
> has two parts: `sample/` is invented, with planted answers, and `sample/gleif/`
> is a small real cut of GLEIF.

> **OpenSanctions is free for non-commercial use only** (CC BY-NC 4.0). Using
> it, or a `mid` built with it, in a business needs a licence from them. GLEIF
> alone has no such limit.

## What OpenSanctions adds

Data from [OpenSanctions.org](https://www.opensanctions.org/), CC BY-NC 4.0: its
`default` collection as published on 2026-12-25 (3,969,890 entities). One run,
with `ursa 0.18.0-dev (4e31214b9)` on 4 CPUs. Only counts are given here, and
its report is not committed, so that taking the source out leaves no row of it
behind ([how](#taking-opensanctions-out)).

- It has 112,316 current ownership records (101,876 more have ended and are
  left out). They bring in 87,603 companies that GLEIF does not hold and 18,406
  people. 851 entities in GLEIF are themselves sanctioned.
- 38,588 sanctioned entities matched no company and have no ownership record,
  so the graph cannot say anything about them.
- **How far exposure reaches** (query 07), counting entities by their shortest
  distance to a sanctioned party:

  | | 1 step | 2 steps | 3 steps |
  |---|---:|---:|---:|
  | Held by a sanctioned party | 19,566 | 8,226 | 1,227 |
  | Holds a sanctioned party | 6,694 | 836 | 65 |

- Queries 07 to 10 each took 0.3 to 0.5 s and under 0.4 GB. `prep.py` took 133 s
  for GLEIF and OpenSanctions together.
- Not checked: no other engine or reference was run on these four queries at
  this size. On the invented sample they match the planted answers.

A person is never identified. OpenSanctions' id for a person often is a
Wikidata id, so `prep.py` keeps a keyed hash of it, as it does for the UK
register. A company keeps its `os:` id.

## What GLEIF shows

Every number here is from
[the mid report](reports/2026-12-24-cloud-4cpu-16gb-mid-0.17.0-dev.md), or worked out from it,
except where the text says it was read by hand.

**Few entities name a parent.** 128,107 of the 3,539,787 give a direct parent, and
134,298 an ultimate one. The rest mostly say why not: 1,248,373 are controlled by
people, 1,125,364 have no parent that consolidates them, and 675,484 know of no
controlling person. 128,500 have a parent with no LEI. A parent here is the one
that consolidates the entity in its accounts, which is not the same as every
owner.

**Walking up agrees with GLEIF's own answer for 95.8% of entities.** Of the
120,546 that have both a walked top and a recorded ultimate parent, 115,512 agree
and 5,034 do not. The reasons, from GLEIF's own records (query 04):

| Why they differ | Entities |
|---|---:|
| The walked top has no direct parent record, but records the same ultimate parent | 2,569 |
| The walked top records no parent at all, and the entity names a separate group | 2,095 |
| The entity's record names a company part-way up the walk | 320 |
| The walked top records yet another ultimate parent | 36 |
| The recorded top is elsewhere under the walked top | 10 |
| The recorded top has a parent of its own | 4 |

- *The first row is a missing step, not a dispute.* The company at the top of the
  walk says its direct parent has no LEI (1,826 entities) or is not public (742),
  so the walk has to stop, and then names the same ultimate parent. Morgan
  Stanley Domestic Holdings, with 199 entities, is the largest. Taking the walked
  top's own ultimate parent as one more step would settle all 2,569, and lift
  agreement to 98.0% (118,081 of 120,546).
- *In the second row the subsidiary knows more than the company above it.* 1,429
  of the 2,095 sit under a company that says it has no parent to report, while
  they name one: Banco Santander above Santander Consumer USA, Intact above RSA,
  Skanska AB above Skanska Central Europe. Forty pairs were read by hand; in 17
  the two names are plainly one group, and the others cannot be told from names.
- *Old records are part of it.* 48.6% of the entities that disagree have a lapsed
  LEI (2,449 of 5,034), against 27.6% of those that agree (31,934 of 115,512).

**Two kinds of entity have only one of the two.** 7,557 have a walked top and no
recorded one. 13,751 are the reverse: a recorded ultimate parent and no direct
one, mostly because the direct parent has no LEI (9,963) or is not public (3,730).

**Groups are shallow.** 100,315 of the 128,103 entities with a walked top are one
step below it. The deepest chains are nine steps: four entities under Citigroup
and one under Standard Chartered. The largest groups are banks: Morgan Stanley
(778 entities), Bank of America (722) and Citigroup (704). These count only
entities with an LEI and an unbroken chain, so they are floors: Morgan Stanley's
leaves out the 199 above.

**There are two ownership rings**, each of two companies that name the other as
direct parent. Both look like filing errors, not cross-holdings: three of the
four LEIs have lapsed, and the fourth is retired (read by hand).

## The graph

- **Nodes** are companies and people. **Edges** run from what is owned to its
  owner, so following an edge goes up.
- `gleif` has the LEI entities and their direct parents: what GLEIF alone shows.
- `control` has every node and every kind of ownership link, from all three
  sources. Fund management is left out, as it is not ownership. GLEIF's
  ultimate-parent records are left out too, as they would be shortcuts past the
  companies in between; the queries use them only to check the walk.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `key` (`lei:`, `gb:` a UK company number, `os:` an OpenSanctions id of a company, `person:` a hash, `psc:` a holder that matched nothing), `kind` (`company` or `person`), `name` (only of companies that hold another), `country`, `status`, `sanctioned`, `registration` (the LEI's: `ISSUED`, `LAPSED`, ...), `no_direct_parent` and `no_ultimate_parent` (the reason GLEIF has for there being none) |
| `edges.parquet` | `src` (owned), `dst` (owner), `relation` (`direct`, `ultimate`, `branch`, `fund`, `psc`, `owner`), `source`, `share_min` and `share_max` (percent, where the source gives one) |

### What the graph simplifies

- **A step is not a share.** Exposure counts steps, not percentages. GLEIF
  records consolidation without a share, and the PSC register gives bands, so
  this is not a test of the 50 percent rule that sanctions authorities apply.
  Being held by a sanctioned party here is a reason to look, not a finding.
- **People are matched by name and birth month.** The PSC register gives one
  person a new id at each company. `prep.py` joins them on name plus month and
  year of birth. Two people who share all three would be merged, and one person
  whose name is spelled two ways would be split. Treat a hidden group as a lead.
- **Every LEI is a node**, including retired, duplicate and annulled ones, as
  GLEIF publishes them. Only active relationships are edges.
- **Companies are matched by LEI or UK company number, never by name.** A match
  that needs a name is missed.
- **The PSC register is read upwards** from companies that are already in the
  graph. UK companies that no LEI entity leads to are not in it.

## Questions

| Query | Question |
|---|---|
| `01-shape.sql` | How many links does each source bring, and of what kind? |
| `02-ultimate-parent.sql` | Who is at the top of the chain, for the entities furthest from it? |
| `03-check-against-gleif.sql` | Does walking the direct parents reach the ultimate parent GLEIF records? |
| `04-disagreements.sql` | Where the two disagree, why? |
| `05-group-size.sql` | Which ultimate parents have the most entities under them? |
| `06-cycles.sql` | Which entities own themselves through others, and by what route? |
| `07-exposure.sql` | How many entities are held, within three steps, by a sanctioned party? How many hold one? |
| `08-exposed-entities.sql` | Which entities, and which sanctioned party is nearest? |
| `09-exposure-paths.sql` | By which routes is the furthest of them held? |
| `10-chokepoints.sql` | Which entities do all of those routes pass through? |
| `11-hidden-groups.sql` | Which groups does GLEIF show as separate that the other sources join? |
| `12-who-joins-them.sql` | Which holders tie them together? |
| `13-disagreeing-tops.sql` | Which pairs of tops account for the most disagreements? |
| `14-levels.sql` | How far below its ultimate parent does an entity sit? |
| `15-why-no-parent.sql` | How many entities give a direct parent, and what reason do the others give? |

07 to 10 need OpenSanctions, and 11 and 12 need the UK register. On data built
without them, `run.py` skips those queries and says why.

## What the invented sample plants

The letter in each invented LEI (`TEST00FIXTURE000A0..`) is its group.

| Group | Planted | Found by |
|---|---|---|
| A | A chain five levels deep, eight entities in all | 02, 05 |
| B | B2's recorded ultimate parent is B1, one level short of B0 | 03, 04, 13 |
| C | One entity with a direct parent only, one with an ultimate parent only, whose direct parent has no LEI | 03, 15 |
| D | D1, D2 and D3 own each other in a ring; D4 hangs from it | 03, 06 |
| E | A relationship that has ended, and an owner who is politically exposed but not sanctioned: neither may count | 01, 08 |
| F | F0 is sanctioned. F4 is held through F3, which has two routes up to F0 | 07 to 10 |
| H | A sanctioned person owns H1, which owns H2 | 07, 08 |
| J, L, M | Three groups to GLEIF; one person holds all three | 11, 12 |
| K | The subsidiary is sanctioned, not the parent | 07 |
| N | A holding that has ended, and a holder with the same name field but another birth year: neither may join J, L and M | 11, 12 |

`answers.py` holds these answers, worked out by hand, and checks `expected/`
against them.

## The real cut

`sample/gleif/` is 14 whole groups, 840 entities, from the same publish as `mid`.
They were picked because each shows something: the nine-step chain under Standard
Chartered, both ownership rings, and every reason in the table above. So its
counts say nothing about GLEIF as a whole. `expected/gleif/` holds its answers.
`compare/compare.py` checks the walk, the outcomes, the reasons and the rings with
DuckDB and NetworkX.

## Run it

```bash
python3 usecases/ownership/run.py --size sample          # both samples, checked
python3 usecases/ownership/answers.py                    # expected/ against the planted answers

# mid, GLEIF alone: a 607 MB download, free for any use
python3 usecases/ownership/fetch.py
python3 usecases/ownership/prep.py --size mid
python3 usecases/ownership/run.py --size mid --report

# mid with all three sources: non-commercial use only
python3 usecases/ownership/fetch.py --psc-parts N --accept-non-commercial
```

`N` is the number of parts on the
[PSC download page](https://download.companieshouse.gov.uk/en_pscdata.html).
`prep.py` uses whichever of the two extra sources it finds. To rebuild the
samples: `make_fixture.py` and `prep.py --size sample`, and `prep.py --size
gleif-sample` after `fetch.py`.

### What has been run

- **Run:** both samples, and the GLEIF half of `fetch.py`, `prep.py --size mid`
  and `run.py --size mid`, on the real files. The comparison, on the samples and
  on `mid`: see [`compare/README.md`](compare/README.md).
- **Run once, on 2026-12-25:** OpenSanctions: its download, `prep.py --size mid`
  with it, and queries 07 to 10.
- **Not run:** the download of the UK register, and `prep.py` on a real file
  from it. Its address is unchecked.

## In the Console

[`console-demo/`](console-demo/README.md) is a demo of the Ursa Console on the
real cut: a person and an agent ask who controls a company, and what hangs on it.

## Data, licences and people

- **GLEIF golden copy**, Level 1, Level 2 and the reporting exceptions: CC0 1.0.
  GLEIF's terms page could not be opened from where this was built, so this is
  from a web search's extract of it. Check
  [the page](https://www.gleif.org/en/meta/lei-data-terms-of-use) before
  publishing.
- **Companies House PSC snapshot**: public data that names people, with their
  month and year of birth.
- **OpenSanctions**: CC BY-NC 4.0, non-commercial use only. Anything published
  from it must credit it: "Data from OpenSanctions.org, CC BY-NC 4.0", with a
  link to <https://www.opensanctions.org/>. Their
  [free use page](https://www.opensanctions.org/docs/commercial/exemption/)
  says "any use inside a for-profit business requires a data license" (read on
  2026-12-25).

### Taking OpenSanctions out

It is an optional source, so the rest of the study does not depend on it.
Nothing from it is committed: `fetch.py` downloads it only with
`--accept-non-commercial`, and it stays in the cache. If the terms stop
fitting, for example because Ursa is used commercially, remove:

1. the cache's `raw/entities.ftm.json` and any `mid` built with them (build
   `mid` again without the flag);
2. queries 07 to 10 and their `expected/` files, the `opensanctions` source and
   its `[needs]` lines in `usecase.toml`, and the flag in `fetch.py`;
3. any report under `reports/`, and any part of `post.md` or of a published
   post, that was made from a run with OpenSanctions.

The invented sample only copies the format, and holds no OpenSanctions row.

No person's name from the UK register or OpenSanctions is written to any output.
`prep.py` keeps a keyed hash in its place; for `mid` the key is random and stays
in the cache. The hash still stands for a real person, so a `mid` with those
sources is personal data: keep it, its report's `person:` keys and the raw files
out of the repository. The invented files have an id where the register has a
name.

GLEIF has sole proprietors, whose legal name is a person's. `prep.py` drops the
name of every entity in that category (137,644 in this publish) and of 589 more
that are filed as something else but have a sole trader's legal form. It keeps
names only for entities that hold another, as the queries show no others. A
family company or trust can still be named after someone, so look before
publishing a name from outside the largest groups.
