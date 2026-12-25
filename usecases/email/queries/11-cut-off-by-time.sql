-- Who looks connected on the map of links, and could hardly get news out in practice?
-- The ten lowest shares of the people they lead to by links that they could reach in time.
WITH linked AS (
  SELECT s.id, count(*) AS by_links
  FROM senders s, LATERAL distances(post, source => s.id) r WHERE r.distance > 0 GROUP BY s.id
), timed AS (
  SELECT s.id, count(*) AS in_time
  FROM senders s, LATERAL temporal_reach(post, seeds => s.id, time => second) r WHERE r.hops > 0 GROUP BY s.id
), sent AS (
  SELECT src AS id, count(*) AS emails, round(min(second) / 86400.0, 1) AS first_day,
         round(max(second) / 86400.0, 1) AS last_day FROM emails GROUP BY src
)
SELECT l.id, l.by_links, t.in_time, round(CAST(t.in_time AS DOUBLE) / l.by_links, 4) AS share,
       s.emails, s.first_day, s.last_day
FROM linked l JOIN timed t ON t.id = l.id JOIN sent s ON s.id = l.id
ORDER BY share, l.id
LIMIT 10;
