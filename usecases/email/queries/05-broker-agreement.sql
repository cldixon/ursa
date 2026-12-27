-- Do the broker measures agree: how alike are their orders, and how many of the top 50 are shared with betweenness?
WITH a AS (
  SELECT * FROM algorithms(office, "constraint"(), effective_size(),
                           links => degree(direction => 'both'), betweenness())
  WHERE "constraint" IS NOT NULL
), long AS (
  SELECT id, 'constraint' AS measure, -"constraint" AS score FROM a
  UNION ALL SELECT id, 'effective size', effective_size FROM a
  UNION ALL SELECT id, 'links', CAST(links AS DOUBLE) FROM a
  UNION ALL SELECT id, 'betweenness', betweenness FROM a
), ranked AS (
  -- tied scores share their mean rank, as Spearman's coefficient needs
  SELECT id, measure,
         rank() OVER (PARTITION BY measure ORDER BY score DESC)
           + (count(*) OVER (PARTITION BY measure, score) - 1) / 2.0 AS r,
         row_number() OVER (PARTITION BY measure ORDER BY score DESC, id) AS place
  FROM long
)
SELECT x.measure, round(corr(x.r, b.r), 3) AS rank_correlation,
       sum(CASE WHEN x.place <= 50 AND b.place <= 50 THEN 1 ELSE 0 END) AS shared_top_50
FROM ranked x JOIN ranked b ON b.id = x.id AND b.measure = 'betweenness'
WHERE x.measure <> 'betweenness'
GROUP BY x.measure
ORDER BY rank_correlation DESC, x.measure;
