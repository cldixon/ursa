WITH RECURSIVE reach(id, hops) USING KEY (id) AS (
  SELECT ic13_person1, 0 FROM params
  UNION
  SELECT k.dst, r.hops + 1 FROM reach r JOIN knows k ON k.src = r.id
  LEFT JOIN recurring.reach s ON s.id = k.dst WHERE s.id IS NULL)
SELECT coalesce((SELECT hops FROM reach WHERE id = (SELECT ic13_person2 FROM params)), -1) AS hops;
