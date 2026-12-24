-- Companies and people are nodes. An edge runs from what is owned to who owns
-- it, so walking out-edges goes up to the owners and in-edges down to what they
-- hold. {data} is the size's data directory.
CREATE VIEW entities AS FROM '{data}/nodes.parquet';
CREATE VIEW links AS FROM '{data}/edges.parquet';

-- What GLEIF alone shows: each entity and its direct parent.
CREATE VIEW direct_parents AS SELECT * FROM links WHERE relation = 'direct';
CREATE VIEW lei_entities AS SELECT * FROM entities WHERE key LIKE 'lei:%';
CREATE PROPERTY GRAPH gleif
  VERTEX TABLES (lei_entities KEY (id))
  EDGE TABLES (direct_parents SOURCE KEY (src) REFERENCES lei_entities (id)
                              DESTINATION KEY (dst) REFERENCES lei_entities (id));

-- Every source together: GLEIF's direct parents and head offices of branches,
-- the UK register of people with significant control, and OpenSanctions'
-- ownership records. Fund management is not ownership, and GLEIF's ultimate
-- parents would be shortcuts past the companies in between: both are left out.
CREATE VIEW holdings AS SELECT * FROM links WHERE relation IN ('direct', 'branch', 'psc', 'owner');
CREATE PROPERTY GRAPH control
  VERTEX TABLES (entities KEY (id))
  EDGE TABLES (holdings SOURCE KEY (src) REFERENCES entities (id)
                        DESTINATION KEY (dst) REFERENCES entities (id));

-- GLEIF's own answer to "who is at the top", to check the walk against.
CREATE VIEW recorded_tops AS SELECT src AS id, dst AS root FROM links WHERE relation = 'ultimate';

-- The walk: from every entity with no parent, down to all it holds. An entity
-- inside or under a cycle has no row, as no walk from it ends. DISTINCT matters:
-- hop() returns its rows once per seed given, so a parent listed twice would
-- count everything under it twice.
CREATE VIEW walked_tops AS
SELECT id, seed AS root, distance AS levels
FROM hop(gleif, steps => 1000, direction => 'in', seeds => (
  SELECT DISTINCT dst FROM direct_parents
  WHERE dst NOT IN (SELECT src FROM direct_parents)));

-- Entities whose walked top is not the one GLEIF records.
CREATE VIEW disagreements AS
SELECT t.id, t.root AS walked, g.root AS recorded
FROM walked_tops t JOIN recorded_tops g ON g.id = t.id
WHERE t.id NOT IN (
  SELECT a.id FROM walked_tops a JOIN recorded_tops b ON b.id = a.id AND b.root = a.root);

-- Why, read from GLEIF's own records. The first reason that fits is the one given.
CREATE VIEW disagreement_reasons AS
WITH above AS (
  SELECT seed AS id, id AS owner
  FROM hop(gleif, steps => 1000, direction => 'out', seeds => (SELECT DISTINCT id FROM disagreements)))
SELECT d.id, d.walked, d.recorded, CASE
    WHEN a.id IS NOT NULL THEN '1 the record names a company part-way up the walk'
    WHEN s.root = d.recorded THEN '2 the walked top records the same ultimate parent, but no direct one'
    WHEN s.root IS NOT NULL THEN '3 the walked top records another ultimate parent'
    WHEN r.root = d.walked THEN '4 the recorded top is elsewhere under the walked top'
    WHEN r.root IS NOT NULL THEN '5 the recorded top has a parent of its own'
    ELSE '6 the walked top records no parent, and the recorded one is in a separate group' END AS reason
FROM disagreements d
LEFT JOIN above a ON a.id = d.id AND a.owner = d.recorded
LEFT JOIN recorded_tops s ON s.id = d.walked
LEFT JOIN walked_tops r ON r.id = d.recorded;
