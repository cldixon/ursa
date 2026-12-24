-- Question: how many links does each source bring, and of what kind?
SELECT source, relation, count(*) AS links,
       count(DISTINCT src) AS held, count(DISTINCT dst) AS holders,
       count(share_min) AS with_a_share
FROM links
GROUP BY source, relation
ORDER BY source, relation;
