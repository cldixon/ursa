-- Which departments does email show as one group, and which are split or absorbed?
-- The twelve largest departments, against Leiden's groups at resolution 3 (finer than the default).
WITH l AS (
  SELECT p.id, p.department, c.leiden AS grp
  FROM leiden(office, resolution => 3.0, seed => 1) c JOIN people p ON p.id = c.id
  JOIN degree(office, direction => 'both') d ON d.id = c.id WHERE d.degree > 0
), n AS (SELECT department, grp, count(*) AS n FROM l GROUP BY 1, 2),
size AS (SELECT grp, count(*) AS n FROM l GROUP BY grp),
best AS (
  SELECT n.department, n.n, s.n AS group_size,
         row_number() OVER (PARTITION BY n.department ORDER BY n.n DESC, s.n, n.grp) AS place,
         sum(n.n) OVER (PARTITION BY n.department) AS members, count(*) OVER (PARTITION BY n.department) AS groups
  FROM n JOIN size s ON s.grp = n.grp
)
SELECT department, members, groups AS spread_over_groups, n AS in_main_group,
       round(CAST(n AS DOUBLE) / members, 2) AS share_in_main_group, group_size AS main_group_size,
       round(CAST(n AS DOUBLE) / group_size, 2) AS share_of_main_group
FROM best WHERE place = 1
ORDER BY members DESC, department
LIMIT 12;
