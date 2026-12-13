-- Airline networks in Ursa Shell: the OpenFlights sample, as the Shell's
-- dataset files airlines_airports.parquet and airlines_routes.parquet.
CREATE VIEW airports AS FROM 'airlines_airports.parquet';
CREATE VIEW routes AS FROM 'airlines_routes.parquet';
CREATE PROPERTY GRAPH flights
  VERTEX TABLES (airports)
  EDGE TABLES (routes SOURCE KEY (src) REFERENCES airports (id)
                      DESTINATION KEY (dst) REFERENCES airports (id));
-- The hubs: most routes in and out, ranked by PageRank.
SELECT a.code, a.city, d.degree AS routes, round(p.pagerank, 5) AS pagerank
FROM degree(flights, direction => 'both') d
JOIN pagerank(flights) p ON p.id = d.id
JOIN airports a ON a.id = d.id
ORDER BY p.pagerank DESC LIMIT 10;
-- The fewest flights from Ushuaia to Svalbard.
SELECT p.step + 1 AS flight, s.code AS "from", t.code AS "to"
FROM shortest_path(flights,
                   source => (SELECT id FROM airports WHERE code = 'USH'),
                   target => (SELECT id FROM airports WHERE code = 'LYR')) p
JOIN airports s ON s.id = p.src JOIN airports t ON t.id = p.dst
ORDER BY p.step;
-- Close Denver: which airports lose every connection?
CREATE VIEW open_airports AS SELECT * FROM airports WHERE code <> 'DEN';
CREATE VIEW open_routes AS SELECT * FROM routes
  WHERE src IN (SELECT id FROM open_airports) AND dst IN (SELECT id FROM open_airports);
CREATE PROPERTY GRAPH flights_without_den
  VERTEX TABLES (open_airports)
  EDGE TABLES (open_routes SOURCE KEY (src) REFERENCES open_airports (id)
                           DESTINATION KEY (dst) REFERENCES open_airports (id));
WITH after AS (SELECT id, connected_components AS c FROM connected_components(flights_without_den)),
     main AS (SELECT c FROM after GROUP BY c ORDER BY count(*) DESC LIMIT 1)
SELECT a.code, a.city FROM after JOIN airports a USING (id)
WHERE after.c <> (SELECT c FROM main) AND a.id IN (
  SELECT id FROM connected_components(flights)
  WHERE connected_components = (SELECT connected_components FROM connected_components(flights)
                                GROUP BY 1 ORDER BY count(*) DESC LIMIT 1))
ORDER BY a.code;
