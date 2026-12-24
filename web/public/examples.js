// The Examples menu. Each example shows one thing Ursa does, on one of the
// sample graphs. Picking one starts a fresh session, sets up its dataset
// quietly (the views and the property graph, with one line that says what is
// there), then runs the example's own commands at the prompt, as if typed. The
// files are Parquet in the bucket, read by name (see /data/manifest.json).
//
// The `--` lines say what each step is about. They are part of the commands,
// so they are shown at the prompt (and the shell takes a line that is only a
// comment as a no-op): keep the explanations there, not in comments here.
//
// Keep every query here in step with what the engine returns: the e2e test
// runs each example and fails on any error. Nothing here draws a graph or
// mentions .graph: the graph view is the console's (ursa serve) to offer, and
// Ursa Shell is the CLI in a page.
//
// The first example is the tour (`.tour`, or ?example=tour): one story on the
// karate club for a first visit, in four steps that each say what they show.
// It has no dataset to set up: it makes its own views and graph, as steps.
//
// The use cases (../usecases/ in the repository) come after them. They are not
// written here: the build makes usecases.js from their directories
// (web/scripts/usecases.ts), beside this file in dist/.
import { USECASES } from "./usecases.js";

/**
 * The sample graphs: what an example's dataset sets up before its commands
 * run. `loaded` is the line shown in place of the setup. A dataset's name
 * also names an example (`example`), so ?dataset=karate and .dataset karate,
 * which loaded a dataset before there were examples, still work.
 */
export const DATASETS = [
  {
    id: "karate",
    title: "Karate club",
    example: "pagerank",
    loaded: "Zachary's karate club is loaded: 34 members (the view members), the friendships between them (ties), and the property graph karate.",
    setup: [
      `CREATE VIEW members AS SELECT * FROM 'karate_nodes.parquet';`,
      `CREATE VIEW ties AS SELECT * FROM 'karate_edges.parquet';`,
      `CREATE PROPERTY GRAPH karate
  VERTEX TABLES (members KEY (id))
  EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id)
                    DESTINATION KEY (dst) REFERENCES members (id));`,
    ],
  },
  {
    id: "lesmis",
    title: "Les Misérables",
    example: "communities",
    loaded: "Les Misérables is loaded: its characters, linked by the scenes they share and weighted by how many (the view scenes), and the property graph lesmis.",
    setup: [
      `CREATE VIEW scenes AS SELECT * FROM 'lesmis_edges.parquet';`,
      `CREATE PROPERTY GRAPH lesmis EDGE TABLES (scenes SOURCE KEY (src) DESTINATION KEY (dst));`,
    ],
  },
  {
    id: "florentine",
    title: "Florentine families",
    example: "betweenness",
    loaded: "The Florentine families are loaded: the marriages between the leading families of Renaissance Florence (the view marriages), and the property graph florentine.",
    setup: [
      `CREATE VIEW marriages AS SELECT * FROM 'florentine_edges.parquet';`,
      `CREATE PROPERTY GRAPH florentine EDGE TABLES (marriages SOURCE KEY (src) DESTINATION KEY (dst));`,
    ],
  },
  {
    id: "rmat",
    title: "R-MAT graph, 1M edges",
    example: "million-edges",
    loaded: "A synthetic R-MAT graph is loaded: a million edges in Parquet, read in your browser (the view rmat_edges), and the property graph rmat.",
    setup: [
      `CREATE VIEW rmat_edges AS SELECT * FROM 'rmat_1m_edges.parquet';`,
      `CREATE PROPERTY GRAPH rmat EDGE TABLES (rmat_edges SOURCE KEY (src) DESTINATION KEY (dst));`,
    ],
  },
];

// On a phone every table it prints fits the screen (46 columns), and its SQL
// and comments are broken to fit as they are typed.
const TOUR = {
  id: "tour",
  title: "Take the four-step tour",
  note: "Karate club · PageRank, communities, paths",
  // A comment line is a sentence or two: the page breaks it to fit the screen.
  commands: [
    `-- Welcome to Ursa, graph analytics in SQL. This tour takes four steps, and each says what it shows.
-- Step 1, the data: Zachary's karate club, 34 members and the friendships between them.
CREATE VIEW members AS SELECT * FROM 'karate_nodes.parquet';`,
    `-- The club split in two, behind Mr. Hi (member 0) and the Officer (member 33): club says whose side each member took.
CREATE VIEW ties AS SELECT * FROM 'karate_edges.parquet';`,
    `-- A property graph over the two tables: members are its nodes, and ties, the friendships, its edges.
CREATE PROPERTY GRAPH karate
  VERTEX TABLES (members KEY (id))
  EDGE TABLES (ties
    SOURCE KEY (src) REFERENCES members (id)
    DESTINATION KEY (dst) REFERENCES members (id));`,
    `-- Step 2, who matters: graph algorithms are table functions, so you join them to tables on id.
-- PageRank scores each member by how well connected they are, and the two leaders come out on top.
SELECT id, club, round(pagerank, 3) AS pagerank
FROM members JOIN pagerank(karate, direction => 'both') USING (id)
ORDER BY pagerank DESC
LIMIT 5;`,
    `-- Step 3, the two factions: Louvain finds close-knit groups from the friendships alone.
-- Set against the side each member really took, it gets 33 of the 34 right.
SELECT louvain AS faction, club, count(*) AS members
FROM members JOIN louvain(karate, resolution => 0.5, seed => 1) USING (id)
GROUP BY faction, club
ORDER BY faction, club;`,
    `-- Step 4, paths: GRAPH_TABLE matches patterns of nodes and edges, in SQL/PGQ from the SQL standard.
-- ALL SHORTEST finds every shortest chain of friendships from Mr. Hi to the Officer.
FROM GRAPH_TABLE (karate
  MATCH p = ALL SHORTEST (a WHERE a.id = 0)-[e]-*(b WHERE b.id = 33)
  COLUMNS (path_length(p) AS steps, vertices(p) AS path))
ORDER BY path;
-- Two steps, through four friends of both: member 8 is the one Louvain placed with the Officer.
-- That's the tour. Type your own SQL (.help lists the commands), or pick another from Examples.`,
  ],
};

/**
 * The built-in examples, in the menu's order: the tour, then by group. `dataset` is set
 * up first (DATASETS); `note` is the menu's second line: the dataset, and
 * what the example shows on it.
 */
const BUILT_IN = [
  TOUR,
  {
    id: "pagerank",
    group: "Graph algorithms",
    title: "PageRank on a karate club",
    note: "Karate club · 34 members, 78 friendships",
    dataset: "karate",
    commands: [
      `-- Graph algorithms are table functions: join them to the members' attributes on id.
-- PageRank scores each member by how well connected they are; the club's two leaders top it.
SELECT id, club, round(pagerank, 4) AS pagerank
FROM members JOIN pagerank(karate, direction => 'both') USING (id)
ORDER BY pagerank DESC
LIMIT 10;`,
    ],
  },
  {
    id: "algorithms",
    group: "Graph algorithms",
    title: "Several graph algorithms at once",
    note: "Karate club · PageRank and Louvain in one pass",
    dataset: "karate",
    commands: [
      `-- algorithms() runs several graph algorithms over one graph, a column each.
-- PageRank scores each member's influence; Louvain finds communities.
SELECT id, club, round(pagerank, 4) AS pagerank, community
FROM members
JOIN algorithms(karate, pagerank(direction => 'both'), community => louvain(seed => 1)) USING (id)
ORDER BY pagerank DESC
LIMIT 10;`,
    ],
  },
  {
    id: "communities",
    group: "Graph algorithms",
    title: "Communities on a weighted graph",
    note: "Les Misérables · characters by shared scenes",
    dataset: "lesmis",
    commands: [
      `-- Louvain communities, weighted by the scenes characters share: each with its size and its most central character.
SELECT community, count(*) AS characters,
       first_value(id ORDER BY pagerank DESC) AS most_central
FROM algorithms(lesmis,
                pagerank(weight => weight, direction => 'both'),
                community => louvain(weight => weight, seed => 1))
GROUP BY community
ORDER BY characters DESC;`,
    ],
  },
  {
    id: "betweenness",
    group: "Graph algorithms",
    title: "Who holds the network together",
    note: "Florentine families · betweenness centrality",
    dataset: "florentine",
    commands: [
      `-- Betweenness: how often a family lies on the shortest paths between the others.
-- The Medici, who came to rule Florence, top it.
SELECT id AS family, round(betweenness, 3) AS betweenness
FROM betweenness(florentine, direction => 'both')
ORDER BY betweenness DESC
LIMIT 5;`,
    ],
  },
  {
    id: "patterns",
    group: "Patterns and paths",
    title: "Pattern matching with SQL/PGQ",
    note: "Karate club · friendships across the split",
    dataset: "karate",
    commands: [
      `-- SQL/PGQ, from the SQL standard: GRAPH_TABLE matches a pattern of nodes and edges.
-- Here, the friendships across the club's split: an Officer member tied to one of Mr. Hi's.
FROM GRAPH_TABLE (karate
  MATCH (a)-[e]-(b)
  WHERE a.club = 'Officer' AND b.club = 'Mr. Hi'
  COLUMNS (a.id AS officer, b.id AS member))
ORDER BY officer, member;`,
    ],
  },
  {
    id: "edge-conditions",
    group: "Patterns and paths",
    title: "A pattern with a condition on its edges",
    note: "Les Misérables · who shares 5+ scenes with Valjean",
    dataset: "lesmis",
    commands: [
      `-- A pattern with a condition on its edge: who shares five or more scenes with Valjean.
FROM GRAPH_TABLE (lesmis
  MATCH (a WHERE a.id = 'Valjean')-[e WHERE e.weight >= 5]-(b)
  COLUMNS (b.id AS character, e.weight AS scenes))
ORDER BY scenes DESC;`,
    ],
  },
  {
    id: "shortest-paths",
    group: "Patterns and paths",
    title: "Shortest paths",
    note: "Florentine families · every route from Strozzi to Medici",
    dataset: "florentine",
    commands: [
      `-- A path is a pattern with a quantified edge: -[e]-* is any number of hops.
-- ALL SHORTEST finds every shortest chain of marriages from the Strozzi to the Medici.
FROM GRAPH_TABLE (florentine
  MATCH p = ALL SHORTEST (a WHERE a.id = 'Strozzi')-[e]-*(b WHERE b.id = 'Medici')
  COLUMNS (path_length(p) AS steps, vertices(p) AS route));`,
    ],
  },
  {
    id: "million-edges",
    group: "At scale",
    title: "PageRank on a million edges, from Parquet",
    note: "R-MAT graph, 1M edges · read by range, timed",
    dataset: "rmat",
    commands: [
      `-- The engine reads the Parquet file over HTTP, by range, in your browser.
-- .timer on shows how long each statement takes.
.timer on`,
      `-- The graph's size: its nodes, edges, density and average degree.
FROM describe(rmat);`,
      `-- PageRank over all million edges.
SELECT id, round(pagerank, 6) AS pagerank FROM pagerank(rmat) ORDER BY pagerank DESC LIMIT 10;`,
    ],
  },
  {
    id: "bfs",
    group: "At scale",
    title: "Breadth-first search, a million edges",
    note: "R-MAT graph, 1M edges · nodes by distance from 0",
    dataset: "rmat",
    commands: [
      `-- A breadth-first search from vertex 0: how many vertices lie how many steps away.
SELECT steps, count(*) AS nodes
FROM GRAPH_TABLE (rmat
  MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]->*(b)
  COLUMNS (path_length(p) AS steps))
GROUP BY steps
ORDER BY steps;`,
    ],
  },
];

/** A use case as an example: its first query is what picking it runs. */
const fromUseCase = (usecase) => ({
  id: usecase.id,
  group: "Use cases",
  title: usecase.title,
  note: usecase.note,
  commands: [usecase.queries[0].sql],
  usecase,
});

/** The menu, and what `.example` lists: the examples above, then the use cases. */
export const EXAMPLES = [...BUILT_IN, ...USECASES.filter((u) => u.menu).map(fromUseCase)];

const normal = (name) => String(name ?? "").trim().toLowerCase();

/**
 * The example a name picks: an example's id, a use case's (one the menu does
 * not list too), or a dataset's (its first example).
 */
export function findExample(name) {
  const id = normal(name);
  const usecase = USECASES.find((u) => u.id === id);
  return BUILT_IN.find((e) => e.id === id) ?? (usecase ? fromUseCase(usecase) : findDataset(id));
}

/**
 * What ?dataset= and .dataset pick, the older names: a dataset's first
 * example before a use case of the same name (karate).
 */
export function findDataset(name) {
  const id = normal(name);
  const first = DATASETS.find((d) => d.id === id)?.example;
  return first ? BUILT_IN.find((e) => e.id === first) : BUILT_IN.find((e) => e.id === id);
}
