# Corporate ownership, ultimate parents and sanctions exposure

Who really owns this company? Which companies are one group? How close is a
customer to a sanctioned party? Compliance, know-your-customer and credit teams
ask these every day, and usually answer them with a graph database or a data
vendor. This use case asks them in SQL, over three public sources: GLEIF's
register of legal entities and their parents, the UK register of people with
significant control (PSC), and OpenSanctions.

> **The committed sample is invented, and there is no real-data run yet.** The
> hosts of all three sources were out of reach when this was built. The sample
> comes from hand-made files in the sources' formats, with planted answers. Its
> numbers show that the queries work. They say nothing about real companies.

> **OpenSanctions is free for non-commercial use only** (CC BY-NC 4.0). Using
> it, or this use case's `mid` data, in a business needs a licence from them.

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
| `nodes.parquet` | `id`, `key` (`lei:`, `gb:` a UK company number, `os:` an OpenSanctions id, `person:` a hash, `psc:` a holder that matched nothing), `kind` (`company` or `person`), `name` (companies only), `country`, `status`, `sanctioned` |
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
| `04-disagreements.sql` | Where the two disagree, who does each put at the top? |
| `05-group-size.sql` | Which ultimate parents have the most entities under them? |
| `06-cycles.sql` | Which entities own themselves through others, and by what route? |
| `07-exposure.sql` | How many entities are held, within three steps, by a sanctioned party? How many hold one? |
| `08-exposed-entities.sql` | Which entities, and which sanctioned party is nearest? |
| `09-exposure-paths.sql` | By which routes is the furthest of them held? |
| `10-chokepoints.sql` | Which entities do all of those routes pass through? |
| `11-hidden-groups.sql` | Which groups does GLEIF show as separate that the other sources join? |
| `12-who-joins-them.sql` | Which holders tie them together? |

## What the sample plants

The letter in each invented LEI (`TEST00FIXTURE000A0..`) is its group.

| Group | Planted | Found by |
|---|---|---|
| A | A chain five levels deep, eight entities in all | 02, 05 |
| B | B2's recorded ultimate parent is B1, one level short of B0 | 03, 04 |
| C | One entity with a direct parent only, one with an ultimate parent only | 03 |
| D | D1, D2 and D3 own each other in a ring; D4 hangs from it | 03, 06 |
| E | A relationship that has ended, and an owner who is politically exposed but not sanctioned: neither may count | 01, 08 |
| F | F0 is sanctioned. F4 is held through F3, which has two routes up to F0 | 07 to 10 |
| H | A sanctioned person owns H1, which owns H2 | 07, 08 |
| J, L, M | Three groups to GLEIF; one person holds all three | 11, 12 |
| K | The subsidiary is sanctioned, not the parent | 07 |
| N | A holding that has ended, and a holder with the same name field but another birth year: neither may join J, L and M | 11, 12 |

`answers.py` holds these answers, worked out by hand, and checks `expected/`
against them.

## Run it

```bash
python3 usecases/ownership/run.py --size sample          # the invented sample, checked
python3 usecases/ownership/answers.py                    # expected/ against the planted answers

# mid: real data, non-commercial use only
python3 usecases/ownership/fetch.py --psc-parts N --accept-non-commercial
python3 usecases/ownership/prep.py --size mid
python3 usecases/ownership/run.py --size mid --report
```

`N` is the number of parts on the
[PSC download page](https://download.companieshouse.gov.uk/en_pscdata.html).
To rebuild the sample: `make_fixture.py`, then `prep.py --size sample`.

### What has been run

- **Run:** the sample, end to end. `fetch.py` and `prep.py --size mid` on the
  invented files, zipped and saved under the names the real ones would have.
- **Not run:** any download, and `prep.py` on any real file.
- **To check first:** the GLEIF column names and the two GLEIF URLs were written
  from memory. `prep.py` stops and prints the header if a column is missing. A
  file downloaded by hand works if saved as `usecase.toml`'s `file` says.
- **Not run:** the DuckDB and NetworkX half of `compare/compare.py`. See
  [`compare/README.md`](compare/README.md).

## Data, licences and people

- **GLEIF golden copy**, Levels 1 and 2: CC0 1.0.
- **Companies House PSC snapshot**: public data that names people, with their
  month and year of birth.
- **OpenSanctions**: CC BY-NC 4.0, non-commercial use only.

No person's name is written to any output. `prep.py` keeps a keyed hash in its
place; for `mid` the key is random and stays in the cache. The names of sole
proprietors in GLEIF are dropped as well. The hash still stands for a real
person, so `mid` is personal data: keep it, its report's `person:` keys and the
raw files out of the repository. The invented files have an id where the
register has a name.
