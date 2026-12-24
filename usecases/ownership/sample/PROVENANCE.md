# Provenance

**Everything in this directory's own two Parquet files is invented.**
(`gleif/` beside them is real, and has its own `PROVENANCE.md`.) They are built
from `fixture/`, which `make_fixture.py` writes: hand-made files in the formats
of the GLEIF golden copy, the Companies House PSC snapshot and OpenSanctions. No
row comes from those sources, no company, person or sanction in it is real, and
no number from it says anything about the world. LEIs start `TEST00` and company
numbers `ZZ`. There are no personal names, not even invented ones.

Licence: as this repository (MIT or Apache-2.0).

- Built by `prep.py --size sample`.
- 44 nodes: 40 companies, 4 people; 3 flagged as sanctioned.
- 56 edges:
  - gleif `direct`: 24
  - gleif `fund`: 1
  - gleif `ultimate`: 22
  - opensanctions `owner`: 3
  - psc `psc`: 6
- Left out, or worth knowing:
  - GLEIF relationships that are not active: 2
  - GLEIF relationships with an LEI not in Level 1: 1
  - PSC corporate holders not matched to a UK number (own node each): 1
  - PSC holdings that have ended: 1
  - PSC statements and other records that name no holder: 1
  - names of entities that hold no other: 19
