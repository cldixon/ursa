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

Open the link the first one prints with `&layout=log` added, and give the same
link (with or without it) to the second. That is the **log layout**, the one to
present in: the Record as a log at the left, one large canvas at the right. The
browser remembers it for that port; the rail's second button goes to the
workspace (the editor, the result tabs and the Inspector) and the workspace's
header has a button back. It is drawn for dark: the header's last button
switches. Nothing needs rearranging in either layout at 1440 by 900.

`--step-ms` paces the agent: 800 by default, about 8 seconds an answer.

## The script

In the log layout. Where the workspace differs, [see below](#in-the-workspace).

1. **Draw the network.** Paste in the box under the log, then Ctrl+Enter
   (Cmd+Enter):

   <!-- the map -->
   ```sql
   SELECT * FROM degree(backbone, direction => 'both')
   WHERE id IN (SELECT id FROM core_number(flights) WHERE core_number >= 2);
   ```

   *"Every US airport with at least two ways in, joined by its busiest routes.
   The big dots are the hubs."* (609 airports. The canvas opens on the graph.)

2. **Select Denver.** Click Search, the rail's last button, type
   `WHERE code = 'DEN'`, Enter. (Plain `DEN` also selects every airport with
   those letters in its name or city. Or click it: the hubs are named.) A line
   at the canvas's corner says *Denver International Airport DEN*; **Details**
   opens the Inspector.

3. **Ask.** In the box, click **attach selection · Denver International
   Airport**, type `what if this closed?` and press Enter. The note says
   *Denver International Airport · on your map*. *"Claude is in the session with
   me. It sees what I selected."* The header says what it is running, and its
   steps gather in one line of the log. Your map stays as it is.

4. **Read the finding.** *Closing DEN strands 15 towns and 216,439 passengers a
   year.* Click **Open →**: the canvas shows the agent's graph, with the towns
   lit up, and under the claim is the evidence. Its first line is the call that
   matters:

   ```sql
   connected_components(flights, exclude => ['DEN'])
   ```

   Click it to see the 15 towns as rows; click the claim to go back.

5. **Preview the proposal.** Click **Preview** on *Show the 15 stranded towns
   that only DEN reaches*. The canvas goes back to your map, with the towns as
   ghosts around Denver; nothing is applied. (Scroll the wheel over Denver to
   zoom in.) *"Claude can't change my graph. It can offer."* Then **Apply**: the
   card becomes the step, *Claude proposed · you applied*, where it stood.

6. **Add O'Hare.** Search `WHERE code = 'ORD'`, attach the selection, and type
   `and this one too?`. *Closing DEN and ORD strands 24 towns and 359,296
   passengers a year.* That is the line to land: 15 for Denver and 6 for O'Hare
   make 21. Three more towns (Cody, Joplin and Fort Dodge) survive either
   closing, and not both. They are lit up on your map.

### In the workspace

The same story, without `&layout=log`: paste the query in the editor, and click
**Graph** above the result; search with the button above the graph; the agent's
graph is a tab with a green dot, **DEN closed**, beside yours; and the note, the
finding and the proposal are in the Record at the right.

Good to know:

- Each note adds its airports to those already closed. To start over, stop the
  agent (Ctrl+C) and start it again; the airports closed before are forgotten.
- A note with no airport gets *"Which airport? …"*. A note can also name one by
  its code: `and SLC?`.
- The box takes SQL, commands and notes, and its button says which it took the
  text for: **Run** or **Post**. `with Denver closed, who is cut off?` is a
  note. Where it could be either, a switch beside it changes it; `#` in front
  always makes a note, and `;` at the end always makes SQL.
- Applying one proposal makes another one waiting on the same map out of date,
  even an unrelated one: **Ask Claude to redo** brings it back.
- A reload keeps your map (it is laid out again) and the canvas on what it
  showed.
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
console's own controls, in the log layout and then in the workspace
(`DEMO_LAYOUT=log` for one of them), and checks the claims against a walk of the routes that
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
