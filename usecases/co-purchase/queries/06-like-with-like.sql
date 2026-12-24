-- Question: how strongly do products link to their own kind?
-- 1: every link stays inside a department (or shelf); 0: links fall as chance
-- would have them. Beside it, the plain share of links that stay inside.
SELECT 'department' AS kind,
       round((SELECT assortativity FROM assortativity(store, attribute => department, direction => 'both')), 4) AS assortativity,
       round((SELECT sum(share) FROM mixing_matrix(store, attribute => department, direction => 'both')
              WHERE source_value = target_value), 4) AS links_inside
UNION ALL
SELECT 'shelf',
       round((SELECT assortativity FROM assortativity(store, attribute => category, direction => 'both')), 4),
       round((SELECT sum(share) FROM mixing_matrix(store, attribute => category, direction => 'both')
              WHERE source_value = target_value), 4)
ORDER BY kind;
