-- Airports are nodes, nonstop routes are directed edges (one per airport pair
-- and direction, however many airlines fly it). {data} is the size's data
-- directory: sample/ is all of OpenFlights.
CREATE VIEW airports AS FROM '{data}/nodes.parquet';
CREATE VIEW routes AS FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH flights
  VERTEX TABLES (airports)
  EDGE TABLES (routes SOURCE KEY (src) REFERENCES airports (id)
                      DESTINATION KEY (dst) REFERENCES airports (id));

-- The same network with Denver closed: the airport and every route to or from it.
CREATE VIEW airports_without_den AS SELECT * FROM airports WHERE code <> 'DEN';
CREATE VIEW routes_without_den AS
  SELECT * FROM routes
  WHERE src IN (SELECT id FROM airports_without_den)
    AND dst IN (SELECT id FROM airports_without_den);
CREATE PROPERTY GRAPH flights_without_den
  VERTEX TABLES (airports_without_den)
  EDGE TABLES (routes_without_den SOURCE KEY (src) REFERENCES airports_without_den (id)
                                  DESTINATION KEY (dst) REFERENCES airports_without_den (id));

-- Countries as nodes: the routes between airports in different countries,
-- aggregated in SQL to one edge per country pair, weighted by the airport
-- routes it stands for.
CREATE VIEW countries AS SELECT DISTINCT country AS id FROM airports;
CREATE VIEW country_routes AS
  SELECT s.country AS src, t.country AS dst, count(*) AS routes
  FROM routes r
  JOIN airports s ON s.id = r.src
  JOIN airports t ON t.id = r.dst
  WHERE s.country <> t.country
  GROUP BY s.country, t.country;
CREATE PROPERTY GRAPH country_flights
  VERTEX TABLES (countries)
  EDGE TABLES (country_routes SOURCE KEY (src) REFERENCES countries (id)
                              DESTINATION KEY (dst) REFERENCES countries (id));
