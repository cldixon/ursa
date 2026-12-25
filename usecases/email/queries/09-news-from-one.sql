-- If the best-connected person had news to tell, how long until everyone could have heard it?
-- News can only be passed on after it arrives. "By links" ignores time: anyone a chain of links leads to.
-- Told once each share of all the emails had been sent; best connected is most people written to.
WITH who AS (
  SELECT src AS id FROM (SELECT DISTINCT src, dst FROM emails)
  GROUP BY src ORDER BY count(*) DESC, src LIMIT 1
), heard AS (
  SELECT 0.0 AS told, * FROM temporal_reach(post, seeds => (SELECT id FROM who), time => sent, start => 0.0)
  UNION ALL SELECT 0.25, * FROM temporal_reach(post, seeds => (SELECT id FROM who), time => sent, start => 0.25)
  UNION ALL SELECT 0.5, * FROM temporal_reach(post, seeds => (SELECT id FROM who), time => sent, start => 0.5)
  UNION ALL SELECT 0.75, * FROM temporal_reach(post, seeds => (SELECT id FROM who), time => sent, start => 0.75)
  UNION ALL SELECT 0.95, * FROM temporal_reach(post, seeds => (SELECT id FROM who), time => sent, start => 0.95)
), clock AS (SELECT sent, second / 86400.0 AS day FROM emails GROUP BY sent, second),
moments AS (
  SELECT h.told, min(c.day) AS day FROM (SELECT DISTINCT told FROM heard) h
  JOIN clock c ON c.sent >= h.told GROUP BY h.told
), others AS (
  SELECT h.told, h.hops, c.day - m.day AS days,
         row_number() OVER (PARTITION BY h.told ORDER BY h.arrival, h.id) AS place,
         count(*) OVER (PARTITION BY h.told) AS n
  FROM heard h JOIN clock c ON c.sent = h.arrival JOIN moments m ON m.told = h.told
  WHERE h.hops > 0
), static AS (
  SELECT count(*) AS reached, max(hops) AS steps
  FROM distances(post, source => (SELECT id FROM who)) WHERE hops > 0
)
SELECT m.told AS emails_sent_before, round(max(m.day), 1) AS told_on_day, max(s.reached) AS by_links,
       count(o.told) AS in_time,
       round(min(CASE WHEN place >= 0.5 * n THEN o.days END), 1) AS days_to_half,
       round(min(CASE WHEN place >= 0.9 * n THEN o.days END), 1) AS days_to_nine_tenths,
       round(max(o.days), 1) AS days_to_last,
       max(s.steps) AS most_steps_by_links, max(o.hops) AS most_steps_in_time, round(avg(o.hops), 2) AS mean_steps_in_time
FROM moments m CROSS JOIN static s LEFT JOIN others o ON o.told = m.told
GROUP BY m.told
ORDER BY m.told;
