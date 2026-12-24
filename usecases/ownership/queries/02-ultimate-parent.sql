-- Question: who is at the top of the ownership chain, for the entities furthest
-- from it?
WITH deepest AS (
  SELECT * FROM walked_tops ORDER BY levels DESC, id, root LIMIT 10)
SELECT e.key AS entity, t.key AS ultimate_parent, t.name AS ultimate_parent_name, d.levels
FROM deepest d
JOIN entities e ON e.id = d.id
JOIN entities t ON t.id = d.root
ORDER BY d.levels DESC, e.key, t.key;
