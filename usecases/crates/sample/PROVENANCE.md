# Provenance

- Sources, from `usecase.toml`:
  - crates.io package index: https://github.com/rust-lang/crates.io-index.git at `2129856d9780dff9bd5a4c6031ac60a3f614134f` (2026-12-21 03:50 UTC)
  - RustSec advisory database: https://github.com/rustsec/advisory-db.git at `6fe4086e32f60eab01f048dee05c271c9b681994` (2026-12-20 22:22 UTC)
  - crates.io database dump (downloads and owner counts only): https://static.crates.io/db-dump.tar.gz (2026-12-21T02:00:18Z (crates.io commit b17b930); download and owner counts only)
- Built by `prep.py --size sample --top 3000` from the `mid` size (all of
  crates.io, 418,236 crates and 2,886,665 dependency edges): the 3000
  crates with the highest PageRank on that graph (rank flows from a crate to
  its dependencies, so these are the most depended-on crates), the
  dependency edges among them, the RustSec advisories on them, and the
  exposures among them. Ids are the `mid` ids.
- 3,000 crates, 16,725 edges, 725 advisories, 461 exposures.
- Edges come from each crate's latest release (newest not yanked, not a
  pre-release): normal and build dependencies, optional ones included
  (`optional`), dev dependencies left out. On `mid`, `prep.py` left out:
  - advisories on crates not in the index (left out): 100
  - dependencies on a crate not in the index (left out): 6
  - dev dependencies (left out): 449,974
  - requirements no live release meets (resolved NULL): 1,851
  - self-dependencies (left out): 24
- Licences: the RustSec advisory database is CC0 1.0. The crates.io index
  states no licence; it is the public metadata `cargo` downloads to resolve
  dependencies (crate names, versions and requirements). The sample holds
  names, versions, requirements, publish times, downloads and owner counts
  only: no people (owner names and ids are never read past the count).
