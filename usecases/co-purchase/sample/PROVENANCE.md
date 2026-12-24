# Provenance

**Everything in this directory is GENERATED.** No product, link, rank, rating
or change in it is real, and none of it comes from Amazon or from SNAP.

- Source: `../generate.py`, seed 122, run by `prep.py --size sample`. It writes
  a planted network in the file formats of SNAP's Amazon co-purchase data, and
  `prep.py` reads those files with the same code that reads SNAP's.
- Why not a real sample: we found no licence statement for these datasets on
  SNAP's pages (its citing page asks for a citation), and `snap.stanford.edu`
  could not be reached from the machine this was written on. A committed
  sample is a redistribution, so there is none.
- Licence: this repository's own.
- People: none. The real `amazon-meta` file lists customer ids beside reviews;
  `prep.py` skips those lines at every size.

| File | Rows | Columns |
|---|---:|---|
| `nodes.parquet` | 3,004 products | `id`, `asin`, `title`, `department`, `category`, `salesrank`, `reviews`, `rating` |
| `edges.parquet` | 14,415 links | `src`, `dst` (the page of `src` lists `dst`) |
| `snapshots.parquet` | 32,965 links | `snapshot`, `src`, `dst` (13,701 in March, 19,264 in June) |
| `features.parquet` | 3,004 products | written by `queries/09-features.sql`, byte for byte the same on a rerun with the same release here |
| `truth.csv`, `truth.json` | | the planted answers, for `compare/verify.py` |

Left out by `prep.py`: 737 links to products that are not in the catalogue,
planted because the real file has such links. The 121 products gone by June are
in the catalogue with an id and an ASIN only, as SNAP's "discontinued product"
records are.
