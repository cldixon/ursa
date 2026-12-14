-- Question: from the mountain airports near Denver, how many airports can you
-- reach in one or two flights, with Denver open and with it closed?
WITH origins AS (
  SELECT id, code, city FROM airports WHERE code IN ('ASE', 'COS', 'GJT', 'JAC', 'BZN', 'SLC')
), open_reach AS (
  SELECT seed, count(*) FILTER (WHERE distance = 1) AS one_flight,
         count(*) AS within_two
  FROM hop(flights, seeds => (SELECT id FROM origins), steps => 2)
  GROUP BY seed
), closed_reach AS (
  SELECT seed, count(*) FILTER (WHERE distance = 1) AS one_flight,
         count(*) AS within_two
  FROM hop(flights_without_den, seeds => (SELECT id FROM origins), steps => 2)
  GROUP BY seed
)
SELECT o.code, o.city,
       op.one_flight AS one_flight_open, cl.one_flight AS one_flight_closed,
       op.within_two AS two_flights_open, cl.within_two AS two_flights_closed
FROM origins o
JOIN open_reach op ON op.seed = o.id
LEFT JOIN closed_reach cl ON cl.seed = o.id
ORDER BY o.code;
