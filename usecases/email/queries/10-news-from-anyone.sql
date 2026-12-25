-- From everyone to everyone, how many of the routes the links promise ever worked in time, and how long did they take?
-- News starts on the first day, and each email passes on everything its sender has heard.
-- The last column takes away the wait until the listener first received any email at all: many are not there from the start.
WITH linked AS (
  SELECT s.id AS source, r.id AS target, r.distance AS steps
  FROM senders s, LATERAL distances(post, source => s.id) r WHERE r.distance > 0
), timed AS (
  SELECT s.id AS source, r.id AS target, r.arrival / 86400.0 AS days, r.hops AS steps
  FROM senders s, LATERAL temporal_reach(post, seeds => s.id, time => second, start => 0) r WHERE r.hops > 0
), first AS (SELECT dst AS target, min(second) / 86400.0 AS day FROM emails GROUP BY dst)
SELECT count(*) AS pairs_by_links, count(t.source) AS pairs_in_time,
       round(CAST(count(t.source) AS DOUBLE) / count(*), 4) AS share_in_time,
       round(avg(l.steps), 2) AS mean_steps_by_links, round(avg(t.steps), 2) AS mean_steps_in_time,
       max(l.steps) AS most_steps_by_links, max(t.steps) AS most_steps_in_time,
       round(CAST(count(CASE WHEN t.days <= 30 THEN 1 END) AS DOUBLE) / count(*), 4) AS share_in_30_days,
       round(median(t.days), 1) AS median_days, round(max(t.days), 1) AS most_days,
       round(median(t.days - f.day), 1) AS median_days_after_their_first_email
FROM linked l LEFT JOIN timed t ON t.source = l.source AND t.target = l.target
     LEFT JOIN first f ON f.target = t.target;
