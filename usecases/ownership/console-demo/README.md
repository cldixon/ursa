# Console demo: who really controls this company?

The second demo of the Ursa Console (`ursa serve`), on company ownership. The
first is [the US air network](../../airlines/console-demo/README.md). Two stories
on one database:

1. ["Who really controls this company?"](#who-really-controls-this-company), a
   person and an agent in one session. About three minutes.
2. [Level by level](#level-by-level): the same group as its companies file it,
   step by step, and as one star. About a minute.

The person picks a fund company in Mauritius out of a register and asks, in a
note, who controls it. The agent walks up its parents, eight steps to Standard
Chartered PLC, checks that against the ultimate parent the register files, posts
the finding and proposes the way up on the person's own map. Then the person
asks what would happen without one holding company in the middle: 120 of the
group's 220 companies hang on it.

The agent here is a script (`web/scripts/agent-ownership.json`), so the demo runs
the same every time. It does read the selection and the note: any company works,
and each answer is computed. [`AGENT.md`](AGENT.md) is the brief for a real agent.

> **The companies and the records are real**, from GLEIF's public register of
> legal entities as published on 2026-12-24
> ([provenance](../sample/gleif/PROVENANCE.md)). A *parent* here is the company
> that consolidates another in its accounts, as filed. It is not every owner, and
> GLEIF gives no share of ownership. The cut is 14 whole groups, 840 companies,
> picked because each shows something: counts from it say nothing about the
> register as a whole. It keeps names only for companies that hold another; the
> rest go by country and the end of their LEI, like *HK …TK81*.

## Prepare

From the repository's root, with `ursa` (a build with `--features serve`) at
`target/release/ursa`, on the `PATH`, or named by `URSA_BIN`:

```bash
python3 usecases/ownership/console-demo/prepare.py     # under a second, no download

# The console's pages, once.
(cd web && bun install && bun scripts/build.ts --no-engine)
```

[`setup.sql`](setup.sql) is what is in `out/ownership.ursa`: `companies` (with
`below`, how many are under each, and `levels`, how many steps it is under its
`head`), `parents` (both kinds GLEIF records, `direct` and `ultimate`),
`filed_heads` (each company's ultimate parent, as filed), and the property graph
`ownership`, from each company to its direct parent, keyed by LEI. Following an
arrow goes up. An edge's `carries` is how many companies are held through it.

## Start

Two terminals:

```bash
ursa serve usecases/ownership/console-demo/out/ownership.ursa --read-only --no-open \
  --assets web/dist-console --assets web/dist

cd web && bun scripts/agent.ts "http://127.0.0.1:4280/console/?token=…" scripts/agent-ownership.json
```

(`--read-only` because nothing here writes; without it, the first step on a graph
can be marked *failed* over a harmless note about another session.)

Open the link the first one prints with `&layout=log` added, and give the same
link to the second. Draw the map (step 1) before asking anything.

## Who really controls this company?

In the log layout. In the workspace (without `&layout=log`) it is the same story:
paste the query in the editor and click **Graph** above the result; the Record is
at the right.

1. **Draw the map.** Paste in the box under the log, then Ctrl+Enter (Cmd+Enter):

   <!-- the map -->
   ```sql
   -- @title Four countries, and the head of every group
   .graph SELECT lei FROM companies
     WHERE (country IN ('HK', 'MU', 'MY', 'SG') AND levels > 0) OR (levels = 0 AND below > 0)
     AS nodes(lei) ON ownership SIZE BY below WEIGHT BY carries COLOR BY country;
   ```

   *"The companies we deal with in Hong Kong, Malaysia, Mauritius and Singapore,
   and the 31 companies at the head of a group. A dot's size is how many companies
   are under it. Most of the small ones are joined to nothing here: whoever is in
   between is somewhere else."* (118 companies, 61 links.)

2. **Select the fund.** Click Search, the rail's last button, type
   `WHERE lei = '549300DRD7CCI4IJTS90'`, Enter. The corner says *STANDARD CHARTERED
   PRIVATE EQUITY (MAURITIUS) III LIMITED*. (`mauritius` alone finds it too.)

3. **Ask.** In the box, click **attach selection**, type
   `who really controls this?` and press Enter.

4. **Read the finding.** *STANDARD CHARTERED PLC is at the top, 8 steps above
   STANDARD CHARTERED PRIVATE EQUITY (MAURITIUS) III LIMITED.* Click **Open →**:
   the canvas shows the agent's graph, the chain and nothing else, the PLC at
   the left, a step at a time, with **8 steps** over it. *"Eight companies above a fund in Mauritius: two in Hong
   Kong, six in the UK. And the agent checked: the register files the same ultimate
   parent."* The first line of evidence is the walk:

   ```sql
   hop(ownership, seeds => ['549300DRD7CCI4IJTS90'], steps => 1000, direction => 'out')
   ```

5. **Preview the proposal, and apply it.** *Show the 5 missing companies between
   … and STANDARD CHARTERED PLC.* **Preview** draws the way up as ghosts on your
   own map; **Apply** makes it yours. *"The fund and the group's head were both on
   my map all along. Now I can see what joins them."* (The new companies land near
   what they are linked to, so the way up zigzags; and they are small and grey, as
   a step adds companies without their size and colour.)

6. **Take one out.** Search `WHERE lei = '549300CMZRKFV0TJGO90'` (STANDARD
   CHARTERED HOLDINGS LIMITED, on the way up), attach the selection, and type
   `what if this one were gone?` *Without STANDARD CHARTERED HOLDINGS LIMITED, 120
   of the 220 companies under STANDARD CHARTERED PLC lose their link to it.* That
   is the line to land: *"It holds two companies directly. Two. And more than half
   the group, in 35 countries, hangs on it."* The agent left it out for one call,
   `exclude => ['549300CMZRKFV0TJGO90']`; nothing was deleted.

7. **Apply** *Take STANDARD CHARTERED HOLDINGS LIMITED off your map*: the way up
   comes apart. `u` over the graph (Undo) brings it back.

8. **Rank by.** With nothing selected (Esc), click **Details** at the canvas's
   corner. **Rank by** Degree: the company you just removed is nowhere in the list,
   with 3 links. Choose **Betweenness** and Run: it is second of 840, after the
   PLC. *"How many links it has says nothing. What passes through it does."*

### Three more to ask

Each is on the map, and each is a different kind of answer:

| Select | Ask | The answer |
|---|---|---|
| Skanska Central Europe Holding AB | `who controls this?` | It has no parent on file, but 20 companies under it name Skanska AB as their ultimate parent. No link leads there. |
| `WHERE lei = '549300T5E2EY0P3STK81'` (HK …TK81) | `who controls this?` | Standard Chartered PLC, 2 steps up. But the register files OLEA GLOBAL PTE. LTD., the step in between, as its ultimate parent. |
| Nothing: name it | `who controls Impact?` | Nobody is at the top: IMPACT and INTERNATIONAL SALES (I.S.) each name the other as direct parent. One of the register's two rings; it looks like a filing error. |

Good to know:

- A note is about the company attached to it; else the one it names, spelled as
  in the register; else the one selected. With none, the agent says how to ask.
- `without`, `gone`, `removed`, `sold`, `closed` and the like ask the second
  question. Anything else asks who controls it.
- To be left with the way up alone: Shift+click its companies, then `H` (Hide
  others, also in the right-click menu). `p` pins them; `u` undoes each.
- "Lose their link" is about the records: these are the companies whose chain of
  parents runs through that one. It is not a claim about what would happen in law.

## Level by level

With no agent. Paste it in the box under the log, then Ctrl+Enter:

<!-- the levels -->
```sql
-- @title Standard Chartered
-- @param levels slider 1|2|3|4|5|6|7|8|9
-- @param parent toggle 'direct'|'ultimate'
.graph SELECT src, dst, carries FROM parents JOIN companies ON lei = src
  WHERE parent = $parent AND head = 'U4LOSYZ7YG4W3S5F2G91' AND levels <= $levels
  NODES (SELECT lei AS id, name, below FROM companies)
  SIZE BY below WEIGHT BY carries LABEL BY name;
```

1. **One level.** *"The 15 companies Standard Chartered PLC holds directly. Most
   people stop here."*
2. **Drag the slider to 9.** *"220 companies, nine levels down."*

   | Levels | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 |
   |---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
   | Companies | 15 | 54 | 118 | 180 | 197 | 206 | 214 | 219 | 220 |

3. **Click ultimate.** *"The same 220 companies, by the other field on the same
   form: who is at the very top. All the structure is gone."* It is a star, with
   one line that does not go to the middle: HK …TK81, which files OLEA GLOBAL PTE.
   LTD. *"219 of 220 agree. That one is a record to check."*

There is no slider for a minimum share of ownership, the obvious knob for a graph
like this: GLEIF does not record shares. The UK register does (in bands), and
this use case has not run on it.

## The tests

`web/tests/console-demo-ownership.ts` drives all of this at the console's own
controls, in the log layout and in the workspace (`DEMO_LAYOUT=log` for one of
them), and checks the claims against a walk of the parents that shares nothing
with the agent's SQL:

```bash
cd web && bun run test:console-demo-ownership -- 9163 ../target/release/ursa
# At the demo's pace, with a screenshot of each beat:
AGENT_STEP_MS=800 bun run test:console-demo-ownership -- 9163 ../target/release/ursa shots
```

## Data and licence

GLEIF golden copy, CC0 1.0: see
[`../sample/gleif/PROVENANCE.md`](../sample/gleif/PROVENANCE.md). The database is
not committed.
