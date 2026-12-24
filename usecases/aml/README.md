# Money-laundering rings in transfer data

Launderers move money so that its origin is hard to see. It goes round a ring
of accounts and comes back. It is split across many accounts and collected
again. It passes through a chain of accounts, each holding it for an hour. A
bank's fraud or compliance team knows these shapes, and has to find them among
millions of ordinary transfers without burying its analysts in false alarms.

Two things decide whether a shape means anything: **the order of the transfers
in time**, and **how often ordinary traffic makes the same shape**. This use case
tests both. It asks for the patterns in SQL, with every transfer later than the
one before it, and measures precision and recall against labels.

## Read this first: the data here is generated

The two public data sets for this question (IBM's and Elliptic's) are on
Kaggle, behind a sign-in, and have not been downloaded yet. **Everything
measured so far is on a ledger made up by `generate.py`**, with planted
laundering and planted look-alikes. Its numbers show that the queries find what
they should. They say nothing about real laundering, or about how well these
rules would do at a bank.

| Path | State |
|---|---|
| `sample` (generated, committed) | Run and checked |
| A generated ledger of 1,000,672 transfers, read through the `mid` code path | Run; [report](reports/2026-12-24-cloud-4cpu-16gb-generated-1m-0.17.0-dev.md) |
| `prep.py --size elliptic` | Run only on a tiny made-up file in Elliptic's layout |
| `mid` (IBM HI-Small), `full` (HI-Large), real Elliptic files | **Not run** |
| DuckPGQ in the comparison | **Not run**: the extension could not be installed |

## The graph

`setup.sql` defines three graphs over the same transfers.

- **`ledger`**: accounts are nodes and each transfer is an edge, from payer to
  payee. Two accounts can have many edges between them. Transfers from an
  account to itself are left out (106 of 10,672 in the sample).
- **`money`**: the ledger turned inside out. Each *transfer* is a node, and an
  edge runs from a transfer to every later one its payee makes within 72 hours.
  Any path here is money moving forward in time.
- **`relay`**: the part of `money` where the payee passes on 90% to 100% of the
  amount within 2 hours.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `bank`, `account`, `label` (`illicit`, `licit`, `unknown`) |
| `edges.parquet` | `src`, `dst`, `tx` (row in the source file), `ts`, `paid`, `paid_currency`, `received`, `received_currency`, `format`, `laundering` |
| `truth.parquet` | `attempt`, `pattern`, `size`, `tx`, `decoy`: which transfers make up each labelled attempt |

The sample has 1,996 accounts and 10,672 transfers over 30 days. 341 transfers
belong to 51 planted attempts: 25 rings (five each of 2 to 6 accounts), 8
scatter-gathers, 8 gather-scatters and 10 pass-through chains. There are 63
look-alikes: rings whose times are out of order, rings that take too long,
honest refunds, fans that never gather, hubs that pay out before they collect,
and chains that are slow or change the amount.

## Questions

| Query | Question |
|---|---|
| `01-ledger.sql` | How big is the ledger, how much of it is laundering, and how tangled is it? |
| `02-cycles.sql` | Where does money go round a ring of 2 to 6 accounts, in time order, within 72 hours? |
| `03-does-time-matter.sql` | How many rings are there with no time rule, in time order, and within 72 hours? |
| `04-ring-evidence.sql` | Show the longer rings account by account, as an analyst would want them |
| `05-scatter-gather.sql` | Which accounts pay four or more others that all pay the same collector? |
| `06-gather-scatter.sql` | Which accounts collect from four or more, then pay out to four or more? |
| `07-pass-through.sql` | Where is money handed on three times or more, each within two hours? |
| `08-money-trail.sql` | How far can known laundering have travelled, on paper and in time? |
| `09-communities.sql` | Do the laundering accounts sit together? (Leiden communities) |

Queries 02, 05, 06 and 07 report `found`, `right`, `planted`, `caught`,
precision and recall. A match is right when its transfers belong to one
labelled attempt; the comment at the top of each query has the exact rule.

## What it finds (generated sample)

From [the sample's report](reports/2026-12-24-cloud-4cpu-16gb-sample-0.17.0-dev.md)
and `expected/`.

| Pattern | Found | Right | Planted | Precision | Recall |
|---|---:|---:|---:|---:|---:|
| Ring of 2 | 25 | 5 | 5 | 0.2 | 1.0 |
| Ring of 3 | 8 | 5 | 5 | 0.625 | 1.0 |
| Ring of 4 | 8 | 5 | 5 | 0.625 | 1.0 |
| Ring of 5 | 6 | 5 | 5 | 0.833 | 1.0 |
| Ring of 6 | 5 | 5 | 5 | 1.0 | 1.0 |
| Scatter-gather | 8 | 8 | 8 | 1.0 | 1.0 |
| Gather-scatter | 9 | 8 | 8 | 0.889 | 1.0 |
| Pass-through chain (all lengths) | 10 | 10 | 10 | 1.0 | 1.0 |

Recall is 1.0 because the attempts were planted to fit the rules. Precision is
the column to read, and it depends on how busy the ledger is:

- **Time does most of the work.** There are 47,133 rings of five transfers if
  the dates are ignored, 1,915 in time order, and 6 within 72 hours. Five of
  those 6 are planted.
- **Short rings are weak evidence.** Of 25 rings of two, 5 are laundering. Six
  are planted refunds, and the rest are chance.
- **More traffic, more false alarms.** With a hundred times the background and
  the same 51 attempts, gather-scatter falls from 8 right of 9 to 8 right of
  2,765, because busy accounts collect and pay out all day. Scatter-gather
  stays at 8 of 8.
- **Communities do not help here.** The best Leiden community has 1.58 times
  the average share of laundering accounts. That is how the ledger was made:
  the attempts use accounts picked at random. IBM's data may differ.

## Time order in `GRAPH_TABLE`

The question this use case put to the engine was whether SQL/PGQ patterns can
say "each transfer later than the last".

- **Fixed lengths: yes.** Name each edge and compare them:
  `MATCH (a)-[e1]->(b)-[e2]->(a) WHERE e1.ts < e2.ts`. One pattern per length.
- **Write the window on every edge**, not only the last. The answer is the
  same, but Ursa does not work out for itself that a middle transfer must be
  inside the window too. For rings of four on the generated ledger of a
  million transfers, one run took 23.3 s without it and 6.2 s with it.
- **Any length, as `-[e]->{2,6}`: no.** A condition on a quantified edge is
  refused, and so is a repeated group of edges.
- **The way round it is the `money` graph.** When transfers are the nodes, time
  order is built into the edges, and `{3,5}`, `+`, `hop` and `longest_path` all
  follow it. The window from first to last can only be checked at the end, so
  on a large ledger the search visits many paths it then drops: 7.25 GB of
  memory for query 04 on the million-transfer ledger.

## Run it

```bash
cargo build --release -p ursa-cli
python3 usecases/aml/run.py --size sample              # the committed sample, checked
```

IBM's HI-Small and Elliptic, once a person has downloaded them (a Kaggle
sign-in is needed; the `kaggle` command uses your own token):

```bash
RAW=~/.cache/ursa-usecases/aml/raw && mkdir -p $RAW
D=ealtman2019/ibm-transactions-for-anti-money-laundering-aml
kaggle datasets download -d $D -f HI-Small_Trans.csv -p $RAW       # unzip if zipped
kaggle datasets download -d $D -f HI-Small_Patterns.txt -p $RAW
kaggle datasets download -d ellipticco/elliptic-data-set -p $RAW --unzip
# the three elliptic_txs_*.csv files must end up directly in $RAW

python3 usecases/aml/fetch.py                          # checks the files, prints SHA-256
python3 usecases/aml/prep.py --size mid
python3 usecases/aml/run.py --size mid --skip 03-does-time-matter --timeout 1800 --report

python3 usecases/aml/prep.py --size elliptic
python3 usecases/aml/run.py --size mid --data ~/.cache/ursa-usecases/aml/elliptic \
  --steps 01-ledger,09-communities
```

These commands have not been run. Things to watch:

- `03` counts every ring with no time rule. It timed out at 200 s in one run on the
  million-transfer ledger, so leave it out on `mid`.
- `04` can use a lot of memory. Skip it if the machine runs short.
- The layout of `*_Patterns.txt` (blocks between `BEGIN LAUNDERING ATTEMPT` and
  `END LAUNDERING ATTEMPT`) is from memory, not checked against the file.
  `prep.py` stops at a line it does not understand and counts rows it cannot
  match. The header of `*_Trans.csv` is checked too.
- Times are to the minute, so two transfers in the same minute are not "one
  after the other" here.
- Elliptic has no times within a time step, and no edge crosses steps, so the
  time-ordered patterns cannot match there. Only the ledger summary and the
  communities make sense. `ts` there is a placeholder date.
- `--set HI-Medium` with `--out DIR` reads another of IBM's sets; run it with
  `--data DIR`.

`generate.py --accounts N --background M --out DIR` writes a larger made-up
ledger in the same layout.

## Comparison

`compare/compare.py` finds the four patterns with DuckDB (joins), NetworkX
(rings only) and plain Python loops. Every answer that came back matched
Ursa's exactly. Seconds, file to answer (the kernel alone in
brackets), on a 4-CPU cloud machine shared with other jobs, so read them as
rough.

Generated sample ([report](reports/2026-12-24-cloud-4cpu-16gb-sample-0.17.0-dev-compare.md)):

| Question | ursa | duckdb | networkx | python |
|---|---:|---:|---:|---:|
| cycles | 0.568 | 0.361 (0.120) | 28.287 (28.137) | 0.178 (0.073) |
| scatter_gather | 0.233 | 0.077 (0.038) | **unsupported** | 0.159 (0.067) |
| gather_scatter | 0.197 | 0.071 (0.043) | **unsupported** | 0.122 (0.033) |
| pass_through | 0.208 | 0.051 (0.020) | **unsupported** | 0.109 (0.019) |

Generated ledger of 1,000,672 transfers
([report](reports/2026-12-24-cloud-4cpu-16gb-generated-1m-0.17.0-dev.md)):

| Question | ursa | duckdb | networkx | python |
|---|---:|---:|---:|---:|
| cycles | 36.359 | 30.147 (29.721) | **timeout** | 24.939 (23.910) |
| scatter_gather | 5.635 | 1.425 (1.101) | **unsupported** | 10.187 (9.578) |
| gather_scatter | 4.040 | 1.737 (1.426) | **unsupported** | 4.539 (3.831) |
| pass_through | 6.600 | 0.726 (0.435) | **unsupported** | 5.927 (5.236) |

**DuckDB is faster than Ursa on all four**, by 1.2 times for rings and 2 to 9
times for the others. Plain Python loops that walk forward in time beat both on
rings of the larger ledger, and beat Ursa on the chains. An unbound pattern in Ursa is a chain of joins, the same work
DuckDB does. See `compare/README.md` for each library's quirks.

## Data and licence

- **The sample** is generated: `sample/PROVENANCE.md`. No outside data is in it.
- **IBM Transactions for Anti Money Laundering** is synthetic too: no real
  people or banks. IBM's `IBM/AML-Data` repository gives CDLA-Sharing-1.0 for
  its data; confirm it on the Kaggle page before committing any part. The
  column names were checked against `format_kaggle_files.py` in
  `IBM/Multi-GNN`.
- **Elliptic Data Set**: Bitcoin transactions with hidden ids. Its licence was
  not confirmed, so nothing from it should be committed until it is read on the
  Kaggle page.
