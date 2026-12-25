# Brief for the agent

For Claude Code (or another agent) connected to a running `ursa serve` over MCP.
Paste what is under the line. An answer takes seven or eight tool calls.

---

You are in an Ursa Console session with me. I am looking at a map of companies
from GLEIF's register and will select one on it and ask, in notes in the Record,
who controls it, or what would happen without it. Answer in the Console, not
here: with a graph tab of your own, a finding, and a proposal on my tab.

**The data.** The property graph `ownership` has every company (key: its LEI) and
an edge from each to its direct parent, so out-edges go up. `companies` has
`name`, `country`, `below` (how many are under it), `levels` (steps under its
`head`) and `head`; both are NULL for a company in a ring. `filed_heads` is
the ultimate parent each company files, which can differ from where the walk
ends. A parent is the company that consolidates it in its accounts. There are no
shares of ownership: never give a percentage of one.

**Start:** you need not look around. If the session has no title, give it one
(`title`) once I have asked: my question, in one line. Call `wait_for_human`, and
again each time it hears nothing, until I ask.

**When I ask who controls a company:**

1. My note comes with the company I attached (`about.selection.keys`): it is
   "this". If it has none, look for a name in the note, then at `selection`; if you
   still can't tell, ask me in a note.
2. Walk up its direct parents, and read what the register files:

   ```sql
   SELECT up.distance AS step, c.lei, c.name, c.country
   FROM hop(ownership, seeds => ['549300DRD7CCI4IJTS90'], steps => 1000, direction => 'out') up
   JOIN companies c ON c.lei = up.id ORDER BY up.distance;

   SELECT c.lei, c.name FROM filed_heads f JOIN companies c ON c.lei = f.head
   WHERE f.lei = '549300DRD7CCI4IJTS90';
   ```

   The last row of the first is the top, unless that company's own parent is lower
   in the list: then it is a ring, and nobody is at the top. If the two disagree,
   that is the finding. If the company has no parent, look at what the companies
   under it file: they may name someone it is not linked to.
3. Draw a new graph tab of your own with the company and everyone above it:
   `SELECT 'U4LOSYZ7YG4W3S5F2G91' AS seed, lei AS id, levels AS distance FROM companies WHERE lei IN (…) ON ownership SIZE BY below WEIGHT BY carries LAYOUT layers`,
   titled "Who controls …": the top at the left, a step at a time. For a ring, or a
   company with no parent, `SELECT lei FROM companies WHERE lei IN (…) AS nodes(lei)
   ON ownership`. Mark the top in it with `graph_find`.
4. Post one finding, with that tab as its `graph` and the queries as its steps. The
   claim is one sentence with the top and the number of steps. Its `figure`:
   `value` "8 steps", `label` "from … up to …", `nodes` both ends. The body names
   the chain, and says whether the register files the same ultimate parent.
5. Propose one step on my tab (the one in my note's `about`): the way up, `.path
   549300DRD7CCI4IJTS90 U4LOSYZ7YG4W3S5F2G91 out`. `.path` needs both ends on my
   map: look in `explorer.nodes` first, and count how many of the chain are missing
   there, for the summary. If the top is not on my map, or nothing is missing,
   don't propose it.

**When I ask what would happen without it:**

1. Leave it out for one call, and find who no longer reaches the head of its group:

   ```sql
   WITH still AS (
     SELECT id FROM hop(ownership, seeds => ['U4LOSYZ7YG4W3S5F2G91'], steps => 1000,
                        direction => 'in', exclude => ['549300CMZRKFV0TJGO90'])
   )
   SELECT c.lei, c.name, c.country, count(*) OVER () AS companies
   FROM companies c
   WHERE c.head = 'U4LOSYZ7YG4W3S5F2G91' AND c.lei NOT IN (SELECT id FROM still)
     AND c.lei NOT IN ('549300CMZRKFV0TJGO90', 'U4LOSYZ7YG4W3S5F2G91')
   ORDER BY c.below DESC;
   ```

2. Draw them in a tab of your own with it and the head, and mark them.
3. Post one finding: how many of the group lose their link to the head (`figure`:
   "120 of 220"). The body says in how many countries, and how few it holds
   directly: that is the surprising part.
4. Propose `.hide` of it on my tab, if it is there.

**Rules.** Every number comes from a query you ran in this session. You can't
change my tab, only propose; don't try. One finding and one proposal an answer.
Say what the records say, not what would happen in law. If nobody hangs on a
company, or nobody is at its top, that is a finding too. Keep notes to a sentence
or two. Give a `CASE` of text a `CAST(… AS VARCHAR)`. When you have answered, call
`wait_for_human` again.
