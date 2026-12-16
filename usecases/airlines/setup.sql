-- Airports are nodes, nonstop routes are directed edges (one per airport pair
-- and direction, however many airlines fly it). {data} is the size's data
-- directory: sample/ is all of OpenFlights.
CREATE VIEW routes AS FROM '{data}/edges.parquet';
-- nodes.parquet also has the airports with freight routes only (none in the
-- sample); the passenger network leaves them out.
CREATE VIEW all_airports AS FROM '{data}/nodes.parquet';
CREATE VIEW airports AS
  SELECT * FROM all_airports
  WHERE id IN (SELECT src FROM routes) OR id IN (SELECT dst FROM routes);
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

-- The freight network (T-100 only; empty in the sample): an edge per airport
-- pair with freight flown, weighted by pounds, over every airport that has a
-- passenger or a freight route.
CREATE VIEW freight_routes AS FROM '{data}/freight.parquet';
CREATE VIEW freight_airports AS
  SELECT * FROM all_airports
  WHERE id IN (SELECT src FROM freight_routes) OR id IN (SELECT dst FROM freight_routes);
CREATE PROPERTY GRAPH freight
  VERTEX TABLES (freight_airports)
  EDGE TABLES (freight_routes SOURCE KEY (src) REFERENCES freight_airports (id)
                              DESTINATION KEY (dst) REFERENCES freight_airports (id));

-- The passenger network month by month (T-100 only; empty in the sample):
-- one edge per airport pair and month. A query takes one month's graph by
-- weighting the other months' edges 0 and leaving out the airports with no
-- route that month (exclude =>), in a LATERAL call per month: the same
-- PageRank as a graph built from that month's rows alone.
CREATE VIEW monthly_routes AS FROM '{data}/monthly.parquet';
CREATE PROPERTY GRAPH monthly
  VERTEX TABLES (airports)
  EDGE TABLES (monthly_routes SOURCE KEY (src) REFERENCES airports (id)
                              DESTINATION KEY (dst) REFERENCES airports (id));

-- The Essential Air Service communities: DOT's subsidised routes to small
-- towns, from its November 2026 status reports (eas.csv; see the README).
CREATE VIEW eas AS FROM read_csv('{data}/eas.csv', header => true);
