-- Question: what is the trip with the fewest flights from Ushuaia, the southernmost
-- airport with scheduled flights, to Longyearbyen in Svalbard, the northernmost?
SELECT p.step + 1 AS flight, s.code AS from_code, s.city AS from_city,
       t.code AS to_code, t.city AS to_city
FROM shortest_path(flights,
                   source => (SELECT id FROM airports WHERE code = 'USH'),
                   target => (SELECT id FROM airports WHERE code = 'LYR')) p
JOIN airports s ON s.id = p.src
JOIN airports t ON t.id = p.dst
ORDER BY p.step;
