-- Question: which ADs belong together because they name the same models?
-- Two ADs are joined when they share a model (shares_model, in setup.sql).
-- group_id is the connected piece, named by its first AD; within it, Leiden
-- finds the families that share the most.
WITH labelled AS (
  SELECT l.id, l.leiden, min(l.id) OVER (PARTITION BY c.connected_components) AS group_id
  FROM leiden(related, weight => weight, seed => 1) l
  JOIN connected_components(related) c ON c.id = l.id
), sized AS (
  SELECT l.group_id, l.leiden, min(l.id) AS first_ad, count(*) AS ads, count(f.id) AS in_force
  FROM labelled l LEFT JOIN in_force f ON f.id = l.id
  GROUP BY l.group_id, l.leiden
), models AS (
  SELECT l.leiden, count(DISTINCT t.dst) AS models, min(t.dst) AS first_model, max(t.dst) AS last_model
  FROM labelled l JOIN applies_to t ON t.src = l.id GROUP BY l.leiden
)
SELECT s.group_id, s.first_ad, s.ads, s.in_force, m.models, m.first_model, m.last_model
FROM sized s JOIN models m ON m.leiden = s.leiden
ORDER BY s.ads DESC, s.first_ad
LIMIT 25;
