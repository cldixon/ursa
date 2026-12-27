WITH local AS (
  SELECT k.src, k.dst FROM knows k
  JOIN person a ON a.id = k.src JOIN place ca ON ca.id = a.city_id JOIN place na ON na.id = ca.part_of
  JOIN person b ON b.id = k.dst JOIN place cb ON cb.id = b.city_id JOIN place nb ON nb.id = cb.part_of
  WHERE na.name = (SELECT bi11_country FROM params) AND nb.name = na.name AND k.src < k.dst
    AND k.created BETWEEN (SELECT bi11_start FROM params) AND (SELECT bi11_end FROM params))
SELECT count(*) AS triangles FROM local x JOIN local y ON y.src = x.dst JOIN local z ON z.src = x.src AND z.dst = y.dst;
