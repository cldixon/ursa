-- The mid size, from one year of BTS T-100 Segment (all carriers), in SQL.
-- prep.py runs it with {t100} (a list of the CSV files) and {out} filled in.
-- A T-100 row is one carrier, month, airport pair and aircraft type, so the
-- edges are an aggregation over the year: passengers and seats summed per
-- airport pair. Scheduled passenger service only (CLASS 'F').

CREATE VIEW seg AS SELECT * FROM read_csv({t100})
  WHERE "CLASS" = 'F' AND "PASSENGERS" > 0 AND "ORIGIN_AIRPORT_ID" <> "DEST_AIRPORT_ID";

CREATE VIEW ends AS
  SELECT "ORIGIN_AIRPORT_ID" AS id, "ORIGIN" AS code, "ORIGIN_CITY_NAME" AS city,
         "ORIGIN_COUNTRY_NAME" AS country FROM seg
  UNION ALL
  SELECT "DEST_AIRPORT_ID", "DEST", "DEST_CITY_NAME", "DEST_COUNTRY_NAME" FROM seg;

-- T-100 has no coordinates: lat and lon are NULL.
COPY (SELECT CAST(id AS BIGINT) AS id, CAST(min(code) AS VARCHAR) AS code,
             CAST(min(city) AS VARCHAR) AS name, CAST(min(city) AS VARCHAR) AS city,
             CAST(min(country) AS VARCHAR) AS country,
             CAST(NULL AS DOUBLE) AS lat, CAST(NULL AS DOUBLE) AS lon
      FROM ends GROUP BY id ORDER BY id)
  TO '{out}/nodes.parquet';

-- DISTANCE is in miles.
COPY (SELECT CAST("ORIGIN_AIRPORT_ID" AS BIGINT) AS src,
             CAST("DEST_AIRPORT_ID" AS BIGINT) AS dst,
             CAST(count(DISTINCT "UNIQUE_CARRIER") AS INT) AS airlines,
             CAST(string_agg(DISTINCT "UNIQUE_CARRIER", ' ' ORDER BY "UNIQUE_CARRIER")
                  AS VARCHAR) AS carriers,
             -- T-100 reports the operating carrier: every airline operates.
             CAST(count(DISTINCT "UNIQUE_CARRIER") AS INT) AS operators,
             CAST(string_agg(DISTINCT "UNIQUE_CARRIER", ' ' ORDER BY "UNIQUE_CARRIER")
                  AS VARCHAR) AS operated_by,
             round(max("DISTANCE") * 1.609344, 1) AS distance_km,
             CAST(sum("PASSENGERS") AS BIGINT) AS passengers,
             CAST(sum("SEATS") AS BIGINT) AS seats
      FROM seg GROUP BY 1, 2 ORDER BY 1, 2)
  TO '{out}/edges.parquet';
