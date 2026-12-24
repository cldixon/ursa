-- Question: how far below its ultimate parent does an entity sit?
SELECT levels, count(*) AS entities, count(DISTINCT root) AS groups
FROM walked_tops
GROUP BY levels
ORDER BY levels;
