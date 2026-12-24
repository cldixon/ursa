-- Question: where the two disagree, who does each put at the top?
SELECT e.key AS entity, w.key AS by_walking, r.key AS by_gleif_record, t.levels
FROM walked_tops t
JOIN recorded_tops g ON g.id = t.id
JOIN entities e ON e.id = t.id
JOIN entities w ON w.id = t.root
JOIN entities r ON r.id = g.root
WHERE t.id NOT IN (
  SELECT a.id FROM walked_tops a JOIN recorded_tops b ON b.id = a.id AND b.root = a.root)
ORDER BY t.levels DESC, e.key, w.key, r.key
LIMIT 20;
