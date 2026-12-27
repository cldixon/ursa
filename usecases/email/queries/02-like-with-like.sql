-- Do people write to their own department, and by how much more than the numbers of links alone would give?
-- "expected" is the share if every link kept its two ends' totals and ignored departments.
WITH m AS (SELECT * FROM mixing_matrix(office, attribute => department)),
     o AS (SELECT source_value AS d, sum(share) AS s FROM m GROUP BY source_value),
     i AS (SELECT target_value AS d, sum(share) AS s FROM m GROUP BY target_value)
SELECT (SELECT sum(edges) FROM m WHERE source_value = target_value) AS links_inside,
       (SELECT sum(edges) FROM m) AS links,
       round((SELECT sum(share) FROM m WHERE source_value = target_value), 4) AS share_inside,
       round((SELECT sum(o.s * i.s) FROM o JOIN i ON o.d = i.d), 4) AS expected,
       round(a.assortativity, 4) AS assortativity
FROM assortativity(office, attribute => department, kind => 'categorical') a;
