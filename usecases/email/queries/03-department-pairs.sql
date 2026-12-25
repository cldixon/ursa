-- Which departments write to each other far more than their sizes explain?
-- A link here is two people, whichever of them wrote. Pairs of departments with at least 20, by
-- links over the number expected from each department's totals.
WITH m AS (SELECT * FROM mixing_matrix(office, attribute => department, direction => 'both')),
     t AS (SELECT source_value AS d, sum(share) AS s FROM m GROUP BY source_value),
     size AS (SELECT department AS d, count(*) AS people FROM people GROUP BY department)
SELECT m.source_value AS department, m.target_value AS other, x.people, y.people AS other_people,
       m.edges AS linked_pairs, round(m.share / (a.s * b.s), 2) AS times_expected
FROM m JOIN t a ON a.d = m.source_value JOIN t b ON b.d = m.target_value
       JOIN size x ON x.d = m.source_value JOIN size y ON y.d = m.target_value
WHERE m.source_value < m.target_value AND m.edges >= 20
ORDER BY times_expected DESC, department, other
LIMIT 10;
