-- From the raw OpenFlights files to two answers, in Ursa SQL: the ten airports
-- with the highest PageRank (each route weighted by how many airlines fly it),
-- and the airports that lose every connection when Denver closes.
-- Run it in the directory holding airports.dat and routes.dat:
--   ursa -f ursa.sql
-- handoff: none. The files are tables, and a view over them is the graph.

-- routes.dat: one row per airline per route; no header; \N for NULL.
CREATE VIEW airports AS
  SELECT column_5 AS code, column_2 AS name
  FROM read_csv('airports.dat', header => false)
  WHERE column_5 <> '\N';

-- The aggregation: one edge per airport pair, weighted by its airlines.
CREATE VIEW routes AS
  SELECT column_3 AS src, column_5 AS dst, count(DISTINCT column_1) AS airlines
  FROM read_csv('routes.dat', header => false)
  WHERE column_8 = 0 AND column_3 <> column_5
    AND column_3 IN (SELECT code FROM airports)
    AND column_5 IN (SELECT code FROM airports)
  GROUP BY column_3, column_5;

CREATE PROPERTY GRAPH flights
  EDGE TABLES (routes SOURCE KEY (src) DESTINATION KEY (dst));

SELECT id AS code, pagerank
FROM pagerank(flights, weight => airlines, tol => 1e-12, max_iter => 1000)
ORDER BY pagerank DESC, code LIMIT 10;

-- Close Denver: the same routes without it, as a second graph.
CREATE VIEW open_routes AS SELECT * FROM routes WHERE 'DEN' NOT IN (src, dst);
CREATE PROPERTY GRAPH open_flights
  EDGE TABLES (open_routes SOURCE KEY (src) DESTINATION KEY (dst));

WITH before AS (SELECT * FROM connected_components(flights)),
     after AS (SELECT * FROM connected_components(open_flights)),
     main_before AS (SELECT connected_components AS c FROM before
                     GROUP BY 1 ORDER BY count(*) DESC LIMIT 1),
     main_after AS (SELECT connected_components AS c FROM after
                    GROUP BY 1 ORDER BY count(*) DESC LIMIT 1)
SELECT id AS code FROM before
WHERE connected_components = (SELECT c FROM main_before) AND id <> 'DEN'
  AND id NOT IN (SELECT id FROM after
                 WHERE connected_components = (SELECT c FROM main_after))
ORDER BY code;
