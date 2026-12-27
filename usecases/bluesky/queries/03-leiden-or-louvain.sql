-- Do the two usual ways of finding communities agree on how divided the network is?
-- Modularity by hand, as modularity() takes no partition: the share of follows
-- inside communities, less the share expected by chance.
WITH labels AS (
  SELECT cut, id, degree, leiden, louvain
  FROM algorithms(by_cut, degree(direction => 'both'), leiden(seed => 1), louvain(seed => 1),
                  partition => cut)),
inside AS (
  SELECT f.cut, CAST(count(*) AS DOUBLE) AS m,
         sum(CASE WHEN a.leiden = b.leiden THEN 1 ELSE 0 END) AS leiden,
         sum(CASE WHEN a.louvain = b.louvain THEN 1 ELSE 0 END) AS louvain
  FROM follows_by_cut f
  JOIN labels a ON a.cut = f.cut AND a.id = f.src
  JOIN labels b ON b.cut = f.cut AND b.id = f.dst
  GROUP BY f.cut),
sizes AS (
  SELECT 'leiden' AS method, cut, leiden AS label, count(*) AS accounts,
         CAST(sum(degree) AS DOUBLE) AS ties FROM labels GROUP BY cut, leiden
  UNION ALL
  SELECT 'louvain', cut, louvain, count(*), CAST(sum(degree) AS DOUBLE)
  FROM labels GROUP BY cut, louvain)
SELECT s.cut, s.method,
       round(max(CASE s.method WHEN 'leiden' THEN i.leiden ELSE i.louvain END / i.m)
             - sum(s.ties / (2 * i.m) * s.ties / (2 * i.m)), 4) AS modularity,
       round(max(CASE s.method WHEN 'leiden' THEN i.leiden ELSE i.louvain END / i.m), 4) AS follows_inside,
       count(*) AS communities, max(s.accounts) AS largest
FROM sizes s JOIN inside i ON i.cut = s.cut
GROUP BY s.cut, s.method
ORDER BY s.cut, s.method;
