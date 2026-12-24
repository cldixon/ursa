-- Question: do sites link to sites under their own top-level domain?
-- For the ten top-level domains with the most links out: the share of their
-- links that stay inside, beside the share of all links that go there, which
-- is what to expect if the top-level domain made no difference.
WITH mix AS (
  SELECT * FROM mixing_matrix(web, attribute => tld)
), outgoing AS (
  SELECT source_value AS tld, sum(edges) AS links_out,
         sum(edges) FILTER (WHERE source_value = target_value) AS inside
  FROM mix GROUP BY source_value
), incoming AS (
  SELECT target_value AS tld, sum(share) AS expected FROM mix GROUP BY target_value
)
SELECT o.tld, o.links_out,
       round(CAST(coalesce(o.inside, 0) AS DOUBLE) / o.links_out, 4) AS stays_inside,
       round(coalesce(i.expected, 0), 4) AS expected
FROM outgoing o LEFT JOIN incoming i USING (tld)
ORDER BY o.links_out DESC, o.tld
LIMIT 10;
