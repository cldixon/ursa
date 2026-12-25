# Provenance

**Everything in this directory is GENERATED.** No account, follow, like, repost
or reply in it is real, and none of it comes from Bluesky or from ICPSR.

- Source: `../generate.py`, seed 115, run by `prep.py --size sample`. It starts
  from the Bluesky benchmark's own generator
  (`benchmarks/bluesky_cloud/smoke_data.py`), which gives the file format, the
  account ids and one evenly spread follow per account, and adds the planted
  communities, bridges and clique listed in `truth.json`. `prep.py` then reads
  the files with the same code that reads ICPSR's.
- Why not a real sample: the real files are people's follows, under ICPSR's
  terms of use. No row of them is committed.
- The five ids in the millions are the ones `smoke_data.py` always writes, so
  that the benchmark's steps find them. Here they are the planted bridges, and
  what they do in this sample says nothing about any account.
- Licence: this repository's own.

| File | Rows | Columns |
|---|---:|---|
| `nodes.parquet` | 2,405 accounts | `id`, `created`, `active`, `status` |
| `edges.parquet` | 43,497 follows | `src`, `dst` (`src` follows `dst`), `followed` |
| `cuts.parquet` | 4 dates | `cut` |
| `interactions.parquet` | 14,907 events | `src`, `dst`, `kind`, `at`, in `collect_jetstream.py`'s format, with ids of their own |
| `truth.json` | | the planted answers, for `compare/verify.py` |
