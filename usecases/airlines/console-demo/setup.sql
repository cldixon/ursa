-- The database the demo opens (prepare.py runs this in it).
CREATE VIEW airports AS SELECT * FROM 'airports.parquet';
CREATE VIEW routes AS SELECT * FROM 'routes.parquet';
CREATE PROPERTY GRAPH flights
  VERTEX TABLES (airports KEY (code))
  EDGE TABLES (routes SOURCE KEY (src) REFERENCES airports (code)
                      DESTINATION KEY (dst) REFERENCES airports (code));
-- The airports in the main network: the largest connected component. The rest
-- are islands of their own already (a seaplane base and its bays).
CREATE VIEW network AS
  WITH c AS (SELECT id, connected_components AS component FROM connected_components(flights))
  SELECT a.* FROM airports a JOIN c ON c.id = a.code
  WHERE c.component = (SELECT component FROM c GROUP BY component ORDER BY count(*) DESC LIMIT 1);
-- What the demo draws: the backbone, the fewest routes that keep the network in
-- one piece and carry the most passengers (a maximum spanning tree), so that the
-- hubs stand out where all of `flights` is a ball of lines. Every question is
-- still asked of `flights`, with all its routes. A route that is an airport's
-- only way in is always in the backbone, so `.expand DEN` on a drawing without
-- such airports adds the towns that hang on Denver. The sample has no
-- passengers: a route weighs its airlines there.
CREATE VIEW backbone_routes AS
  SELECT t.src, t.dst, t.weight
  FROM spanning_tree(flights, weight => coalesce(passengers, airlines), objective => 'max') t
  WHERE t.src IN (SELECT code FROM network);
CREATE PROPERTY GRAPH backbone
  VERTEX TABLES (network KEY (code))
  EDGE TABLES (backbone_routes SOURCE KEY (src) REFERENCES network (code)
                               DESTINATION KEY (dst) REFERENCES network (code));
