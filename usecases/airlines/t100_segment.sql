-- One month of BTS T-100 Domestic Segment ("Data Bank 28DS") as Parquet with
-- named columns. publish.py runs it once per month with {src} (a db28seg*.asc
-- file), {year}, {month} and {out} filled in.
--
-- The .asc file is pipe-delimited with no header: 28 fields per row and a
-- trailing '|'. One row is one carrier, month, airport pair, service class and
-- aircraft type. Year and month are left out of the file: they are the
-- year=/month= directories it is written to.
--
-- The fields, in order: year, month, origin airport code, origin city market
-- ID (shared by airports in one city: JFK, LGA and EWR are all 31703), origin
-- World Area Code (US states and territories are below 100), origin city,
-- the same four for the destination, carrier code, carrier entity, carrier
-- group, distance (miles), service class (F scheduled passenger, G scheduled
-- cargo, L non-scheduled civilian, P non-scheduled military and other),
-- aircraft group, aircraft type, aircraft configuration, departures
-- performed, departures scheduled, payload (lbs), seats, passengers, freight
-- (lbs), mail (lbs), ramp-to-ramp minutes, air minutes, carrier World Area
-- Code (below 100 for US carriers).
COPY (
  SELECT
    column_3  AS origin,
    column_4  AS origin_city_market_id,
    column_5  AS origin_wac,
    column_6  AS origin_city_name,
    column_7  AS dest,
    column_8  AS dest_city_market_id,
    column_9  AS dest_wac,
    column_10 AS dest_city_name,
    column_11 AS carrier,
    column_12 AS carrier_entity,
    column_13 AS carrier_group,
    column_14 AS distance,
    column_15 AS service_class,
    column_16 AS aircraft_group,
    lpad(CAST(column_17 AS VARCHAR), 3, '0') AS aircraft_type,
    column_18 AS aircraft_config,
    column_19 AS departures_performed,
    column_20 AS departures_scheduled,
    column_21 AS payload,
    column_22 AS seats,
    column_23 AS passengers,
    column_24 AS freight,
    column_25 AS mail,
    column_26 AS ramp_to_ramp,
    column_27 AS air_time,
    column_28 AS carrier_wac
  FROM read_csv('{src}', header => false, delim => '|')
  WHERE column_1 = {year} AND column_2 = {month}
  -- Every column, so the same rows make the same file (publish.py compares checksums).
  ORDER BY origin, dest, carrier, carrier_entity, service_class, aircraft_type, aircraft_config,
           departures_performed, departures_scheduled, seats, passengers, payload, freight, mail,
           distance, ramp_to_ramp, air_time
) TO '{out}';
