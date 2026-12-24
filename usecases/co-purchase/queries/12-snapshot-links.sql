-- Question: do two snapshots share their ids, and if so, which links lasted?
-- Read by_chance first. It is how many links two unrelated numberings of the
-- same sizes would share by accident. If links_kept is near it, an id does
-- not mean the same product in both files, and the other columns mean nothing.
WITH dates AS (
  SELECT snapshot, count(*) AS links, max(greatest(src, dst)) + 1 AS ids
  FROM snapshot_links GROUP BY snapshot
), next AS (
  SELECT snapshot, links, ids, lead(snapshot) OVER (ORDER BY snapshot) AS later,
         lead(links) OVER (ORDER BY snapshot) AS links_after,
         lead(ids) OVER (ORDER BY snapshot) AS ids_after
  FROM dates
), pair AS (
  SELECT snapshot AS earlier, later, links AS links_before, links_after,
         CAST(links AS DOUBLE) * links_after / power(CAST(greatest(ids, ids_after) AS DOUBLE), 2) AS by_chance
  FROM next WHERE later IS NOT NULL
), kept AS (
  SELECT p.earlier, count(*) AS links_kept
  FROM pair p JOIN snapshot_links x ON x.snapshot = p.earlier
  JOIN snapshot_links y ON y.snapshot = p.later AND y.src = x.src AND y.dst = x.dst
  GROUP BY p.earlier
)
SELECT p.earlier, p.later, round(p.by_chance, 1) AS by_chance, coalesce(k.links_kept, 0) AS links_kept,
       p.links_before - coalesce(k.links_kept, 0) AS links_dropped,
       p.links_after - coalesce(k.links_kept, 0) AS links_new,
       round(CAST(coalesce(k.links_kept, 0) AS DOUBLE) / p.links_before, 4) AS share_kept
FROM pair p LEFT JOIN kept k ON k.earlier = p.earlier
ORDER BY p.earlier;
