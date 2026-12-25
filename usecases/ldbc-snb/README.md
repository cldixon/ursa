# Social network pattern queries on LDBC's data sets

The Linked Data Benchmark Council (LDBC) publishes the queries that graph
databases are measured with. They run over a made-up social network: people,
friendships, forums, posts, replies and likes. If you are choosing a graph
engine, or moving queries from one to another, these are the questions to try
first, because they mix paths, patterns and ordinary aggregation.

This use case writes them in SQL/PGQ, the graph part of the SQL standard, and
records which ones Ursa runs, which need a rewrite and which the pattern
syntax cannot say. **The result is the table in
[`coverage/README.md`](coverage/README.md).** It covers all fourteen
interactive complex reads (IC1 to IC14, with both versions of IC14) and twelve
of the business intelligence reads (BI).

This is not an LDBC benchmark result. Nothing here was audited, and each query
is run once with one set of parameters, which is not how the benchmark is run.

## The graph

One property graph, `snb`, with seven node tables and seventeen edge labels
(`setup.sql`).

- **Nodes:** `person`, `message` (posts and comments together, told apart by
  `is_post`), `forum`, `tag`, `tagclass`, `place` and `organisation`.
- **Edges with a table of their own:** `knows` (each friendship twice, once
  each way), `likes`, `has_member`, `has_tag`, `has_interest`, `study_at` and
  `work_at`.
- **Edges that are a column of a node table:** `has_creator`, `posted_in`,
  `reply_of`, `sent_from`, `has_moderator`, `lives_in`, `based_in`, `part_of`,
  `has_type` and `subclass_of`. For example, `message.creator_id` is the
  `has_creator` edge.

Three smaller graphs carry the weights the path queries need. In `trust` a
friendship costs less the more two people reply to each other (IC14 v2, BI19).
`forum_trust` is the same idea within recently opened forums (BI15).
`classmates` joins friends who studied at the same place (BI20).

`params.parquet` has one row with a value for every query parameter, so each
query file runs as it is.

## Questions

| Query | Question |
|---|---|
| `01-ic1-friends-by-name.sql` | IC1: who is called Jose within three steps of this person, how far away are they, and where do they live, study and work? |
| `02-ic2-recent-messages-by-friends.sql` | IC2: what have this person's friends posted most recently, before a given day? |
| `03-ic3-friends-in-two-countries.sql` | IC3: which friends, or friends of friends, wrote from both of two countries they do not live in? |
| `04-ic4-new-topics.sql` | IC4: which topics did this person's friends start posting about in a given month, never having used them before? |
| `05-ic5-new-groups.sql` | IC5: which forums did friends and friends of friends join after a given day, and how much did they post there? |
| `06-ic6-tags-together.sql` | IC6: which tags appear next to a given tag on posts by friends and friends of friends? |
| `07-ic7-recent-likers.sql` | IC7: who liked this person's messages most recently, how long after they were written, and are they friends? |
| `08-ic8-recent-replies.sql` | IC8: what are the latest replies to this person's messages, and who wrote them? |
| `09-ic9-recent-messages-by-circle.sql` | IC9: what have friends and friends of friends posted most recently, before a given day? |
| `10-ic10-friend-recommendation.sql` | IC10: which friends of friends, born under a given star sign, post most about this person's interests? |
| `11-ic11-job-referral.sql` | IC11: which friends or friends of friends have worked longest at a company in a given country? |
| `12-ic12-expert-search.sql` | IC12: which friends reply most to posts about a kind of topic, sub-kinds included, and which topics were they? |
| `13-ic13-shortest-path.sql` | IC13: how many friendships apart are these two people? (-1: not connected) |
| `14-ic14-trusted-paths.sql` | IC14 (v1): of all the shortest paths between two people, along which do neighbours talk to each other most? |
| `15-ic14v2-cheapest-path.sql` | IC14 (v2): what is the cheapest path between two people, where a friendship costs less the more they reply to each other? |
| `16-bi3-topics-in-a-country.sql` | BI3: which forums run by someone in a given country have the most messages on a kind of topic? |
| `17-bi5-active-posters.sql` | BI5: who is most active on a given tag, counting their messages, the replies and the likes? |
| `18-bi7-related-topics.sql` | BI7: when people reply to messages on a given tag, which other tags do they bring in? |
| `19-bi9-thread-starters.sql` | BI9: who starts the conversations that grow longest in a given period? |
| `20-bi10-experts.sql` | BI10: which people three or four steps away, in a given country, write about a kind of topic, and with which tags? |
| `21-bi11-friend-triangles.sql` | BI11: how many groups of three mutual friends live in one country and became friends in a given period? |
| `22-bi14-international-dialogue.sql` | BI14: for each city of one country, which resident talks most with a friend in another country? |
| `23-bi15-paths-through-forums.sql` | BI15: how close are two people, where friends count as closer the more they talk in recently opened forums? (-1: not connected) |
| `24-bi17-information-spread.sql` | BI17: whose message on a tag seems to have travelled from their forum into another one they are not in? |
| `25-bi18-friends-to-suggest.sql` | BI18: which people share an interest and mutual friends but do not know each other yet? |
| `26-bi19-path-between-cities.sql` | BI19: which two residents of two cities are closest, where a friendship costs less the more they reply to each other? |
| `27-bi20-recruitment.sql` | BI20: which past or present employee of a company is easiest to reach through friends who studied together? |
| `28-ic14-next-best-paths.sql` | Not an LDBC query: beyond IC14's cheapest path, what are the five best routes between the two people? |
| `29-bi18-by-similarity.sql` | BI18 again, as a function call: common_neighbors between people with the same interest who do not know each other. |

Queries 28 and 29 use two of Ursa's graph algorithms on the same data:
`k_shortest_paths` for the runners-up to IC14's cheapest path, and
`node_similarity` to answer BI18 as a function call. The second gives the same
rows as the pattern in query 25.

## What we found out about Ursa

- **The answers are right.** All 29 queries run at scale factor 1 (10,295
  persons, 2.9 million messages) within 4.5 GB of memory each, and match plain
  SQL in DuckDB or NetworkX. On LDBC's Interactive data set, IC1 to IC14 (first
  version) also match the expected answers LDBC publishes.
- **One query could hang, and no longer does.** BI10 gave no answer for 3 of
  the 15 lines of LDBC's parameters we tried: every thread slept, for ever. It
  was a deadlock between joins (URSA-230). With the fix, all three lines answer
  and match DuckDB.
- **How you name the starting person matters most.** Write
  `(a:person WHERE a.id = (SELECT ... FROM params))`. With `IN` instead of `=`
  the engine joins node tables with each other first. On IC7 at scale factor 1,
  `=` took 0.4 s, joining on the person outside the pattern took 8 s, and `IN`
  ran out of memory. The committed queries do not use `=` yet.
- **The sample hid problems.** Five queries that passed on the sample's 8,142
  messages ran out of memory or took a minute at scale factor 1, and were
  rewritten.
- Of the 27 LDBC queries, thirteen ran as first written on the sample. Ten
  needed a rewrite and four cannot be written as a pattern at all and call a
  function. Of the fourteen gaps we met, eight have since closed; the
  six that remain each have their smallest SQL in `coverage/gaps.toml`.

## Run it

```bash
python3 usecases/ldbc-snb/run.py --size sample           # the committed sample, checked
python3 usecases/ldbc-snb/coverage/check.py              # the gaps, checked

python3 usecases/ldbc-snb/fetch.py --sizes sf1           # 218 MB, once; needs zstd
python3 usecases/ldbc-snb/prep.py --size mid --sf 1      # scale factor 1
python3 usecases/ldbc-snb/run.py --size mid --data ~/.cache/ursa-usecases/ldbc-snb/sf1
python3 usecases/ldbc-snb/fetch.py --sizes sf10
python3 usecases/ldbc-snb/prep.py --size mid             # scale factor 10
python3 usecases/ldbc-snb/run.py --size mid --report
```

The comparison with DuckDB, NetworkX and DuckPGQ is in
[`compare/README.md`](compare/README.md), and the runs are in
[`reports/`](reports).

### What has been run and what has not

| Path | Run? |
|---|---|
| `fetch.py`, `prep.py`, `run.py` and `compare/compare.py` on the sample; `coverage/check.py` | Yes |
| The same at scale factor 1 | Yes, on 24 and 25 December 2026. Every unpacked file matched LDBC's MD5 sums |
| `compare/validate.py`, on LDBC's Interactive data set at scale factor 1 | Yes |
| Scale factor 10 (`--size mid` without `--sf 1`) | **No.** Its archive has no SHA-256 in `usecase.toml` yet |

At scale factor 1 the parameters of the BI queries are LDBC's own. LDBC
publishes no parameters of the Interactive queries for the BI data set, so there
they come from the rule in `prep_params.sql`.

## Data and licence

- **Sample:** LDBC's own small test data set, whole, from
  [`ldbc/ldbc_snb_interactive_v1_impls`](https://github.com/ldbc/ldbc_snb_interactive_v1_impls)
  at the commit in `usecase.toml`. Apache License 2.0. What was converted and
  left out is in `sample/PROVENANCE.md`.
- **Scale factor 1 and 10:** LDBC's pre-generated data sets, from
  `datasets.ldbcouncil.org`. [LDBC's data set
  licence](https://github.com/ldbc/ldbc.github.io/blob/gh-pages/licensing/ldbc-data-set-license.txt)
  is about its trademark: "you are not licensed to refer to any presentation of
  the results of running benchmark tests using these datasets using the words
  "LDBC benchmark" or anything that is likely to be reasonably construed as
  being equivalent in meaning to the words "LDBC benchmark"." It says nothing
  about passing the files on, so none are committed. The reports show the start
  of each answer's first row.

**All of it is synthetic.** The people, e-mail addresses, IP addresses,
friendships and messages come from LDBC's generator, so no answer here says
anything about real people or real behaviour. Tags and bits of message text are
taken from DBpedia, so the names of public figures appear as topics.
