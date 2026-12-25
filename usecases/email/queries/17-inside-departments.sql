-- Inside a department, does news travel faster? Four departments, each on its own emails only.
-- Pairs one leads to the other by links, and how many of them news from the first day reaches in 30 days.
WITH members AS (SELECT DISTINCT dept, id FROM (SELECT dept, src AS id FROM inside_emails UNION SELECT dept, dst FROM inside_emails)),
size AS (SELECT dept, count(*) AS people FROM members GROUP BY dept),
sent AS (SELECT dept, count(*) AS emails FROM inside_emails GROUP BY dept),
linked AS (
  SELECT m.dept, count(*) AS n FROM members m, LATERAL distances(inside, source => m.id) r WHERE r.hops > 0 GROUP BY m.dept
), timed AS (
  SELECT m.dept, count(*) AS n, count(CASE WHEN r.arrival <= 30 * 86400 THEN 1 END) AS month,
         median(r.arrival / 86400.0) AS days
  FROM members m, LATERAL temporal_reach(inside, seeds => m.id, time => second, start => 0) r
  WHERE r.hops > 0 GROUP BY m.dept
)
SELECT s.dept, s.people, e.emails, round(r.reciprocity, 3) AS answered, round(t.transitivity, 3) AS closed_triples,
       l.n AS pairs_by_links, round(CAST(x.n AS DOUBLE) / l.n, 3) AS share_in_time,
       round(CAST(x.month AS DOUBLE) / l.n, 3) AS share_in_30_days, round(x.days, 1) AS median_days
FROM size s JOIN sent e ON e.dept = s.dept JOIN linked l ON l.dept = s.dept JOIN timed x ON x.dept = s.dept
     JOIN reciprocity(inside, partition => dept) r ON r.dept = s.dept
     JOIN transitivity(inside, partition => dept) t ON t.dept = s.dept
ORDER BY s.dept;
