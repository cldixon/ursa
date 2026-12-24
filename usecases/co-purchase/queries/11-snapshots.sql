-- Question: how did the network's shape change between the 2003 snapshots?
-- Each measure is one call with one run per date (partition), and compares
-- shapes only: nothing here needs an id to mean the same product twice.
WITH size AS (
  SELECT snapshot, count(*) AS links, max(n) AS most_links_out FROM (
    SELECT snapshot, count(*) OVER (PARTITION BY snapshot, src) AS n FROM snapshot_links)
  GROUP BY snapshot
), comp AS (
  SELECT snapshot, sum(n) AS products, max(n) AS largest FROM (
    SELECT snapshot, connected_components, count(*) AS n
    FROM connected_components(snapshots, partition => snapshot)
    GROUP BY snapshot, connected_components)
  GROUP BY snapshot
), comm AS (
  SELECT snapshot, count(*) AS communities FROM (
    SELECT snapshot, leiden FROM leiden(snapshots, seed => 1, objective => 'cpm',
                                        resolution => 0.01, partition => snapshot)
    GROUP BY snapshot, leiden HAVING count(*) > 1)
  GROUP BY snapshot
)
SELECT s.snapshot, c.products, s.links, s.most_links_out,
       round(CAST(s.links AS DOUBLE) / c.products, 3) AS links_per_product,
       round(r.reciprocity, 4) AS two_way, round(t.transitivity, 4) AS closed,
       round(CAST(c.largest AS DOUBLE) / c.products, 4) AS in_largest_piece, m.communities
FROM size s JOIN comp c ON c.snapshot = s.snapshot JOIN comm m ON m.snapshot = s.snapshot
JOIN reciprocity(snapshots, partition => snapshot) r ON r.snapshot = s.snapshot
JOIN transitivity(snapshots, partition => snapshot) t ON t.snapshot = s.snapshot
ORDER BY s.snapshot;
