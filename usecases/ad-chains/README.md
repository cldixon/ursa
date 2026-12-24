# AD supersession chains and fleet exposure

An airworthiness directive (AD) is a legally binding FAA rule: find this
fault on these aircraft and fix it. When the FAA learns more it issues a new
AD that supersedes the old one, and that one may be superseded in turn. A
fleet manager has two questions. Which ADs are in force for the aircraft we
operate? And where did each one come from, so that work signed off under an
older number can be found?

> **The committed sample is made up.** plane-text's data was not reachable
> from the session that wrote this, so `sample/` is a fixture with planted
> answers. It shows that the queries are right. It says nothing about real
> ADs, aircraft or companies. The `mid` size, on real data, has not been run.
>
> **This is not a compliance tool.** An AD's applicability also depends on
> serial numbers, installed equipment, engines and work already done, none of
> which is here.

## The graph

Four kinds of node and four kinds of edge, in one property graph (`fleet`):

| Edge | From, to | Read from |
|---|---|---|
| `supersedes` | AD to the older AD it replaced | `supersedes` on the newer AD or `superseded_by` on the older; `stated_by` says which |
| `applies_to` | AD to model | the AD's `make` and `model` text; `rule` says how it was matched |
| `registered_as` | aircraft to model | the registry's `make` and `model` |
| `operated_by` | aircraft to operator | the registered owner, when it is an organization |

No edge has a weight. `chains` is the `supersedes` edges alone. `related`
joins two ADs that share a model, weighted by the Jaccard similarity of their
models (`bipartite_projection`).

| File | Columns |
|---|---|
| `ads.parquet` | `id` (YYYY-BB-NN, with R1 and so on for a revision), `effective_date`, `subject`, `in_data` (false for an AD that others mention and the data lacks) |
| `models.parquet` | `id` (make and model), `make`, `model` |
| `aircraft.parquet` | `id` (N-number), `year_built` |
| `operators.parquet` | `id` (the name, normalized), `owner_type` |
| `supersedes`, `applies_to`, `registered_as`, `operated_by` | `src`, `dst`, and `stated_by` or `rule` |
| `model_map.parquet` | every spelling of a make and model, what it became, and by which rule |
| `rejects.parquet` | links between ADs that were left out, and why |

An AD is **in force** here when it is in the data and nothing supersedes it.
ADs that were withdrawn or rescinded without a successor would still count,
because no column we know of says so.

### Making the text match

`normalize.py` and `makes.csv` do the matching. `python3
usecases/ad-chains/normalize.py` runs their self-test.

- **Makes:** upper case, no punctuation, no "Inc." or "Company", then
  `makes.csv` for names that changed. For "X (Type Certificate Previously
  Held by Y)" the make is Y.
- **Models in the registry:** one spelling per model (`T-12A`, `t 12a` and
  `T12A` are one). For Boeing, a customer code is read as its series, so
  737-3H4 is 737-300.
- **Models in an AD:** lists with shorthand ("737-100, -200 and -300").
  "Series" takes in every model that starts with the name.
- **The rule is kept.** `exact`, `series` and `all models` come from the
  text. `family, a guess` is a bare name that is no model by itself but
  starts others. `no aircraft` is a model nobody has registered, which is
  also where engine and propeller ADs land. `unmatched` text could not be
  read. Query 11 lists the last three.
- **Makes no AD names** are counted and not written out: the make of a
  home-built aircraft is often its builder's name.

The rows of `makes.csv` marked `real` were written from general knowledge and
have never met real data. Expect to add to them after the first `mid` run.

### Three things the data can't say

- **The registry has owners, not operators.** An airliner owned by a leasing
  company or a bank as trustee is filed under that company. For a real fleet,
  replace `operated_by` with the operator's own list of N-numbers.
- **A supersession can be partial.** An edge says one AD replaced another, not
  whether every aircraft moved with it.
- **A chain that can't be right is cut.** A link from an AD to itself, or to
  one with a later number, is left out and listed in `rejects.parquet`. This
  also keeps the graph free of cycles, which `longest_path` needs.

## Questions

| Query | Question |
|---|---|
| `01-in-force.sql` | How many ADs are still in force, and how many of those replaced an earlier one? |
| `02-chain-ends.sql` | Which ADs in force stand at the end of a chain, and what did each replace? (`hop`) |
| `03-history.sql` | What is the full history of one AD, back to the first? (`GRAPH_TABLE` with `{1,}`) |
| `04-line-to-first.sql` | By which line does it go back to its very first AD? (`shortest_path`) |
| `05-fleet-exposure.sql` | For one operator, which ADs are in force on each aircraft it operates? (`GRAPH_TABLE` over three kinds of edge) |
| `06-records-to-keep.sql` | Which superseded ADs stand behind those, to look for in old records? (`hop` from a set, `per_seed => false`) |
| `07-models.sql` | Which models have the most ADs in force, and how many aircraft do those reach? |
| `08-longest-chain.sql` | What is the longest chain? (`longest_path`) |
| `09-families.sql` | Which ADs belong together because they name the same models? (`bipartite_projection`, `connected_components`, `leiden`) |
| `10-text-matching.sql` | How much of the make and model text was matched, and by which rule? |
| `11-left-over.sql` | Which text could not be used, and has to be read by a person? |

Queries 03 to 06 need one AD or one operator. `setup.sql` picks them by rule
(the AD in force with the most history, the organization with the most
aircraft) so that they run on any size; put your own in `chosen_ad` and
`chosen_operator`.

## The planted answers

`fixture.py` builds the chains and the fleet first, writes the truth to
`sample/truth.json`, and only then spells everything badly. `check_truth.py`
works out the answers from `truth.json` in plain Python, without Ursa,
`normalize.py` or `prep.py`, and compares them with `expected/`: 21 checks,
all passing. Planted by hand:

- a straight chain of six ADs, five steps long;
- seven ADs in two lines that merge, where one AD supersedes two. It has more
  history than the straight chain (six earlier ADs) and is less deep (four
  steps), so queries 02 and 08 give different ADs;
- one AD superseded by two;
- links written on one side only, an AD that supersedes one the data lacks,
  and one superseded by an AD the data lacks;
- a revision (R1), a two-digit year, and a correction published as a second
  row;
- three bad links: to itself, to a later AD, and text with no number;
- two ADs that name models of two or three families, so that connected
  groups (7) and Leiden's families (10) differ;
- an engine AD, a model no aircraft has, and model text nobody could parse.

## Run it

```bash
cargo build --release -p ursa-cli
python3 usecases/ad-chains/run.py --size sample          # the committed sample, checked
python3 usecases/ad-chains/check_truth.py                # expected/ against the planted truth

# mid: every AD and the whole registry. NOT RUN YET.
# First set the snapshot in usecase.toml (two `path` lines).
python3 usecases/ad-chains/fetch.py --base <where plane-text's files are>
python3 usecases/ad-chains/prep.py --size mid
python3 usecases/ad-chains/run.py --size mid --report
python3 usecases/ad-chains/answers.py --size mid >> usecases/ad-chains/reports/<that report>.md
```

**What was run:** `fixture.py`, `prep.py --size sample`, `run.py --size
sample`, `check_truth.py` and `compare.py` on the sample. `fetch.py` and
`prep.py --size mid` were run on a copy of the fixture, served from a local
web server, with some columns as lists. **What was not:** anything on
plane-text's files, and `fetch.py` with an `s3://` address.

## Assumed columns

plane-text's schema (`src/plane_text/faa_ads.py`) could not be read either.
The issue names `make`, `model`, `supersedes` and `superseded_by`. Everything
else is a guess. To correct one, edit `[columns]` in `usecase.toml`; `prep.py`
stops and lists the file's columns when a name is wrong. `""` means the file
has no such column.

| Table | Assumed |
|---|---|
| `ad-final-rules` | One row per AD, or more than one when a rule was corrected; the row with the latest `effective_date` wins, and the later row of a tie |
| | `ad_number`: text such as `2011-04-07`, `98-02-08` or `2004-05-11 R1`, anywhere in the cell |
| | `effective_date`: a date, or text that sorts as one; may be missing |
| | `subject`: a short title; may be missing |
| | `make`: text, or a list; semicolons between makes |
| | `model`: text, or a list, as the AD words it |
| | `supersedes`, `superseded_by`: text or a list, holding any number of AD numbers |
| `aircraft` | One row per aircraft, from the description of URSA-110 (the pipeline may not exist yet) |
| | `n_number`: with or without the leading N |
| | `make`, `model`: text as `ACFTREF` has it, the series included in `model` |
| | `year_manufactured`: a number or text; may be missing |
| | `owner_type`: decoded to words. `Corporation`, `LLC`, `Government` and `Non-Citizen Corporation` count as organizations |
| | `owner_name`: missing for people. `prep.py` drops the name of any owner of another type even if it is there |
| Paths | `processed/faa-ads/<snapshot>/ad-final-rules.parquet` and `processed/faa-registry/<snapshot>/aircraft.parquet` in the bucket |

A trust can be registered as a corporation under a person's name, so look over
the operator names in a `mid` report before committing it.

## Comparison

`compare/compare.py` asks six of these questions of DuckDB (recursive CTEs)
and NetworkX, each cell its own process, every answer checked against Ursa's.
On the sample every check passes
([report](reports/2026-12-24-cloud-4cpu-16gb-sample-0.17.0-dev-compare.md)).
Its times are of little use: the sample is tiny, Ursa's times include process
start while the others leave out imports, and the machine was busy with other
work. Ursa's were the longest of the three on every question. The comparison worth reading is on `mid`, which
is still to come. `compare/README.md` has each engine's quirks.

## What was awkward

Found with Ursa 0.17.0-dev (e00425e), and worked around in the SQL here:

- **Query 05 picks the operator outside the pattern.** With
  `(o:operator WHERE o.id IN (SELECT ...))` on this three-edge pattern, the
  plan has a cross join of the operator's aircraft and every AD. With a
  literal id it does not.
- **A subquery inside a pattern** sees only tables the statement also names
  outside it, so query 03 names its AD in a `WITH` first.
- **`IN (SELECT ...)` or `EXISTS`** inside `CASE` or `FILTER` is an error, so
  queries 01 and 09 use joins.
- **`bipartite_projection` can't run on `applies_to` in the `fleet` graph**,
  because its two ends are different vertex tables. `setup.sql` defines a
  second graph without vertex tables for it.

## Data and licence

The sample is written for this repository; see
[`sample/PROVENANCE.md`](sample/PROVENANCE.md). The real sources are US
government works (Federal Register rules and the FAA's Releasable Aircraft
Database), processed by plane-text. Check plane-text's own terms before
committing any part of them.
