-- Question: which holders tie separate GLEIF groups together directly?
SELECT o.key AS holder, o.kind, count(DISTINCT g.connected_components) AS gleif_groups,
       min(h.share_min) AS smallest_share_from
FROM holdings h
JOIN connected_components(gleif) g ON g.id = h.src
JOIN entities o ON o.id = h.dst
GROUP BY o.key, o.kind
HAVING count(DISTINCT g.connected_components) > 1
ORDER BY gleif_groups DESC, holder
LIMIT 20;
