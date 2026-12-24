# Supply-chain blast radius on crates.io

A crate ships with a vulnerability. Which crates depend on it, directly or
through others? How far out does it reach? And which crates is the whole
ecosystem leaning on, so that the next advisory matters most? Security teams,
SBOM tools, registry operators and platform teams ask these every week. The
answer to the first one is usually "far more than it really is", because a
dependency is not exposed unless its version requirement lets in an affected
release. This use case answers them over every crate on crates.io, version
by version.

## The graph

- **Nodes:** crates, one per name in the crates.io index. 418,236 on `mid`
  (9,024 of them have every release yanked: nodes with no edges).
- **Edges:** `src` depends on `dst`, read from `src`'s latest release (the
  newest that is not yanked and not a pre-release; if every live release is
  a pre-release, the newest of those). Normal and build dependencies, one
  edge per pair. Optional dependencies are in, marked `optional`; dev
  dependencies are out (they never reach a user's build). Directed, from
  dependent to dependency. 2,886,665 edges on `mid`, 2,552,048 of them
  required (not optional).
- **Advisories:** every RustSec advisory on a crates.io crate, with the
  versions it affects. 1,547 on `mid`: vulnerabilities, and the
  informational kinds `unmaintained`, `unsound` and `notice`.
- **Exposures:** an advisory and an edge whose resolved version the advisory
  affects. 173,552 on `mid`.

| File | Columns |
|---|---|
| `nodes.parquet` | `id` (BIGINT), `name`, `version` (latest release, NULL if all yanked), `versions` (live releases), `published` (latest release's publish time), `first_published`; from the database dump, `downloads` (all-time), `owners` and `team_owners` (counts only; NULL on a size built without the dump) |
| `edges.parquet` | `src`, `dst`, `req` (the requirement as written), `resolved` (see below), `kind` (`normal` or `build`), `optional`, `target` (a `cfg(...)` or target triple, else NULL) |
| `advisories.parquet` | `advisory` (RUSTSEC id), `crate` (node id), `package`, `date`, `kind`, `title`, `cvss`, `aliases`, `withdrawn`, `patched`, `latest_affected` (whether the crate's own latest release is affected) |
| `exposures.parquet` | `advisory`, `src`, `dst`, `resolved`, `fix_exists` (some live release of `dst` is not affected) |

`setup.sql` defines two graphs over the same crates: `deps` (every edge) and
`required` (no optional edges: what every build pulls in, whatever features
it turns on). Blast radius is reported over both. The truth for a given
build is in between.

### How versions are resolved, and what that simplifies

`resolved` is what `cargo` would pick today with no lockfile: the newest
release of `dst` that meets `req`, not yanked, and not a pre-release unless
`req` names one (Cargo's rules: a bare `1.2` is `^1.2`, `~` and `=` and
comparators and wildcards as in the Cargo book). `semver_req.py` implements
the rules, with a self-test (`python3 usecases/crates/semver_req.py`); the
same code reads RustSec's `patched` and `unaffected` ranges, so a release is
affected when it meets none of them.

That simplifies four things:

- **No lockfiles.** A real project that last ran `cargo update` a year ago
  has older versions than fresh resolution gives it. This study's exposure
  is a lower bound for old lockfiles, and the right answer for a new build.
- **One version per crate.** Each crate is its latest release. A dependent
  whose requirement resolves to an older release of a crate in the middle of
  the chain inherits that release's dependencies in real life, but the
  latest release's here. The `full` size, a graph of every release, would
  remove this; it needs the database dump (see "Data").
- **Exposure travels up whole.** A crate that depends on an exposed crate is
  counted as exposed, at any depth, whether or not it calls the affected
  function. RustSec lists affected functions for some advisories; this
  study does not use them.
- **Features are all or nothing.** `deps` counts an optional dependency as
  always on, `required` as always off. Which features a dependent enables
  is not resolved.

## Questions

| Query | Question |
|---|---|
| `01-ecosystem.sql` | How big is the graph, and how is it wired? (crates, edges, crates with no dependencies, crates nobody depends on, the largest component) |
| `02-load-bearing.sql` | Which crates hold the ecosystem up? PageRank, direct dependents and transitive (required) dependents |
| `03-blast-radius.sql` | serde_json's denial-of-service advisory (RUSTSEC-2026-0650): how many crates it reaches, hop by hop, naively and version by version, with and without optional dependencies |
| `04-widest-advisories.sql` | Which vulnerabilities reach the most crates today, version-aware, through required dependencies |
| `05-held-back.sql` | When a fix exists, what holds a dependent on an affected version: an exact pin, an upper bound, a tilde, or a caret on an older release line |
| `06-path-to-advisory.sql` | The most depended-on crate the serde_json advisory reaches, and its dependency path to it (`shortest_path` with `exclude_edges`) |
| `07-unmaintained.sql` | Which crates RustSec marks unmaintained does the ecosystem lean on most? |
| `08-stale-load-bearing.sql` | Which of the 500 most load-bearing crates have had no release in three years? |
| `09-communities.sql` | Louvain communities of the ecosystem and the crates that anchor each |
| `10-chokepoints.sql` | Directed betweenness (sampled): crates that sit on many dependency chains but that few crates name directly |
| `11-abandonment-risk.sql` | Which crates the ecosystem leans on most can one person alone publish (one owner, no team)? Needs the database dump |
| `12-deepest-chain.sql` | How deep do required dependencies go? The longest chain of crates that each have to be built before the next (`longest_path`). Added after the committed `mid` report, so not in it |

## What it finds (mid)

From the committed report,
[`reports/2026-12-21-cloud-4cpu-16gb-mid-0.17.0-dev.md`](reports/2026-12-21-cloud-4cpu-16gb-mid-0.17.0-dev.md),
which has every row of every answer:

- **The naive blast radius is 136 to 254 times too big.** 123,689 crates
  depend on serde_json directly and 309,933 at any depth (155,592 through
  required dependencies alone). Version by version, 811 crates'
  requirements resolve to a serde_json the advisory affects, and 1,218
  crates are exposed at any depth (1,147 through required dependencies).
- **Old release lines, not pins, keep most crates exposed.** Across every
  vulnerability with a fix, 55,729 of 61,687 exposures are carets on an
  older release line: `zip = "0.6"` when the fix shipped in 9.x is a
  semver-breaking upgrade that `cargo update` never makes. Exact pins are
  next (5,192); the serde_json path in query 06 ends on one, `=1.0.151`.
- **The widest vulnerabilities today** are curve25519-dalek's AVX-512
  scalar multiplication bug (RUSTSEC-2026-0620: 444 crates directly, 5,600
  at any depth) and zip's run of extraction advisories (about 2,800
  directly, 4,900 at any depth each).
- **chrono is the most load-bearing unmaintained crate**: flagged on
  2026-09-14, 38,584 direct dependents, 60,044 crates require it at any
  depth.
- **The foundations have one owner each.** proc-macro2, unicode-ident,
  quote and syn, each required at some depth by nearly 280,000 crates, can
  each be published by one person and no team. So can thiserror, libc, log,
  memchr and anyhow (query 11). That is a statement about keys, not about
  care: if one account is lost or taken over, nobody else can ship a fix.
- **The chokepoints are the URL stack.** By directed betweenness, `url`,
  `idna` and `idna_adapter` sit on more dependency chains than anything but
  `reqwest`, with 19,645, 307 and 60 direct dependents. Few crates chose
  `idna`; most get it.

## Run it

```bash
cargo build --release -p ursa-cli
python3 usecases/crates/run.py --size sample            # the committed sample, checked
python3 usecases/crates/fetch.py --dump                 # mid: clone both sources (~1 GB), the dump (2.5 GB)
python3 usecases/crates/prep.py --size mid              # ~4 minutes, ~3 GB of memory
python3 usecases/crates/run.py --size mid --report
python3 usecases/crates/answers.py --size mid >> usecases/crates/reports/<that report>.md
```

`prep.py --size sample` rebuilds `sample/` from `mid`: the 3,000 crates with
the highest PageRank and the edges, advisories and exposures among them. The
sample is a teaching graph and the CI check; the story's numbers are `mid`'s.

## Comparison

`compare/compare.py` answers four questions with Ursa, DuckDB and NetworkX,
each cell its own process, every answer checked against Ursa's:

- `reach`: every crate that requires serde_json at any depth. DuckDB, a
  recursive CTE with `UNION`; NetworkX, `nx.ancestors`.
- `blast_radius`: the version-aware exposure to RUSTSEC-2026-0650, with each
  crate's hop. DuckDB, a recursive CTE with `USING KEY (id)` (DuckDB 1.3 and
  later), so each crate keeps only its fewest hops, not one row per path.
  NetworkX, a multi-source BFS over `predecessors`.
- `pagerank`: directed, on every edge. DuckDB, `unsupported`. NetworkX,
  `nx.pagerank`. NetworkX stops when the L1 change is below `n * tol`, Ursa
  below `tol`, so the cell passes `tol / n` to stop at the same place. With
  the same `tol = 1e-12` on `mid`, NetworkX stops early and its smallest
  scores are 0.7% off the converged ones.
- `louvain`: on the graph read as undirected. DuckDB, `unsupported`.
  NetworkX, `louvain_communities(seed=1)`, checked by modularity (within 0.02
  of Ursa's).

On `mid`, from
[`reports/2026-12-21-cloud-4cpu-16gb-mid-0.17.0-dev-compare.md`](reports/2026-12-21-cloud-4cpu-16gb-mid-0.17.0-dev-compare.md)
(a 4-CPU cloud session; seconds, file to answer; the DuckDB and NetworkX
kernel alone in brackets). Every answer passed its check.

| Question | ursa | duckdb 2.0.1 | networkx 3.7 |
|---|---:|---:|---:|
| reach | 0.226 | 1.204 (1.177) | 8.008 (0.762) |
| blast_radius | 0.309 | 0.771 (0.742) | 9.088 (0.001) |
| pagerank | 0.513 | unsupported | 11.372 (4.279) |
| louvain | 0.941 | unsupported | 98.914 (91.473) |

On the sample
([report](reports/2026-12-21-cloud-4cpu-16gb-sample-0.17.0-dev-compare.md))
DuckDB's walks are faster than Ursa's: at milliseconds, process start is
most of the time.

## Data and licence

- **crates.io package index**, `rust-lang/crates.io-index` on GitHub at
  commit `2129856` (2026-12-21 03:50 UTC): one JSON line per release, with
  its dependencies and requirements. The index states no licence; it is the
  public metadata `cargo` itself downloads. The committed sample holds crate
  names, versions, requirements and publish times for 3,000 crates: no
  people (owners are not in the index). The index is squashed every few
  months and old commits move to `rust-lang/crates.io-index-archive`; if the
  pinned commit is gone from the main repository, fetch it from there.
- **RustSec advisory database**, `rustsec/advisory-db` at commit `6fe4086`
  (2026-12-20 22:22 UTC). CC0 1.0.
- **crates.io database dump** (`static.crates.io/db-dump.tar.gz`, the dump
  of 2026-12-21T02:00:18Z, SHA-256 in `usecase.toml`), for downloads and
  owner counts only. `prep.py` reads three of its files and keeps a count
  of owners per crate; owner names and ids never leave `read_dump`, and
  nothing about a person is in `nodes.parquet`, the sample or the report.
  The dump is rebuilt daily and old ones are not kept, so a rerun gets
  newer counts; the graph and every query but `11-abandonment-risk.sql` do
  not use it. Without `--dump`, those columns are NULL.
- **Not yet: a `full` size**, a graph of every release (about 2 million
  nodes) from the dump's `versions` and `dependencies` tables, which would
  remove the "one version per crate" simplification.
