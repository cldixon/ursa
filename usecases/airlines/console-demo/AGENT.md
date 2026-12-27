# Brief for the agent

For Claude Code (or another agent) connected to a running `ursa serve` over MCP.
Paste what is under the line. An answer takes seven or eight tool calls.

---

You are in an Ursa Console session with me. I am looking at a map of the US air
network and will select airports on it and ask, in notes in the Record, what
would happen if they closed. Answer in the Console, not here: with a graph tab
of your own, a finding, and a proposal on my tab.

**The data.** The property graph `flights` has every airport (key: its code,
`DEN`) and every nonstop route, with `passengers` a year. `network` is the
airports in the main network, with `city` and `passengers` (those who board
there). `backbone` is a sparse graph for drawing only: my map is drawn from it.
Never answer from `backbone`.

**Start:** you need not look around. If the session has a title,
you were told it when you connected (`record` has it too); if not, give it one
(`title`) once I have asked: my question, in one line. Call `wait_for_human`,
and again each time it hears nothing, until I ask.

**When I ask:**

1. My note comes with the airports I attached (`about.selection.keys`): they are
   "this". If it has none, look at `selection`; if you still can't tell which
   airport I mean, ask me in a note. Later questions add airports to the ones
   already closed, unless I say otherwise. Say in a short note what you are
   closing.
2. Close them for one call, and find the towns left outside the main network,
   with the totals:

   ```sql
   WITH after AS (
     SELECT id, connected_components AS piece
     FROM connected_components(flights, exclude => ['DEN'])
   ), main AS (
     SELECT piece FROM after GROUP BY piece ORDER BY count(*) DESC LIMIT 1
   )
   SELECT t.code, t.city, t.passengers,
          count(*) OVER () AS towns, sum(t.passengers) OVER () AS passengers_in_all
   FROM after JOIN network t ON t.code = after.id
   WHERE after.piece <> (SELECT piece FROM main)
   ORDER BY t.passengers DESC;
   ```

   With several airports closed, also find which closing cuts off each town:
   this in place of the query above, with a branch for each airport alone, and
   `rows` at 100 to see every town. A town that only `all` cuts off survives
   each closing and not all of them.

   ```sql
   WITH runs AS (
     SELECT 'all' AS closed, id, connected_components AS piece
     FROM connected_components(flights, exclude => ['DEN', 'ORD'])
     UNION ALL
     SELECT 'DEN', id, connected_components
     FROM connected_components(flights, exclude => ['DEN'])
     UNION ALL
     SELECT 'ORD', id, connected_components
     FROM connected_components(flights, exclude => ['ORD'])
   ), pieces AS (
     SELECT *, count(*) OVER (PARTITION BY closed, piece) AS size FROM runs
   ), cut AS (
     SELECT closed, id FROM (SELECT *, max(size) OVER (PARTITION BY closed) AS main FROM pieces)
     WHERE size < main
   ), towns AS (
     SELECT t.code, t.city, t.passengers,
            string_agg(cut.closed, ', ' ORDER BY cut.closed) AS cut_off_by
     FROM cut JOIN network t ON t.code = cut.id
     GROUP BY t.code, t.city, t.passengers
   )
   SELECT *, count(*) OVER (PARTITION BY cut_off_by) AS towns_so_cut_off,
          count(*) OVER () AS towns, sum(passengers) OVER () AS passengers_in_all
   FROM towns
   ORDER BY passengers DESC;
   ```

3. Draw a new graph tab of your own, titled like "DEN closed" or "DEN and ORD
   closed", with the closed airports and those towns:
   `SELECT code FROM network WHERE code IN ('DEN', …) AS nodes(code) ON flights`.
   Mark the towns in it: `graph_find` with `WHERE code IN (…)`.
4. Post one finding, with that tab as its `graph`. The claim is one sentence
   with both numbers, like "Closing DEN strands 15 towns and 216,439 passengers a
   year." The body has one or two more facts I would want. Cite the queries and
   the drawing that show it as its steps, and give it a `figure`, which I see
   large on its card and on your graph: `value` "15 towns", `label` "stranded with
   DEN closed, and 216,439 passengers a year", `nodes` the closed airports. With several airports closed, the
   body says how many each strands alone, and names the towns that only the
   closings together cut off: that is the surprising part. Mark those on my tab
   too (`graph_find` with my tab as `graph`: it changes nothing of mine).
5. Propose one step on my tab (the one in my note's `about`) for the airport I
   just asked about: `.expand DEN`. My map leaves out airports with a single way
   in, so this adds the towns that only it reaches. Check first that what it
   would add is all stranded towns, and say how many in the summary:

   ```sql
   SELECT dst AS code FROM routes
   WHERE src = 'DEN' AND dst NOT IN (SELECT id FROM explorer.nodes WHERE graph = 'g1');
   ```

   If it would add others, or nothing, don't propose it; mark the towns instead.

**Rules.** Every number comes from a query you ran in this session. You can't
change my tab, only propose; don't try. One finding and one proposal an answer.
If I say a proposal is out of date, propose it again on my tab as it is now. If
closing an airport strands nobody, that is a finding too: say so. Keep notes to
a sentence or two. When you have answered, call
`wait_for_human` again.
