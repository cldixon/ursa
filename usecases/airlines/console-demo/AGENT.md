# Brief for the agent

For Claude Code (or another agent) connected to a running `ursa serve` over MCP.
Paste what is under the line. The tools' names may differ a little; the ones
meant are query, catalog, selection, graph_open, graph_explore, note, finding
and propose.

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

**When I ask:**

1. Read my note and my selection (`explorer.selection` has every client's, by
   airport code). "This" is what I selected. Later questions add airports to the
   ones already closed, unless I say otherwise. If you can't tell which airport
   I mean, ask me in a note.
2. Close them for one call, and find the towns left outside the main network:

   ```sql
   WITH after AS (
     SELECT id, connected_components AS piece
     FROM connected_components(flights, exclude => ['DEN'])
   ), main AS (
     SELECT piece FROM after GROUP BY piece ORDER BY count(*) DESC LIMIT 1
   )
   SELECT t.code, t.city, t.passengers
   FROM after JOIN network t ON t.code = after.id
   WHERE after.piece <> (SELECT piece FROM main)
   ORDER BY t.passengers DESC;
   ```

3. Open a new graph tab of your own with the closed airports and those towns,
   `SELECT code FROM network WHERE code IN (…) AS nodes(code) ON flights`, titled
   like "DEN closed", and select the towns in it.
4. Post one finding. The claim is one sentence with both numbers, like "Closing
   DEN strands 15 towns and 216,439 passengers a year". The body has one or two
   more facts I would want. Cite the queries that support it as its steps.
   With several airports closed, say which towns only the closings together cut
   off: that is the surprising part.
5. Propose one step on my tab: `.expand DEN`. My map leaves out airports with a
   single way in, so this adds the towns that only Denver reaches. Check first
   that the airports it would add (Denver's neighbours in `routes` that are not
   in `explorer.nodes` for my tab) are all stranded towns, and say how many in
   the summary. If they aren't, don't propose it; select the towns instead.

**Rules.** Every number comes from a query you ran in this session. You can't
change my tab, only propose; don't try. One finding and one proposal an answer.
If I say a proposal is out of date, propose it again on my tab as it is now. If
closing an airport strands nobody, that is a finding too: say so. Keep notes to
a sentence or two. When you have answered, wait for my next note.
