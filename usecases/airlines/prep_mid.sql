-- The mid size, from BTS T-100 Domestic Segment (all carriers), in SQL.
-- prep.py runs it with {t100} (a list of monthly Parquet files: the ones
-- fetch.py downloaded, or their https://data.ursagraph.dev URLs with
-- --from-r2), {airports} (OpenFlights airports.dat, a path or URL) and {out}.
-- A T-100 row is one carrier, month, airport pair, service class and aircraft
-- type, so the edges are an aggregation over the months: passengers and seats
-- summed per airport pair. Scheduled passenger service only (class 'F').
-- freight.parquet is the freight network: pounds of freight per airport pair,
-- over every service class (scheduled cargo 'G' and charters carry most of it).

CREATE VIEW seg_all AS SELECT * FROM read_parquet({t100}) WHERE origin <> dest;
CREATE VIEW seg AS SELECT * FROM seg_all WHERE service_class = 'F' AND passengers > 0;
CREATE VIEW cargo AS SELECT * FROM seg_all WHERE freight > 0;

-- nodes.parquet has every airport with a passenger or a freight route; the
-- airports with freight only (cargo ramps like Rockford's) have no passenger
-- edge, and setup.sql leaves them out of the passenger graph.
-- T-100 names airports by code and has no coordinates: OpenFlights gives the
-- id, name, country and coordinates of the US airports it has. The rest (small
-- Alaskan strips and seaplane bases, mostly) get an id from 100,000,000 up, in
-- code order, and NULL coordinates.
CREATE VIEW openflights AS
  SELECT CAST(column_1 AS BIGINT) AS id, CAST(column_5 AS VARCHAR) AS iata,
         CAST(column_2 AS VARCHAR) AS name, CAST(column_4 AS VARCHAR) AS country,
         CAST(column_7 AS DOUBLE) AS lat, CAST(column_8 AS DOUBLE) AS lon
  FROM read_csv('{airports}', header => false);

CREATE VIEW ends AS
  SELECT code, min(city) AS city FROM (
    SELECT origin AS code, origin_city_name AS city FROM seg
    UNION ALL SELECT dest, dest_city_name FROM seg
    UNION ALL SELECT origin, origin_city_name FROM cargo
    UNION ALL SELECT dest, dest_city_name FROM cargo)
  GROUP BY code;

CREATE VIEW codes AS
  SELECT e.code, e.city, o.id AS of_id, o.name, o.country, o.lat, o.lon
  FROM ends e
  -- US airports only: small FAA codes like 06A can be another country's IATA code.
  LEFT JOIN (SELECT iata, min(id) AS id FROM openflights
             WHERE country IN ('United States', 'Puerto Rico', 'Virgin Islands', 'Guam',
                               'Northern Mariana Islands', 'American Samoa')
             GROUP BY iata) m ON m.iata = e.code
  LEFT JOIN openflights o ON o.id = m.id;

CREATE VIEW ids AS
  SELECT code, coalesce(of_id, 100000000 + row_number() OVER (
           PARTITION BY of_id IS NULL ORDER BY code)) AS id
  FROM codes;

COPY (SELECT CAST(i.id AS BIGINT) AS id, CAST(c.code AS VARCHAR) AS code,
             CAST(coalesce(c.name, c.city) AS VARCHAR) AS name,
             CAST(c.city AS VARCHAR) AS city,
             CAST(coalesce(c.country, 'United States') AS VARCHAR) AS country,
             c.lat, c.lon
      FROM codes c JOIN ids i USING (code) ORDER BY 1)
  TO '{out}/nodes.parquet';

-- distance is in miles.
COPY (SELECT CAST(s.id AS BIGINT) AS src, CAST(d.id AS BIGINT) AS dst,
             CAST(count(DISTINCT carrier) AS INT) AS airlines,
             CAST(string_agg(DISTINCT carrier, ' ' ORDER BY carrier) AS VARCHAR) AS carriers,
             -- T-100 reports the operating carrier: every airline operates.
             CAST(count(DISTINCT carrier) AS INT) AS operators,
             CAST(string_agg(DISTINCT carrier, ' ' ORDER BY carrier) AS VARCHAR) AS operated_by,
             round(max(distance) * 1.609344, 1) AS distance_km,
             CAST(sum(passengers) AS BIGINT) AS passengers,
             CAST(sum(seats) AS BIGINT) AS seats
      FROM seg JOIN ids s ON s.code = seg.origin JOIN ids d ON d.code = seg.dest
      GROUP BY 1, 2 ORDER BY 1, 2)
  TO '{out}/edges.parquet';

-- The freight network, in pounds: all of it, and the part carried in the
-- holds of scheduled passenger flights (class 'F').
COPY (SELECT CAST(s.id AS BIGINT) AS src, CAST(d.id AS BIGINT) AS dst,
             CAST(sum(freight) AS BIGINT) AS freight,
             CAST(sum(CASE WHEN service_class = 'F' THEN freight ELSE 0 END) AS BIGINT) AS belly_freight
      FROM cargo JOIN ids s ON s.code = cargo.origin JOIN ids d ON d.code = cargo.dest
      GROUP BY 1, 2 ORDER BY 1, 2)
  TO '{out}/freight.parquet';
