-- Question: what communities does Louvain find, and how good is the division?
-- Communities of one node (isolated nodes among them) are not counted. Modularity
-- is put together from community_stats, so that Louvain runs once and not twice.
WITH c AS (
  SELECT size, internal_weight AS inside, 2 * internal_weight + cut_weight AS ends
  FROM community_stats(g, communities => (SELECT id, louvain FROM louvain(g, seed => 1)))
), total AS (SELECT CAST(count(*) AS DOUBLE) AS m FROM edges)
SELECT count(*) FILTER (WHERE size > 1) AS communities, max(size) AS largest,
       sum(inside / m - (ends / (2 * m)) * (ends / (2 * m))) AS modularity
FROM c CROSS JOIN total;
