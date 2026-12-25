// The stories of the hosted Console (console.ursagraph.dev): what `?story=`
// opens. All three are on one database, a year of US air traffic
// (usecases/airlines/console-demo; its README tells them at length, and
// tests/demo.test.ts holds this SQL to it).

/** What the airport story draws: the airports with two ways in, on the backbone. */
export const MAP = `SELECT * FROM degree(backbone, direction => 'both')
WHERE id IN (SELECT id FROM core_number(flights) WHERE core_number >= 2);`;

/** What the other two draw: a month's traffic on the map, with a control for each parameter. */
export const MONTHS = `-- @title US air traffic
-- @param month slider = '2026-01' FROM (SELECT DISTINCT month FROM routes_monthly ORDER BY month)
-- @param measure toggle passengers|freight
.graph SELECT src, dst, $measure FROM routes_monthly WHERE month = $month AND $measure > 0
         QUALIFY row_number() OVER (PARTITION BY src ORDER BY $measure DESC, dst) <= 3
  NODES (SELECT code AS id, name, $measure, season_$measure AS season FROM airports_monthly WHERE month = $month)
  SIZE BY $measure WEIGHT BY $measure COLOR BY season LABEL BY name
  POSITIONS (SELECT code AS id, x, y FROM places);`;

export type Story = { id: string; title: string; question: string; sql: string; agent: boolean; say: string };

export const STORIES: Story[] = [
  { id: "airport", title: "An airport closes", question: "What if this airport closed?", sql: MAP, agent: true, say: "" },
  {
    id: "seasons",
    title: "A year in a slider",
    question: "Where does everyone fly, and when?",
    sql: MONTHS,
    agent: false,
    say: "Drag the month to July: Florida shrinks, and Alaska turns blue, for high season.",
  },
  {
    id: "freight",
    title: "Passengers or freight",
    question: "Which airports does freight fly through?",
    sql: MONTHS,
    agent: false,
    say: "Click freight: Memphis and Louisville, two small dots, become the biggest.",
  },
];

/** The story a page's address asks for; the first without one it knows. */
export const storyOf = (search: string): Story => STORIES.find((s) => s.id === new URLSearchParams(search).get("story")) ?? STORIES[0];

/** `setup.sql` as this page runs it: each file read from `base`, an address, under a line that says what it is. */
export const setupAt = (sql: string, base: string) =>
  sql.replace(/^--.*\n/, "-- A year of US air traffic: views on Parquet files, and two property graphs over them.\n").replace(/'(\w+\.parquet)'/g, (_, file) => `'${base}/${file}'`);
