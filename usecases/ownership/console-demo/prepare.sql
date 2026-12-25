-- The demo's three tables, as Parquet beside the database (prepare.py runs this
-- in the output directory). {sample} is ../sample/gleif, a real cut of GLEIF.
CREATE VIEW entities AS FROM '{sample}/nodes.parquet';
CREATE VIEW links AS FROM '{sample}/edges.parquet';

-- Every company, by its LEI. The sample keeps names only for companies that hold
-- another, so the rest go by their country and the end of their LEI.
CREATE VIEW named AS
SELECT id AS row_id, substr(key, 5) AS lei, coalesce(name, country || ' …' || right(key, 4)) AS name,
       name IS NOT NULL AS has_name, country, registration
FROM entities;
CREATE VIEW direct AS
SELECT c.lei AS src, p.lei AS dst
FROM links l JOIN named c ON c.row_id = l.src JOIN named p ON p.row_id = l.dst
WHERE l.relation = 'direct';
CREATE PROPERTY GRAPH g
  VERTEX TABLES (named KEY (lei))
  EDGE TABLES (direct SOURCE KEY (src) REFERENCES named (lei)
                      DESTINATION KEY (dst) REFERENCES named (lei));

-- below: how many companies are under each, at any depth.
-- levels: how many steps it is under the company its walk up ends at (0 for that
-- company itself). NULL where no walk ends: the two rings.
CREATE VIEW under AS
SELECT seed AS lei, count(*) AS below
FROM hop(g, seeds => (SELECT DISTINCT dst FROM direct), steps => 1000, direction => 'in')
WHERE id <> seed GROUP BY seed;
CREATE VIEW walked AS
SELECT id AS lei, seed AS head, distance AS levels
FROM hop(g, steps => 1000, direction => 'in', seeds => (
  SELECT DISTINCT dst FROM direct WHERE dst NOT IN (SELECT src FROM direct)));

COPY (
  SELECT n.lei, n.name, n.has_name, n.country, n.registration,
         coalesce(u.below, 0) AS below,
         CASE WHEN d.src IS NULL THEN 0 ELSE w.levels END AS levels,
         CASE WHEN d.src IS NULL THEN n.lei ELSE w.head END AS head
  FROM named n LEFT JOIN direct d ON d.src = n.lei
  LEFT JOIN under u ON u.lei = n.lei LEFT JOIN walked w ON w.lei = n.lei
  ORDER BY n.lei
) TO 'companies.parquet';

-- Both kinds of parent GLEIF records. carries: how many companies are held through
-- the link, the one at its lower end counted. GLEIF has no share of ownership.
COPY (
  SELECT c.lei AS src, p.lei AS dst, l.relation AS parent, 1 + coalesce(u.below, 0) AS carries
  FROM links l JOIN named c ON c.row_id = l.src JOIN named p ON p.row_id = l.dst
  LEFT JOIN under u ON u.lei = c.lei
  WHERE l.relation IN ('direct', 'ultimate')
  ORDER BY src, dst, parent
) TO 'parents.parquet';
