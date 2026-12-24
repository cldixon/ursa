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
