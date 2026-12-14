-- Question: the same trip, Ushuaia to Longyearbyen, by the fewest kilometres flown.
-- The weight is each route's great-circle distance; cost is the running total.
SELECT p.step + 1 AS flight, s.code AS from_code, t.code AS to_code,
       r.distance_km, round(p.cost, 1) AS total_km
FROM shortest_path(flights,
                   source => (SELECT id FROM airports WHERE code = 'USH'),
                   target => (SELECT id FROM airports WHERE code = 'LYR'),
                   weight => distance_km) p
JOIN airports s ON s.id = p.src
JOIN airports t ON t.id = p.dst
JOIN routes r ON r.src = p.src AND r.dst = p.dst
ORDER BY p.step;
