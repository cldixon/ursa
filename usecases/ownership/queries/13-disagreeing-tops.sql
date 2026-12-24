-- Question: which pairs of tops account for the most disagreements? By walking on
-- one side, by GLEIF's own record on the other.
SELECT w.key AS by_walking, w.name AS by_walking_name,
       r.key AS by_gleif_record, r.name AS by_gleif_record_name, d.reason, count(*) AS entities
FROM disagreement_reasons d
JOIN entities w ON w.id = d.walked
JOIN entities r ON r.id = d.recorded
GROUP BY w.key, w.name, r.key, r.name, d.reason
ORDER BY entities DESC, by_walking, by_gleif_record, d.reason
LIMIT 20;
