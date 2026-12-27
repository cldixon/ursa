-- Do people answer each other, and do conversations close into threes, more than chance would give?
-- Chance is 20 copies of the network rewired at random: everyone keeps how many they write to and hear from.
WITH real AS (
  SELECT 'links that are answered' AS measure, reciprocity AS v FROM reciprocity(office)
  UNION ALL SELECT 'triples that close into a triangle', transitivity FROM transitivity(office)
  UNION ALL SELECT 'feed-forward triangles', sum(feed_forward) / 3.0 FROM directed_triangles(office)
  UNION ALL SELECT 'cycles of three', sum(cycles) / 3.0 FROM directed_triangles(office)
), chance AS (
  SELECT 'links that are answered' AS measure, copy, reciprocity AS v FROM reciprocity(rewired, partition => copy)
  UNION ALL SELECT 'triples that close into a triangle', copy, transitivity FROM transitivity(reshuffled, partition => copy)
  UNION ALL SELECT 'feed-forward triangles', copy, sum(feed_forward) / 3.0
    FROM directed_triangles(rewired, partition => copy) GROUP BY copy
  UNION ALL SELECT 'cycles of three', copy, sum(cycles) / 3.0
    FROM directed_triangles(rewired, partition => copy) GROUP BY copy
)
SELECT r.measure, round(max(r.v), 4) AS office, count(*) AS copies, round(avg(c.v), 4) AS chance_mean,
       round(min(c.v), 4) AS chance_min, round(max(c.v), 4) AS chance_max, round(max(r.v) / avg(c.v), 2) AS times_chance
FROM real r JOIN chance c ON c.measure = r.measure
GROUP BY r.measure
ORDER BY r.measure;
