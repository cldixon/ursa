-- Question: which countries are the crossroads of international air travel?
-- The country graph from setup.sql (routes between airports in different
-- countries, grouped by country pair in SQL): its PageRank, weighted by how
-- many airport routes each country pair stands for, and its betweenness.
SELECT c.id AS country, d.degree AS partner_links,
       p.pagerank, round(b.betweenness, 1) AS betweenness
FROM countries c
JOIN pagerank(country_flights, weight => routes, tol => 1e-12, max_iter => 1000) p ON p.id = c.id
JOIN betweenness(country_flights) b ON b.id = c.id
JOIN degree(country_flights, direction => 'out') d ON d.id = c.id
ORDER BY p.pagerank DESC, country
LIMIT 10;
