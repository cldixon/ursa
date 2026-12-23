---
title: "One advisory, 310,000 dependents, 1,147 exposed: blast radius on crates.io"
description: "Every crate on crates.io as a graph in Ursa SQL: how far a vulnerability really reaches once version requirements are resolved, what keeps crates on affected versions, and which crates the ecosystem leans on."
usecase: crates
draft: true
---

On 6 December, RustSec published an advisory for serde_json: a crafted input
could get past the parser's nesting limit and overflow the stack
(RUSTSEC-2026-0650, fixed in 1.0.157). 123,689 crates name serde_json as a
dependency. If you run a security team, an SBOM tool or a
platform with a few hundred Rust services, the first question is the same:
how much of what we run is affected?

The quick answer is "everything", and it is wrong. This post builds the
dependency graph of all of crates.io in Ursa SQL and answers the question
properly, version by version. It takes a few seconds on a laptop.

## The data

Two public git repositories hold the graph, and crates.io's daily database
dump adds two numbers per crate.

- **The crates.io index** (`rust-lang/crates.io-index`) is what `cargo`
  downloads to resolve dependencies: one JSON line per release of every
  crate, with each dependency's version requirement. We pinned the commit of
  21 December 2026.
- **The RustSec advisory database** (`rustsec/advisory-db`, CC0) lists each
  advisory with the versions it affects and the versions that fix it.
- **The crates.io database dump**, for each crate's downloads and how many
  owners it has. Only the counts are used.

A short Python script reads the index and resolves each requirement the way
`cargo` does with no lockfile: the newest release that the requirement
allows and that isn't yanked. The graph has one node per crate and one edge
from each crate to each crate its latest release depends on. Dev
dependencies are left out, since they never reach a user's build. Optional
dependencies are kept and marked, because whether they are on depends on
features.

The result is **418,236 crates and 2,886,665 dependency edges**, 2,552,048
of them required. A side table lists **1,547 advisories**, and another the
173,552 edges where a crate's requirement resolves to a version an advisory
affects. In Ursa that is three views and a `CREATE PROPERTY GRAPH`.

## Who depends on serde_json?

`hop` walks the graph from a set of seeds. Walking against the edges
(`direction => 'in'`) from serde_json finds every crate that depends on it,
however indirectly:

```sql
SELECT distance AS hop, count(*) AS crates
FROM hop(deps, seeds => (SELECT id FROM crates WHERE name = 'serde_json'),
         steps => 1000, direction => 'in')
GROUP BY distance ORDER BY hop;
```

123,689 crates depend on serde_json directly, and **309,933** at some depth:
three quarters of crates.io. Leave out optional dependencies and it is
still 155,592.

That's the naive blast radius. It counts every crate that depends on
serde_json, whatever version it asks for.

## Who is exposed?

The advisory affects serde_json from 1.0.29 up to 1.0.156. A crate that asks
for `serde_json = "1"` gets 1.0.157 today, the fixed release. It is only
exposed if its requirement stops below the fix. So the exposed set starts
from the crates whose requirement resolves to an affected version, and walks
out from them:

```sql
WITH direct AS (
  SELECT DISTINCT src AS id FROM exposures WHERE advisory = 'RUSTSEC-2026-0650')
SELECT id, min(distance) AS hop FROM (
  SELECT id, 1 AS distance FROM direct
  UNION ALL
  SELECT id, distance + 1
  FROM hop(deps, seeds => (SELECT id FROM direct), steps => 1000, direction => 'in'))
GROUP BY id;
```

| | Naive | Version-aware |
|---|---:|---:|
| Every dependency | 309,933 | 1,218 |
| Required dependencies only | 155,592 | 1,147 |

811 crates resolve to an affected serde_json, and 1,218 crates are exposed
at any depth. The honest blast radius is 136 to 254 times smaller than the
naive one, depending on whether optional dependencies count. For a security team that is the difference between a fire drill
and a ticket.

What do those exposed crates have in common? The most depended-on of them,
`reifydb-core`, reaches serde_json through `reifydb-value`, which asks for
`=1.0.151`: an exact pin. `cargo update` won't move an exact pin.

## What holds crates back

The same question across every vulnerability with a fixed release: when a
crate is still on an affected version, what does its requirement look like?

| Requirement | Exposures | Crates |
|---|---:|---:|
| A caret on an older release line (`zip = "0.6"`, fix in 9.x) | 55,729 | 15,412 |
| An exact pin (`=1.0.151`) | 5,192 | 1,467 |
| A tilde (`~1.0.100`) | 363 | 192 |
| An upper bound (`<1.0.150`) | 229 | 75 |

Nine exposures in ten are crates that never moved to the crate's next
semver-incompatible release, where the fix shipped. No lockfile refresh
fixes those; someone has to change the requirement and the code.

## The advisories that reach furthest

Run the version-aware walk for every vulnerability at once and count. The
widest today is curve25519-dalek's AVX-512 scalar multiplication bug
(RUSTSEC-2026-0620): 444 crates resolve to an affected version and 5,600
are exposed at any depth. Next is zip's run of extraction advisories from
October, at about 2,800 crates directly and 4,900 at any depth each, because
the fixes shipped only in zip 9.

## What the ecosystem leans on

Three more questions point at where the next advisory will hurt.

**Unmaintained crates.** RustSec marks crates unmaintained as well as
vulnerable. Ranked by PageRank, the one the ecosystem leans on most is
chrono, flagged on 14 September 2026: 38,584 crates depend on it directly,
and 60,044 require it at some depth. Next are bincode (10,663 at any depth)
and paste (16,593).

**Chokepoints.** Betweenness counts how many dependency chains run through a
crate. Beside each crate's direct dependents it shows the crates people get
without choosing them. `url`, `idna` and `idna_adapter` sit on more chains
than anything but `reqwest`, yet only 307 crates name `idna` and 60 name
`idna_adapter`.

**One owner.** The crates.io database dump says who can publish each crate.
Counting owners only, the crates at the very bottom of the stack can each be
published by one person and no team: proc-macro2, unicode-ident, quote and
syn, each required by nearly 280,000 crates at some depth, and thiserror,
libc, log, memchr and anyhow after them. That says nothing about how well they are
maintained. It is about keys: if one account is lost or taken over, nobody
else can ship the fix.

## Against DuckDB and NetworkX

The same questions, each engine in its own process, every answer checked
against Ursa's, on all of crates.io (a 4-CPU cloud machine; seconds, file to
answer):

| Question | Ursa | DuckDB 2.0.1 | NetworkX 3.7 |
|---|---:|---:|---:|
| Every crate that requires serde_json | 0.23 | 1.20 | 8.01 |
| Exposed crates, with hops | 0.31 | 0.77 | 9.09 |
| PageRank | 0.51 | unsupported | 11.37 |
| Louvain communities | 0.94 | unsupported | 98.91 |

DuckDB answers the two walks with a recursive CTE. The version-aware one
needs DuckDB's `USING KEY` so that each crate keeps only its fewest hops,
not one row per path. Where Ursa is slower: on the
3,000-crate sample DuckDB's walks finish first (0.04 s against 0.06 to
0.08 s), since a query that takes milliseconds is mostly process start. And
once NetworkX has built its graph, its walk for the exposed set takes a
millisecond; it is the build, from 2.9 million Parquet rows into Python
objects, that costs it seconds. NetworkX's Louvain also found a slightly
better partition (modularity 0.4397 against Ursa's 0.4371), in a hundred
times the time.

## What this simplifies

Fresh resolution is what a new build gets, not what a year-old lockfile
has. Each crate is its latest release, so a dependent that resolves to an
older release of a crate in the middle of the chain inherits the latest
release's dependencies here. A crate that depends on an exposed crate is
counted exposed whether or not it calls the affected function. These
make the version-aware numbers a careful estimate, not an audit. The
README spells out each one.

## Run it

The sample, the 3,000 most depended-on crates, ships with Ursa's
repository:

```bash
python3 usecases/crates/run.py --size sample
```

All of crates.io takes three downloads and about five minutes of preparation:

```bash
python3 usecases/crates/fetch.py --dump
python3 usecases/crates/prep.py --size mid
python3 usecases/crates/run.py --size mid
```
