# Provenance

- Source: Zachary's karate club, W. W. Zachary, "An information flow model for
  conflict and fission in small groups", Journal of Anthropological Research
  33(4), 1977. As distributed with NetworkX (`karate_club_graph`), and bundled
  in this repository at `python/ursa/datasets/data/`.
- Licence: BSD 3-Clause, as distributed with NetworkX.
- Built by `prep.py` from the bundled CSVs; nothing was left out.
- 34 members (`nodes.parquet`: `id`, `club`), 78 friendships
  (`edges.parquet`: `src`, `dst`, each friendship once, `src < dst`).
- `club` is the faction each member joined when the club split: `Mr. Hi`
  (the instructor, member 0) or `Officer` (the administrator, member 33).
