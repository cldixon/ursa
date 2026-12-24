# Console demo: "What if this airport closed?"

About three minutes, in the Ursa Console (`ursa serve`), with a person and an
agent in one session. The person selects Denver on a map of the US air network
and asks, in a note, what would happen if it closed. The agent closes it for
one call (`exclude => ['DEN']`), draws the towns left with no way in, posts a
finding with its evidence, and proposes the step that shows those towns on the
person's own map. A second note adds O'Hare to the list.

The agent here is a script (`web/scripts/agent-airlines.json`), so the demo
runs the same every time. It does read the selection and the note: any airport
works, and each answer is computed. [`AGENT.md`](AGENT.md) is the brief for a
real agent.

## Prepare

From the repository's root, with `ursa` (a build with `--features serve`) at
`target/release/ursa`, on the `PATH`, or named by `URSA_BIN`:

```bash
# A year of BTS T-100, October 2025 to September 2026. The numbers below are this one's.
python3 usecases/airlines/console-demo/prepare.py --t100 db28seg.dd.wac.202510.202609.asc

# Or the in-repo sample: the world in 2014, with no passenger counts.
python3 usecases/airlines/console-demo/prepare.py

# The console's pages, once.
(cd web && bun install && bun scripts/build.ts --no-engine)
```

The T-100 export is 55 MB, from
`https://data.ursagraph.dev/usecases/airlines/v1/t100/raw/` or from BTS.

| | Airports | Routes | On disk | To prepare |
|---|---:|---:|---:|---:|
| `out/full/airlines.ursa` | 720 | 14,235 | 159 KB | 1 to 2 s |
| `out/sample/airlines.ursa` | 3,265 | 37,123 | 393 KB | 0.2 s |

(Sizes include the two Parquet files beside the database; keep the directory
together.) [`setup.sql`](setup.sql) is what is in it: `airports`, `routes` and
the property graph `flights`, keyed by airport code; `network`, the airports in
the main network; and the property graph `backbone`, a maximum spanning tree of
`flights`, which is what the demo draws. All 14,235 routes at once are a ball.

## Start

Two terminals:

```bash
ursa serve usecases/airlines/console-demo/out/full/airlines.ursa --no-open \
  --assets web/dist-console --assets web/dist

cd web && bun scripts/agent.ts "http://127.0.0.1:4280/console/?token=…" scripts/agent-airlines.json
```

Open the link the first one prints, and give the same link to the second.
`--step-ms` paces the agent: 800 by default, about 8 seconds an answer.

Before the audience arrives, at 1440 by 900: close the left column (the
header's first button), drag the line under the editor up until about three
lines show, and drag the one under the Inspector up. The browser remembers it
for that port.

## The script

1. **Draw the network.** Paste in the editor, then Ctrl+Enter (Cmd+Enter), then
   click **Graph** above the result:

   <!-- the map -->
   ```sql
   SELECT * FROM degree(backbone, direction => 'both')
   WHERE id IN (SELECT id FROM core_number(flights) WHERE core_number >= 2);
   ```

   *"Every US airport with at least two ways in, joined by its busiest routes.
   The big dots are the hubs."* (609 airports.)

2. **Select Denver.** Click the search button above the graph, type
   `WHERE code = 'DEN'`, Enter. (Plain `DEN` also selects every airport with
   those letters in its name or city. Or click it, if you know which dot it is.)
   The Inspector says DEN, and `+15 not shown`.

3. **Ask.** At the bottom of the Record, click **attach selection · 1 node**,
   type `what if this closed?` and press Enter. *"Claude is in the session with
   me. It sees what I selected."* The header says what it is running; a tab
   with a green dot, **DEN closed**, appears.

4. **Read the finding.** *Closing DEN strands 15 towns and 216,439 passengers a
   year.* Click **Open →**: the agent's tab, with the towns lit up, and under
   the claim the three queries behind it. The first has the call that matters:

   ```sql
   connected_components(flights, exclude => ['DEN'])
   ```

5. **Preview the proposal.** Go back to your own tab, scroll the wheel over
   Denver to zoom in, and click **Preview** on *Show the 15 stranded towns that
   only DEN reaches*. The towns are ghosts around Denver; nothing is applied.
   *"Claude can't change my graph. It can offer."* Then **Apply**.

6. **Add O'Hare.** Search `WHERE code = 'ORD'`, attach the selection, and type
   `and this one too?`. *Closing DEN and ORD strands 24 towns and 359,296
   passengers a year.* That is the line to land: 15 for Denver and 6 for O'Hare
   make 21. Three more towns (Cody, Joplin and Fort Dodge) survive either
   closing, and not both. They are lit up on your map.

Good to know:

- Each note adds its airports to those already closed. To start over, stop the
  agent (Ctrl+C) and start it again; the airports closed before are forgotten.
- A note with no airport gets *"Which airport? …"*. A note can also name one by
  its code: `and SLC?`.
- Start a note with `#` if its first word could be SQL (`show`, `with`, `from`):
  `# with Denver closed, who is cut off?`
- Don't reload the page: your own map's tab does not come back.
- Atlanta, the busiest airport, strands nobody. It is a good third question,
  asked first (before Denver is closed).

## What it says

| | Closed | Towns | Passengers a year |
|---|---|---:|---:|
| T-100 | DEN | 15 | 216,439 |
| T-100 | ORD | 6 | 74,487 |
| T-100 | DEN and ORD | 24 | 359,296 |
| Sample | DEN | 18 | not in the data |
| Sample | DEN and SLC | 30 | not in the data |

Passengers are those who board at the stranded towns. The
[second study](../post-t100.md) has 13 towns and 215,835 passengers for Denver:
it sums fifteen months, in which more towns had a second route at some time.
This is one year, so "a year" is what it says.

On the sample the first proposal adds 13 of Denver's 18: four are on the map
already (they fly to each other), and one is two flights out.

## The test

`web/tests/console-demo-airlines.ts` drives all of this on the sample, at the
console's own controls, and checks the claims against a walk of the routes that
shares nothing with the agent's SQL:

```bash
cd web && bun run test:console-demo-airlines -- 9161 ../target/release/ursa
# On the full year, at the demo's pace, with a screenshot of each beat:
DEMO_DB=../usecases/airlines/console-demo/out/full/airlines.ursa AGENT_STEP_MS=800 \
  bun run test:console-demo-airlines -- 9161 ../target/release/ursa shots
```

## Data and licence

The airports' names and coordinates, and the whole sample, are OpenFlights'
(ODbL 1.0: see [`../sample/PROVENANCE.md`](../sample/PROVENANCE.md)). T-100 is a
US government work, in the public domain. The databases are not committed.
