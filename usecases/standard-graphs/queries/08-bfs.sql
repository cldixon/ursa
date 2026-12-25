-- Question: from each fixed root, how many nodes are one step away, two, three and so on?
-- Root 1 is Graphalytics' own where it sets one, else the node with the most edges out.
SELECT r.n AS root, CAST(d.distance AS BIGINT) AS steps, count(*) AS nodes
FROM roots r, LATERAL distances(g, source => r.id) d
GROUP BY r.n, d.distance
ORDER BY root, steps;
