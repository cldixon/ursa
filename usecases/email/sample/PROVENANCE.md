# Provenance

**Everything in this directory is GENERATED.** No person, department or email in
it is real, and none of it comes from SNAP.

- Source: `../generate.py`, seed 221, run by `prep.py --size sample`. It writes a
  made-up office in the file formats of SNAP's email-Eu-core, and `prep.py` reads
  those files with the same code that reads SNAP's.
- Why not a real sample: SNAP's dataset pages state no licence, so none allows a
  redistributed cut.
- Licence: this repository's own.
- People: none. An id is a number the generator drew.

| File | Rows | Columns |
|---|---:|---|
| `nodes.parquet` | 127 people in six departments | `id`, `department` |
| `edges.parquet` | 1,273 links, 14 of them to oneself | `src`, `dst` |
| `timed_nodes.parquet` | 124 people, under other numbers | `id` |
| `timed.parquet` | 2,776 emails, 15 of them exact repeats | `src`, `dst`, `second` |
| `inside.parquet` | 1,721 emails inside four departments | `dept`, `src`, `dst`, `second` |
| `truth.json` | | the planted answers, for `compare/verify.py` |

Planted, so that the right answer is known:

- **Three brokers**, each with links both ways to five people in every department.
- **A relay.** A writes to B, B to C and C to D, but B wrote to C before A ever
  wrote to B. By links A leads to three people; in time, to one.
- **A tie.** P writes to Q and Q to R in the same second. R is reached only if
  equal times may follow each other. The file lists Q's email first.
- **Outsiders.** Two people who write only to each other, and one who writes only
  to themself. They are not in the timed files.
