-- How did the news get to the last person who could hear it, step by step?
-- From the best-connected person on the first day. By links alone it would take the steps in the last column.
WITH who AS (
  SELECT src AS id FROM (SELECT DISTINCT src, dst FROM emails)
  GROUP BY src ORDER BY count(*) DESC, src LIMIT 1
), last AS (
  SELECT id FROM temporal_reach(post, seeds => (SELECT id FROM who), time => second, start => 0)
  ORDER BY arrival DESC, hops DESC, id LIMIT 1
)
SELECT p.step + 1 AS step, round(p.departure / 86400.0, 2) AS day,
       round((p.departure - lag(p.departure, 1, 0) OVER (ORDER BY p.step)) / 86400.0, 2) AS days_waited,
       (SELECT count(*) FROM shortest_path(post, source => (SELECT id FROM who), target => (SELECT id FROM last)))
         AS steps_by_links
FROM earliest_arrival(post, source => (SELECT id FROM who), target => (SELECT id FROM last),
                      time => second, start => 0) p
ORDER BY p.step;
