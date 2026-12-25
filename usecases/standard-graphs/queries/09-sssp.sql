-- Question: from each fixed root, how far is everything by total weight?
SELECT r.n AS root, count(*) AS reached, max(d.distance) AS farthest,
       sum(d.distance) / count(*) AS mean_distance
FROM roots r, LATERAL distances(g, source => r.id, weight => weight) d
GROUP BY r.n
ORDER BY root;
