-- Do the groups that email alone shows match the departments?
-- Only members with a link. "agreement" is the adjusted Rand index with the departments: 1 the same, 0 chance.
-- "in their group's main department": how many belong to the commonest department of their group.
WITH linked AS (SELECT id FROM degree(office, direction => 'both') WHERE degree > 0),
labels AS (
  SELECT 'Leiden' AS how, id, CAST(leiden AS BIGINT) AS grp FROM leiden(office, seed => 1) JOIN linked USING (id)
  UNION ALL SELECT 'Louvain', id, CAST(louvain AS BIGINT) FROM louvain(office, seed => 1) JOIN linked USING (id)
  UNION ALL SELECT 'Leiden, resolution 3', id, CAST(leiden AS BIGINT)
    FROM leiden(office, resolution => 3.0, seed => 1) JOIN linked USING (id)
  UNION ALL SELECT 'the departments', p.id, p.department FROM people p JOIN linked l ON l.id = p.id
), both AS (
  SELECT l.how, l.grp, p.department, count(*) AS n FROM labels l JOIN people p ON p.id = l.id GROUP BY 1, 2, 3
), g AS (SELECT how, grp, sum(n) AS n, max(n) AS main FROM both GROUP BY 1, 2),
d AS (SELECT how, department, sum(n) AS n FROM both GROUP BY 1, 2),
pairs AS (
  SELECT how, (SELECT sum(n * (n - 1) / 2.0) FROM both b WHERE b.how = g.how) AS same_both,
         sum(n * (n - 1) / 2.0) AS same_group,
         (SELECT sum(n * (n - 1) / 2.0) FROM d WHERE d.how = g.how) AS same_dept,
         sum(n) * (sum(n) - 1) / 2.0 AS every, count(*) AS groups, sum(main) AS main, sum(n) AS members
  FROM g GROUP BY how
), q AS (
  SELECT 'Leiden' AS how, m.* FROM modularity(office, communities => (SELECT id, grp FROM labels WHERE how = 'Leiden')) m
  UNION ALL SELECT 'Louvain', m.* FROM modularity(office, communities => (SELECT id, grp FROM labels WHERE how = 'Louvain')) m
  UNION ALL SELECT 'Leiden, resolution 3', m.*
    FROM modularity(office, communities => (SELECT id, grp FROM labels WHERE how = 'Leiden, resolution 3')) m
  UNION ALL SELECT 'the departments', m.*
    FROM modularity(office, communities => (SELECT id, grp FROM labels WHERE how = 'the departments')) m
)
SELECT p.how, p.groups, round(q.modularity, 4) AS modularity, round(q.coverage, 4) AS links_inside,
       round((same_both - same_group * same_dept / every)
             / ((same_group + same_dept) / 2 - same_group * same_dept / every), 4) AS agreement,
       round(CAST(p.main AS DOUBLE) / p.members, 4) AS in_their_groups_main_department
FROM pairs p JOIN q ON q.how = p.how
ORDER BY p.how;
