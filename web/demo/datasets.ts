// The Console's example datasets, for the menu around it (console/demos.js, at
// console.ursagraph.dev and in `ursa serve`: scripts/examples.ts makes
// console/examples.js of them). The Console is the same for each: a dataset has
// a name, a line about it for the menu, and how to set itself up.
//
// The rest is for the hosted full Console (demo.ts, at /console/full/): what
// to draw first, which examples its menu offers, and the few words the
// scripted agent (agent.ts) needs to name its nodes.
//
// `{data}` in a setup is the address of its files, which scripts/examples.ts
// copies from the repository (FILES there).
import AIRLINES from "../../usecases/airlines/console-demo/setup.sql" with { type: "text" };

export type Dataset = {
  id: string;
  title: string;
  /** What is in it, in a line. */
  note: string;
  setup: string;
  /** The statement the page opens on, in the editor as if typed. */
  open: string;
  examples: { title: string; sql: string }[];
  graph: string;
  /** The vertex table's key, and a query of every node's `id` and `name`. */
  key: string;
  names: string;
  /** One node, or `one/many` when an s does not make the plural. */
  noun: string;
  /** The example question for the agent: the node to select, and what the menu calls it. */
  ask: { key: string | number; name: string };
};

const plain = (id: string, table: string, node: string, vertices: string) => `CREATE VIEW ${table} AS SELECT * FROM '{data}/${id}_edges.csv';
CREATE VIEW ${vertices} AS SELECT src AS ${node} FROM ${table} UNION SELECT dst FROM ${table};
CREATE PROPERTY GRAPH ${id}
  VERTEX TABLES (${vertices} KEY (${node}))
  EDGE TABLES (${table} SOURCE KEY (src) REFERENCES ${vertices} (${node})
                   DESTINATION KEY (dst) REFERENCES ${vertices} (${node}));`;

export const DATASETS: Dataset[] = [
  {
    id: "karate",
    title: "Karate club",
    note: "34 members and their 78 friendships, from the study of a club that split in two",
    setup: `CREATE VIEW members AS SELECT * FROM '{data}/karate_nodes.csv';
CREATE VIEW friendships AS SELECT * FROM '{data}/karate_edges.csv';
CREATE PROPERTY GRAPH karate
  VERTEX TABLES (members KEY (id))
  EDGE TABLES (friendships SOURCE KEY (src) REFERENCES members (id)
                           DESTINATION KEY (dst) REFERENCES members (id));`,
    open: `-- The whole club, sized by PageRank and coloured by the side each member took.
.graph karate SIZE BY pagerank COLOR BY club`,
    examples: [
      {
        title: "Who are the leaders?",
        sql: `SELECT id, club, round(pagerank, 3) AS pagerank
FROM members JOIN pagerank(karate, direction => 'both') USING (id)
ORDER BY pagerank DESC LIMIT 10;`,
      },
      {
        title: "Do the friendships predict the split?",
        sql: `SELECT louvain AS faction, club, count(*) AS members
FROM members JOIN louvain(karate, resolution => 0.5, seed => 1) USING (id)
GROUP BY faction, club ORDER BY faction, club;`,
      },
      {
        title: "Friendships across the split",
        sql: `FROM GRAPH_TABLE (karate
  MATCH (a)-[e]-(b)
  WHERE a.club = 'Officer' AND b.club = 'Mr. Hi'
  COLUMNS (a.id AS officer, b.id AS member))
ORDER BY officer, member;`,
      },
    ],
    graph: "karate",
    key: "id",
    names: "SELECT id, 'member ' || id AS name FROM members",
    noun: "member",
    ask: { key: 0, name: "member 0" },
  },
  {
    id: "lesmis",
    title: "Les Misérables",
    note: "77 characters, linked by the scenes they share",
    setup: plain("lesmis", "scenes", "name", "characters"),
    open: `-- Every character, sized by PageRank and coloured by community.
.graph lesmis SIZE BY pagerank COLOR BY louvain WEIGHT BY weight`,
    examples: [
      {
        title: "Which communities are there?",
        sql: `SELECT community, count(*) AS characters,
       first_value(id ORDER BY pagerank DESC) AS most_central
FROM algorithms(lesmis,
                pagerank(weight => weight, direction => 'both'),
                community => louvain(weight => weight, seed => 1))
GROUP BY community ORDER BY characters DESC;`,
      },
      {
        title: "Who shares five or more scenes with Valjean?",
        sql: `FROM GRAPH_TABLE (lesmis
  MATCH (a WHERE a.name = 'Valjean')-[e WHERE e.weight >= 5]-(b)
  COLUMNS (b.name AS character, e.weight AS scenes))
ORDER BY scenes DESC;`,
      },
    ],
    graph: "lesmis",
    key: "name",
    names: "SELECT name AS id, name FROM characters",
    noun: "character",
    ask: { key: "Valjean", name: "Valjean" },
  },
  {
    id: "florentine",
    title: "Florentine families",
    note: "15 families of Renaissance Florence and the marriages between them",
    setup: plain("florentine", "marriages", "family", "families"),
    open: `-- Every family, sized by how often it lies between two others.
.graph florentine SIZE BY betweenness`,
    examples: [
      {
        title: "Who holds the network together?",
        sql: `SELECT id AS family, round(betweenness, 3) AS betweenness
FROM betweenness(florentine, direction => 'both')
ORDER BY betweenness DESC LIMIT 5;`,
      },
      {
        title: "Every shortest route from Strozzi to Medici",
        sql: `FROM GRAPH_TABLE (florentine
  MATCH p = ALL SHORTEST (a WHERE a.family = 'Strozzi')-[e]-*(b WHERE b.family = 'Medici')
  COLUMNS (path_length(p) AS steps, vertices(p) AS route));`,
      },
    ],
    graph: "florentine",
    key: "family",
    names: "SELECT family AS id, family AS name FROM families",
    noun: "family/families",
    ask: { key: "Medici", name: "the Medici" },
  },
  {
    id: "airlines",
    title: "US air traffic",
    note: "720 airports and 14,235 routes: a year of US government figures",
    setup: AIRLINES.replace(/^--.*\n/, "").replace(/'(\w+\.parquet)'/g, "'{data}/$1'"),
    open: `-- The backbone: the fewest routes that hold the network together and carry the most passengers.
.graph SELECT id, degree FROM degree(backbone, direction => 'both')
  WHERE id IN (SELECT id FROM core_number(flights) WHERE core_number >= 2)
  AS nodes(id) ON backbone SIZE BY degree WEIGHT BY weight;`,
    examples: [
      {
        title: "The busiest airports",
        sql: `SELECT code, city, passengers FROM airports ORDER BY passengers DESC NULLS LAST LIMIT 10;`,
      },
      {
        title: "Month by month, passengers or freight",
        sql: `-- @title US air traffic by month
-- @param month slider = '2026-01' FROM (SELECT DISTINCT month FROM routes_monthly ORDER BY month)
-- @param measure toggle passengers|freight
.graph SELECT src, dst, $measure FROM routes_monthly WHERE month = $month AND $measure > 0
         QUALIFY row_number() OVER (PARTITION BY src ORDER BY $measure DESC, dst) <= 3
  NODES (SELECT code AS id, name, $measure, season_$measure AS season FROM airports_monthly WHERE month = $month)
  SIZE BY $measure WEIGHT BY $measure COLOR BY season LABEL BY name
  POSITIONS (SELECT code AS id, x, y FROM places);`,
      },
      {
        title: "Fewest flights from Bangor to Honolulu",
        sql: `FROM GRAPH_TABLE (flights
  MATCH p = ANY SHORTEST (a WHERE a.code = 'BGR')-[e]->*(b WHERE b.code = 'HNL')
  COLUMNS (path_length(p) AS flights, vertices(p) AS route));`,
      },
    ],
    graph: "flights",
    key: "code",
    names: "SELECT code AS id, code || ' (' || city || ')' AS name FROM network",
    noun: "airport",
    ask: { key: "DEN", name: "Denver's airport" },
  },
  {
    id: "ownership",
    title: "Company ownership",
    note: "840 companies in 14 groups and who owns them, from the public GLEIF register",
    setup: `CREATE TABLE companies AS
  SELECT id AS row_id, substr(key, 5) AS lei, country,
         coalesce(name, country || ' …' || right(key, 4)) AS name
  FROM '{data}/nodes.parquet';
CREATE TABLE parents AS
  SELECT c.lei AS src, p.lei AS dst
  FROM '{data}/edges.parquet' l
  JOIN companies c ON c.row_id = l.src JOIN companies p ON p.row_id = l.dst
  WHERE l.relation = 'direct';
CREATE PROPERTY GRAPH ownership
  VERTEX TABLES (companies KEY (lei))
  EDGE TABLES (parents SOURCE KEY (src) REFERENCES companies (lei)
                       DESTINATION KEY (dst) REFERENCES companies (lei));`,
    open: `-- Each company points to the one that owns it.
.graph ownership SIZE BY degree COLOR BY country`,
    examples: [
      {
        title: "Who owns the most companies, at any depth?",
        sql: `SELECT c.name, c.country, count(*) AS owned
FROM hop(ownership, seeds => (SELECT DISTINCT dst FROM parents), steps => 1000, direction => 'in') h
JOIN companies c ON c.lei = h.seed
WHERE h.id <> h.seed
GROUP BY ALL ORDER BY owned DESC LIMIT 10;`,
      },
      {
        title: "Who is above a fund in Mauritius?",
        sql: `SELECT h.distance AS steps_up, c.name, c.country
FROM hop(ownership, seeds => ['549300DRD7CCI4IJTS90'], steps => 1000, direction => 'out') h
JOIN companies c ON c.lei = h.id
ORDER BY steps_up;`,
      },
    ],
    graph: "ownership",
    key: "lei",
    names: "SELECT lei AS id, name FROM companies",
    noun: "company/companies",
    ask: { key: "549300CMZRKFV0TJGO90", name: "one holding company" },
  },
  {
    id: "crates",
    title: "Rust packages",
    note: "The 3,000 most used packages on crates.io and what each depends on",
    setup: `CREATE VIEW crates AS SELECT * FROM '{data}/nodes.parquet';
CREATE VIEW depends_on AS SELECT * FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH deps
  VERTEX TABLES (crates KEY (id))
  EDGE TABLES (depends_on SOURCE KEY (src) REFERENCES crates (id)
                          DESTINATION KEY (dst) REFERENCES crates (id));`,
    open: `-- The 60 packages PageRank puts first, and the dependencies between them.
.graph SELECT id, pagerank FROM pagerank(deps) ORDER BY pagerank DESC LIMIT 60
  AS nodes(id) ON deps SIZE BY pagerank;`,
    examples: [
      {
        title: "What do most packages depend on?",
        sql: `SELECT c.name, count(DISTINCT d.src) AS dependents, c.downloads
FROM depends_on d JOIN crates c ON c.id = d.dst
GROUP BY ALL ORDER BY dependents DESC LIMIT 10;`,
      },
      {
        title: "What does tokio pull in, step by step?",
        sql: `SELECT h.distance AS steps, count(*) AS packages, string_agg(c.name, ', ' ORDER BY c.name) AS names
FROM hop(deps, seeds => (SELECT id FROM crates WHERE name = 'tokio'), steps => 10) h
JOIN crates c ON c.id = h.id
GROUP BY steps ORDER BY steps;`,
      },
    ],
    graph: "deps",
    key: "id",
    names: "SELECT id, name FROM crates",
    noun: "package",
    ask: { key: 322326, name: "serde" },
  },
];

/** The dataset a page's address asks for (`?dataset=`); the first without one it knows. */
export const datasetOf = (search: string): Dataset => DATASETS.find((d) => d.id === new URLSearchParams(search).get("dataset")) ?? DATASETS[0];

/** `d`'s setup, its files read from `base`, an address. */
export const setupAt = (d: Dataset, base: string) => d.setup.replaceAll("{data}", base);
