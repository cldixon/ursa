-- From the raw OpenFlights files to two answers, in Ursa SQL: the ten airports
-- with the highest PageRank (each route weighted by how many airlines fly it),
-- and the airports that lose every connection when Denver closes.
-- Run it in the directory holding airports.dat and routes.dat:
--   ursa -f ursa.sql
-- handoff: none. The files are tables, and a view over them is the graph.

-- routes.dat: one row per airline per route; no header; \N for NULL.
CREATE VIEW airports AS
  SELECT column04 AS code, column01 AS name
  FROM read_csv('airports.dat', header => false)
  WHERE column04 <> '\N';

-- The aggregation: one edge per airport pair, weighted by its airlines.
CREATE VIEW routes AS
  SELECT column2 AS src, column4 AS dst, count(DISTINCT column0) AS airlines
  FROM read_csv('routes.dat', header => false)
  WHERE column7 = 0 AND column2 <> column4
    AND column2 IN (SELECT code FROM airports)
    AND column4 IN (SELECT code FROM airports)
  GROUP BY column2, column4;

CREATE PROPERTY GRAPH flights
  EDGE TABLES (routes SOURCE KEY (src) DESTINATION KEY (dst));

SELECT id AS code, pagerank
FROM pagerank(flights, weight => airlines, tol => 1e-12, max_iter => 1000)
ORDER BY pagerank DESC, code LIMIT 10;

-- Close Denver: exclude => leaves it and its routes out of the graph.
WITH before AS (SELECT * FROM connected_components(flights)),
     after AS (SELECT * FROM connected_components(flights, exclude => 'DEN')),
     main_before AS (SELECT connected_components AS c FROM before
                     GROUP BY 1 ORDER BY count(*) DESC LIMIT 1),
     main_after AS (SELECT connected_components AS c FROM after
                    GROUP BY 1 ORDER BY count(*) DESC LIMIT 1)
SELECT id AS code FROM before
WHERE connected_components = (SELECT c FROM main_before) AND id <> 'DEN'
  AND id NOT IN (SELECT id FROM after
                 WHERE connected_components = (SELECT c FROM main_after))
ORDER BY code;
