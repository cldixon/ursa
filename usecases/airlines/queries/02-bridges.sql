-- Question: which airports sit on the most shortest trips between other airports?
-- Betweenness counts, for every pair of airports, the share of fewest-flight
-- trips that change planes here. A high score with few routes marks a bridge:
-- the one way in or out of a region.
SELECT a.code, a.city, a.country,
       d.degree AS routes,
       round(b.betweenness) AS betweenness
FROM betweenness(flights) b
JOIN degree(flights, direction => 'both') d ON d.id = b.id
JOIN airports a ON a.id = b.id
ORDER BY b.betweenness DESC, a.code
LIMIT 10;
