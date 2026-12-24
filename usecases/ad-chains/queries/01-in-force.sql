-- Question: how many ADs are still in force, and how many of those replaced an earlier one?
-- An AD is in force when nothing supersedes it: no edge enters it. If it
-- supersedes something it is the end of a chain; if not, it stands alone.
-- An AD whose replacement is not in the data is not in force either, but its
-- replacement's text has to be found elsewhere.
WITH replaced AS (
  SELECT s.dst AS id, bool_or(newer.in_data) AS by_known_ad
  FROM supersedes s JOIN ad newer ON newer.id = s.src
  GROUP BY s.dst
), replaces AS (
  SELECT DISTINCT src AS id FROM supersedes
)
SELECT CASE
         WHEN NOT r.by_known_ad THEN 'superseded by an AD the data does not have'
         WHEN r.by_known_ad THEN 'superseded'
         WHEN o.id IS NOT NULL THEN 'in force, the end of a chain'
         ELSE 'in force, never part of a chain' END AS status,
       count(*) AS ads, min(ad.id) AS first_ad, max(ad.id) AS last_ad
FROM ad
LEFT JOIN replaced r ON r.id = ad.id
LEFT JOIN replaces o ON o.id = ad.id
WHERE ad.in_data
GROUP BY status
ORDER BY status;
