# An organisation's email: who bridges departments, and how fast news could travel

A mail server's log is a graph with a clock: who wrote to whom, and when. This
use case asks what a manager or an analyst could learn from it without reading
a single message. Who mostly writes to their own department? Who sits between
departments? If one person had news on Monday, who could have heard it by
Friday? The last one needs the clock: a chain of emails only carries news if
each was sent after the one before it.

There are two sizes. `mid` is the real thing: email inside a large European
research institution, as Stanford's SNAP group published it, with people as
anonymous numbers. The committed `sample` is **generated**, because SNAP states
no licence that would let us redistribute its rows. It has planted answers and
checks the queries; it says nothing about any organisation.

## What the real email shows

Every number here is in [this report](reports/2026-12-25-cloud-4cpu-16gb-mid-0.17.0-dev.md),
with the answers in full. Some queries were shortened on 26 December, and give
the same answers on the same files.

- **People write to their own department seven times as often as chance.** 34.7%
  of links stay inside one of the 42 departments, where the totals alone would
  give 4.8%. That still leaves two thirds of links going outside.
- **The brokers are mostly the well-connected.** The two people with the lowest
  constraint (Burt's measure: low means their contacts do not know each other)
  are also the first two by plain betweenness. Over everyone the two orders have
  a rank correlation of 0.898, and share 37 of their first 50. Counting links
  does as well (0.925, 40 of 50). A few people do differ: the third by
  constraint, number 13, is 21st by betweenness.
- **Conversations are two-way and close into groups.** 71.1% of links are
  answered, against 13.0% in 20 randomly rewired copies. Triples close into a
  triangle 1.88 times as often as in copies rewired without directions.
- **News could reach almost everyone, slowly.** From the best-connected person,
  links lead to 964 people in at most 4 steps. In time, told on the first day,
  all 964 could have heard: half within 9.6 days, nine tenths only after 361.
  Told once half of all the emails had been sent, 894 could.
- **From anyone to anyone**, 97.2% of the pairs that links join were also joined
  in time by the end. After 30 days it was 39.1%. The median wait was 51.6 days,
  and 7.4 steps, not the 2.65 that links suggest.
- **Much of the wait is people who are not there yet.** Counted from the day the
  listener first received any email, the median is 10.2 days. The last person to
  hear had waited since day 2.68 in seven quick steps, and then until day 519.
- **Four people look connected and were not.** By links each leads to 964
  others. In time each could tell one.
- **Whom to tell first depends on how catching the news is.** At a 1% chance per
  link, ten well-chosen people reach about 44, and ten drawn at random 16. The
  brokers (41.3) do slightly worse than those who simply write to the most
  people (43.8). At 5% the choice stops mattering: every ten reaches about 470.
- **Email finds some departments and not others.** Leiden at its default finds 8
  groups, which agree with the departments at 0.34 (adjusted Rand index: 1 is the
  same, 0 is chance). Asked for finer groups it finds 40, and agrees at 0.59. Of
  the largest departments, 14 comes out almost whole (84 of 91, with nobody
  else), and 4 is spread over 13 groups.

## The graph

- `office`, from `email-Eu-core`: 1,005 members with a department, and 24,929
  directed links. A link means `src` sent `dst` at least one email. SNAP's file
  has 642 more rows, people who wrote to themselves; `setup.sql` leaves them out.
- `post`, from `email-Eu-core-temporal`: 986 people and 332,334 emails, one row
  per recipient, each with a second.
- `inside`: the emails inside each of four departments, as four separate graphs.
- `rewired` and `reshuffled`: the null models, 20 copies each. Each is one call,
  `rewire(office, copies => 20, seed => 1)`, where copy 7 is the graph that seed
  7 gives on its own. The queries that take them apart with `partition => copy`
  make all 20 again for each copy, so question 07 takes some seconds on `mid`.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `department` |
| `edges.parquet` | `src`, `dst` |
| `timed_nodes.parquet` | `id` |
| `timed.parquet` | `src`, `dst`, `second` |
| `inside.parquet` | `dept`, `src`, `dst`, `second` |

### Things to know about the data

- **The two files number people differently.** SNAP says so of the department
  files. It does not say so of the main pair, and joining them on the id runs
  without an error, so we tested it. Read under the same ids the files share 571
  links, where chance gives 616. Yet both have 24,929 links and the same largest
  counts per person: the same network under other numbers. So no query joins a
  department to a time, and we did not try to match people across the files.
- **Time is relative.** `second` counts from the first email; SNAP gives no
  calendar date. It says 803 days, and that is the span from first to last.
- **The log is really about 525 days.** After day 525 there is nothing for 271
  days, then 2,424 last emails. A wait that crosses the gap says more about the
  log than about people.
- **Many emails share a second.** 164,368 rows do, mostly one email to several
  people. News may pass through two emails of the same second.
- 4,998 rows of the timed file repeat another exactly. They change no arrival.
- "Dept 1" to "Dept 4" of the timed files are not departments 1 to 4 of the label
  file: the first has 309 people, and no labelled department has over 109.

## Questions

| Query | Question |
|---|---|
| `01-shape.sql` | How many people, links and emails, and are there gaps in time? |
| `02-like-with-like.sql` | Do people write to their own department more than chance? |
| `03-department-pairs.sql` | Which departments write to each other far more than their sizes explain? |
| `04-brokers.sql` | Who sits between groups, by constraint and effective size, beside betweenness? |
| `05-broker-agreement.sql` | Do the broker measures agree? |
| `06-broker-roles.sql` | What kind of go-between is each person? Gould and Fernandez's five roles |
| `07-conversation.sql` | Are links answered, and do threes close, more than chance? |
| `08-triples.sql` | Which shapes do three people's emails make, against chance? |
| `09-news-from-one.sql` | From the best-connected person, when could everyone have heard? |
| `10-news-from-anyone.sql` | Of all the routes that links promise, how many worked in time? |
| `11-cut-off-by-time.sql` | Who looks connected, and could hardly get news out? |
| `12-the-last-to-hear.sql` | How did the news get to the last person, step by step? |
| `13-who-to-tell-first.sql` | Which ten people would spread news furthest? |
| `14-spread-control.sql` | Does the simulation reach exactly who it must when nothing is left to chance? |
| `15-communities.sql` | Do groups found from email match the departments? |
| `16-departments-found.sql` | Which departments does email show as one group? |
| `17-inside-departments.sql` | Does news travel faster inside a department? |

**What "could have heard" means.** Every email passes on everything its sender
has heard, and nobody forgets. That is the fastest news could go by email alone,
and says nothing about whether it did. We see no meetings or phone calls.

**Told part-way.** Question 09 starts the news once 0, 25, 50, 75 and 95% of the
emails had been sent, so later starts also have less time left to run.

**What the null model holds fixed.** `rewire` keeps how many people each person
writes to and hears from, and breaks up the answered pairs. So the triples in
question 08 with answered pairs (201, 210, 300) are far above chance partly
because links are answered at all. The triangle count in question 07 does not
have that problem: it ignores directions, and so do its copies. To keep every
person's number of answered pairs too, add `shuffle_reciprocal => true` to the
call for `rewired` in `setup.sql` (`keep_reciprocal => true` holds the pairs
where they are, so a triangle of three answered pairs is in every copy). That
asks another question: which shapes are common given that
links are answered as often as they are? Question 07's first row would then
compare the reciprocity with itself. Nothing reported here was run that way.

**The spread model.** Independent cascade: each person told gets one chance at
each link. It ignores the times. Each score is 2,000 runs with fixed seeds, and
at 1% the size varies by about 10 people between runs, so a mean is good to
about 0.2. The report repeats the question with three other pairs of seeds: the
order at 1% holds, except that the first three swap among themselves. At 5% the
ten random people come out a few ahead because the ten count as reached, and
random ones are often people the news would not have found.

**Inside a department** (question 17) news was not faster: the median waits in
the four are 45 to 83 days, against 51.6 for everyone.

## Run it

This study needs functions newer than the 0.17.0 release, so build `ursa` from
main. `setup.sql` uses `rewire` with `copies`, which is one of them, so no
question runs without it.

```bash
cargo build --release -p ursa-cli
python3 usecases/email/run.py --size sample       # the generated sample, checked
python3 usecases/email/fetch.py                   # mid: seven files from SNAP, 2.5 MB
python3 usecases/email/prep.py --size mid
python3 usecases/email/run.py --size mid --report
```

`prep.py --size sample` regenerates the sample (seed 221). All of these have
been run on a cloud machine with 4 CPUs and 16 GB, shared with other jobs.
There is no `full` size: `mid` is the whole dataset.

## Checks and comparison

[`compare/`](compare/) answers twelve questions with NetworkX, igraph or plain
Python as well, and every answer agrees with Ursa's, on the sample and on
[the real files](reports/2026-12-25-cloud-4cpu-16gb-mid-0.17.0-dev-compare.md).
The one that matters most here: 769,894 arrival times, from each of the 986
people, against one pass over the time-sorted emails in Python. None differ.

`compare/verify.py` checks the sample's `expected/` against the planted truth and
recomputes it without Ursa.

## Data and licence

- **SNAP** (Stanford): [email-Eu-core](https://snap.stanford.edu/data/email-Eu-core.html)
  and [email-Eu-core-temporal](https://snap.stanford.edu/data/email-Eu-core-temporal.html).
  Neither page states a licence, so no rows are redistributed here. SNAP publishes
  no checksums; `usecase.toml` pins those of the files we downloaded.
- **Cite** what the pages name: H. Yin, A. R. Benson, J. Leskovec and D. F.
  Gleich, *Local Higher-order Graph Clustering*, KDD 2017; J. Leskovec, J.
  Kleinberg and C. Faloutsos, *Graph Evolution: Densification and Shrinking
  Diameters*, ACM TKDD 1(1), 2007; A. Paranjape, A. R. Benson and J. Leskovec,
  *Motifs in Temporal Networks*, WSDM 2017.
- **People** are anonymous numbers in the source and stay so. The report shows
  some of those numbers. Do not try to put names to them.
- **The sample** is generated by `generate.py`. See
  [`sample/PROVENANCE.md`](sample/PROVENANCE.md).
