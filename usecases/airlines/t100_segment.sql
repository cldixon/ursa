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
    column02  AS origin,
    column03  AS origin_city_market_id,
    column04  AS origin_wac,
    column05  AS origin_city_name,
    column06  AS dest,
    column07  AS dest_city_market_id,
    column08  AS dest_wac,
    column09 AS dest_city_name,
    column10 AS carrier,
    column11 AS carrier_entity,
    column12 AS carrier_group,
    column13 AS distance,
    column14 AS service_class,
    column15 AS aircraft_group,
    lpad(CAST(column16 AS VARCHAR), 3, '0') AS aircraft_type,
    column17 AS aircraft_config,
    column18 AS departures_performed,
    column19 AS departures_scheduled,
    column20 AS payload,
    column21 AS seats,
    column22 AS passengers,
    column23 AS freight,
    column24 AS mail,
    column25 AS ramp_to_ramp,
    column26 AS air_time,
    column27 AS carrier_wac
  FROM read_csv('{src}', header => false, delim => '|')
  WHERE column00 = {year} AND column01 = {month}
  -- Every column, so the same rows make the same file (publish.py compares checksums).
  ORDER BY origin, dest, carrier, carrier_entity, service_class, aircraft_type, aircraft_config,
           departures_performed, departures_scheduled, seats, passengers, payload, freight, mail,
           distance, ramp_to_ramp, air_time
) TO '{out}';
