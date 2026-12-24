WITH fans AS (SELECT i.person_id AS id FROM has_interest i JOIN tag t ON t.id = i.tag_id WHERE t.name = (SELECT bi_interest FROM params))
SELECT a.src AS person1, b.src AS person2, count(*) AS mutual_friends
FROM knows a JOIN knows b ON b.dst = a.dst AND b.src <> a.src
WHERE a.src IN (SELECT id FROM fans) AND b.src IN (SELECT id FROM fans)
  AND NOT EXISTS (SELECT 1 FROM knows k WHERE k.src = a.src AND k.dst = b.src)
GROUP BY a.src, b.src ORDER BY mutual_friends DESC, person1, person2 LIMIT 20;
