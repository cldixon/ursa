-- Do large accounts follow back?
-- Accounts by their number of followers. `gets_back` is the share of the
-- follows they make that are returned, `gives_back` the share of their
-- followers that they follow.
WITH a AS (
  SELECT o.id, CAST(o.degree AS BIGINT) AS makes, CAST(i.degree AS BIGINT) AS has,
         coalesce(m.mutual, 0) AS mutual
  FROM degree(bsky, direction => 'out') o
  JOIN degree(bsky, direction => 'in') i ON i.id = o.id
  LEFT JOIN (SELECT a, count(*) AS mutual FROM GRAPH_TABLE (bsky
               MATCH (a)-[]->(b)-[]->(a) COLUMNS (a.id AS a)) GROUP BY a) m ON m.a = o.id)
SELECT CASE WHEN has = 0 THEN '0' WHEN has < 10 THEN '1 to 9' WHEN has < 100 THEN '10 to 99'
            WHEN has < 1000 THEN '100 to 999' WHEN has < 10000 THEN '1,000 to 9,999'
            ELSE '10,000 and more' END AS followers,
       count(*) AS accounts, sum(makes) AS follows_made, sum(has) AS follows_received,
       round(1.0 * sum(mutual) / nullif(sum(makes), 0), 4) AS gets_back,
       round(1.0 * sum(mutual) / nullif(sum(has), 0), 4) AS gives_back
FROM a GROUP BY 1 ORDER BY min(has);
