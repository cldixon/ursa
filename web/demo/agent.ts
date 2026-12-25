// The hosted Console's agent: a script (scripts/agent-script.ts says the
// language), not a model, and the same one on every dataset. It answers one
// question about whatever the person selects: what is cut off from the rest
// without it? Each answer is computed, by queries the Record shows, and
// everything else it is asked gets the same reply: what it can do.
import type { Script } from "../scripts/agent-script";
import type { Dataset } from "./datasets";

export const AGENT = "Scripted agent";

/** Said once as it joins, and again when a note selects nothing. */
export const CAN = "I'm a script, not a model, and I answer one question: what is cut off from the rest without this? Select one or more nodes in the graph, attach the selection to a note and post it.";

export function agentFor({ graph, key, names, noun }: Dataset): Script {
  const picked = "${sql:picked.table[*].id}";
  const lost = "${sql:lost.table[*].id}";
  const who = "${and:picked.table[*].name}";
  const some = `\${n:lost.table.length|${noun}}`;
  const many = noun.split("/")[1] ?? `${noun}s`;
  const one = noun.split("/")[0];
  // The pieces the picked nodes were in, before and after.
  const pieces = [
    `WITH before AS (SELECT id, connected_components AS whole FROM connected_components(${graph})),`,
    `hit AS (SELECT DISTINCT whole FROM before WHERE id IN (${picked})),`,
    `after AS (`,
    `  SELECT a.id, a.connected_components AS piece, b.whole`,
    `  FROM connected_components(${graph}, exclude => [${picked}]) a JOIN before b ON b.id = a.id`,
    `  WHERE b.whole IN (SELECT whole FROM hit)`,
    `), sizes AS (`,
    `  SELECT piece, row_number() OVER (PARTITION BY whole ORDER BY count(*) DESC, piece) AS place`,
    `  FROM after GROUP BY whole, piece`,
    `)`,
  ];
  const cut = ["$picked.table[0]", "$lost.table[0]"];
  return {
    steps: [
      { op: "note.post", args: { text: CAN } },
      {
        op: "repeat",
        steps: [
          { op: "wait.note", args: { pending: true }, save: "asked", pause: 0 },
          {
            // The asker's selection: the graph the note carries, if it carries one.
            op: "query",
            args: {
              sql: [
                "-- Looked up what you selected",
                "WITH asked AS (",
                "  SELECT CAST(id AS VARCHAR) AS id, graph FROM explorer.selection",
                "  WHERE client = ${sql:asked.client.id}",
                "    AND graph = coalesce(${sql:asked.note.anchor.selection.graph}, graph)",
                ")",
                "SELECT n.id, n.name, (SELECT max(graph) FROM asked) AS tab",
                `FROM (${names}) n WHERE CAST(n.id AS VARCHAR) IN (SELECT id FROM asked)`,
                "ORDER BY n.name LIMIT 20",
              ],
            },
            save: "picked",
          },
          { op: "note.post", when: "!$picked.table[0]", args: { text: CAN } },
          {
            op: "query",
            when: "$picked.table[0]",
            args: {
              sql: [
                "-- Worked out what is cut off without it",
                ...pieces,
                "SELECT n.id, n.name FROM after a JOIN sizes s ON s.piece = a.piece",
                `JOIN (${names}) n ON n.id = a.id WHERE s.place > 1 ORDER BY n.name`,
              ],
            },
            save: "lost",
          },
          {
            op: "query",
            when: "$picked.table[0]",
            args: { sql: ["-- Counted what it was connected to", ...pieces, "SELECT count(*) AS others FROM after"] },
            save: "total",
          },
          {
            op: "query",
            when: [...cut, "!$picked.table[1]"],
            args: {
              sql: [
                `-- Compared it with every other ${one}`,
                `SELECT CASE count(*) WHEN 0 THEN 'No other ${one} would cut off more.'`,
                `       WHEN 1 THEN '1 other ${one} would cut off more.'`,
                `       ELSE count(*) || ' other ${many} would each cut off more.' END AS verdict`,
                `FROM articulation_points(${graph}) WHERE stranded > \${lost.table.length}`,
              ],
            },
            save: "rank",
          },
          {
            op: "graph.open",
            when: cut,
            args: { text: `SELECT ${key} FROM (SELECT id AS ${key} FROM (${names})) WHERE ${key} IN (${picked}, ${lost}) AS nodes(${key}) ON ${graph}`, new: true, title: `Without ${who}` },
            save: "mine",
          },
          { op: "graph.find", when: cut, args: { graph: "$mine.graph", command: `.find WHERE ${key} IN (${lost})` } },
          {
            // What the asker's graph shows of them, and whether `.expand` would add just the rest.
            op: "query",
            when: [...cut, "$picked.row.tab"],
            args: {
              sql: [
                "-- Checked which of them your graph shows",
                "WITH shown AS (SELECT CAST(id AS VARCHAR) AS id FROM explorer.nodes WHERE graph = ${sql:picked.row.tab}),",
                `near AS (SELECT DISTINCT id FROM hop(${graph}, seeds => [\${sql:picked.row.id}], steps => 1, direction => 'both')`,
                `         WHERE id <> \${sql:picked.row.id} AND CAST(id AS VARCHAR) NOT IN (SELECT id FROM shown))`,
                "SELECT (SELECT count(*) FROM shown WHERE id IN (SELECT CAST(id AS VARCHAR) FROM (",
                `          ${names}) WHERE id IN (${lost}))) AS drawn,`,
                `       (SELECT CASE WHEN bool_and(id IN (${lost})) THEN count(*) END FROM near) AS missing`,
              ],
            },
            save: "map",
          },
          { op: "graph.find", when: [...cut, "$map.row.drawn"], args: { graph: "$picked.row.tab", command: `.find WHERE ${key} IN (${lost})` } },
          { op: "finding.post", when: cut, args: { state: "drafting", graph: "$mine.graph", steps: ["$lost.entry"] }, save: "draft" },
          {
            op: "finding.set",
            when: [...cut, "!$picked.table[1]"],
            args: {
              id: "$draft.id",
              state: "new",
              claim: `Without ${who}, ${some} would be cut off from the rest`,
              figure: { value: some, label: `cut off without ${who}`, nodes: "$picked.table[*].id" },
              body: `That is out of \${n:total.row.others} it is connected to, directly or not. \${rank.row.verdict}`,
              steps: ["$lost.entry", "$total.entry", "$rank.entry"],
            },
          },
          {
            op: "finding.set",
            when: [...cut, "$picked.table[1]"],
            args: {
              id: "$draft.id",
              state: "new",
              claim: `Without ${who}, ${some} would be cut off from the rest`,
              figure: { value: some, label: "cut off without them", nodes: "$picked.table[*].id" },
              body: "That is out of ${n:total.row.others} they are connected to, directly or not.",
              steps: ["$lost.entry", "$total.entry"],
            },
          },
          {
            op: "finding.post",
            when: ["$picked.table[0]", "!$lost.table[0]"],
            args: {
              claim: `Without ${who}, nothing would be cut off`,
              body: `The \${n:total.row.others|${noun}} connected to it would still reach each other another way.`,
              steps: ["$lost.entry", "$total.entry"],
            },
          },
          {
            op: "proposal.post",
            when: [...cut, "!$picked.table[1]", "$map.row.missing"],
            args: { summary: `Show the \${n:map.row.missing|${noun}} next to ${who} that your graph leaves out`, command: ".expand ${picked.row.id}", graph: "$picked.row.tab" },
          },
        ],
      },
    ],
  };
}
