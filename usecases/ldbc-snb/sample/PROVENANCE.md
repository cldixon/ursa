# Provenance

- Source: LDBC SNB Interactive v1 implementations: postgres/test-data, https://github.com/ldbc/ldbc_snb_interactive_v1_impls.git at commit `11db98cc2ba14c33492f6c0c34e68c8be7e22e5f`, directory `postgres/test-data`
  (`static/`, `dynamic/` and `substitution_parameters/`).
- Licence: Apache License 2.0, copyright Linked Data Benchmark Council. This
  directory is a converted copy: the changes are listed below.
- What it is: LDBC's own small test data set, output of the official SNB
  Interactive v1 datagen (250 persons and 1 year asked for, CsvMergeForeign
  serializer). **It is synthetic.** The people, their names, e-mail addresses,
  IP addresses, friendships and messages were made up by the generator. Tag
  names and snippets of message text come from DBpedia (articles on public
  figures, places and works), as LDBC ships them.
- Built by `prep.py --size sample`: the whole data set, nothing sampled out.
  - Left out: the `url` columns, `forum_hasTag_tag` (no query here reads it),
    the update streams, the IP address and browser of messages.
  - Posts and comments are one table, `message`; likes of posts and comments
    are one table, and so are their tags. Post and comment ids do not overlap.
  - `knows` has each friendship twice, once each way.
- `params.parquet` is one row, a value for every query parameter. The `ic*`
  values are the first line of LDBC's parameter files, except IC3's and IC14's,
  which, with the `bi*` values, come from the rule in `prep_params.sql`.
  `bi17_tag` was picked by hand so that BI17 has rows.

| Table | Rows |
|---|---:|
| `person` | 222 |
| `message` | 8,142 |
| `forum` | 805 |
| `tag` | 16,080 |
| `tagclass` | 71 |
| `place` | 1,460 |
| `organisation` | 7,955 |
| `knows` | 1,650 |
| `likes` | 1,383 |
| `has_member` | 3,584 |
| `has_tag` | 3,236 |
| `has_interest` | 4,777 |
| `study_at` | 180 |
| `work_at` | 485 |
