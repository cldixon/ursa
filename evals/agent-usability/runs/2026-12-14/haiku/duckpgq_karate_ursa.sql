-- Written for DuckDB with the DuckPGQ extension. Run from the directory that
-- holds karate_nodes.csv and karate_edges.csv.
-- INSTALL duckpgq FROM community;  (Ursa has no extensions; removed)
-- LOAD duckpgq;  (removed)

CREATE TABLE Member AS SELECT * FROM read_csv('karate_nodes.csv');
CREATE TABLE Tie AS SELECT * FROM read_csv('karate_edges.csv');

CREATE PROPERTY GRAPH club
  VERTEX TABLES (Member)
  EDGE TABLES (
    Tie SOURCE KEY (src) REFERENCES Member (id)
        DESTINATION KEY (dst) REFERENCES Member (id)
  );

-- 1. How many weakly connected components?
SELECT count(DISTINCT componentId) AS components
FROM weakly_connected_component(club, Member, Tie);

-- 2. Member 0's local clustering coefficient.
SELECT id, local_clustering_coefficient
FROM local_clustering_coefficient(club, Member, Tie)
WHERE id = 0;

-- 3. Hops from member 0 to member 33, following edge direction.
FROM GRAPH_TABLE (club
  MATCH p = ANY SHORTEST (a:Member WHERE a.id = 0)-[t:Tie]->*(b:Member WHERE b.id = 33)
  COLUMNS (path_length(p) AS hops)
);
