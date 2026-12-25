-- T-100 by route and month: exports is every row of every export, with the
-- export's number (prepare.py). A month is read from the newest export that has
-- it. Passengers are scheduled service's (class 'F'), as in the rest of the
-- demo; freight is every class's, in pounds (mail left out), as in the freight
-- network of ../post-t100.md. The fields are ../t100_segment.sql's.
WITH seg AS (
  SELECT export, column_1 * 100 + column_2 AS ym, CAST(column_3 AS VARCHAR) AS origin,
         CAST(column_7 AS VARCHAR) AS dest,
         CASE WHEN column_15 = 'F' THEN column_23 ELSE 0 END AS passengers, column_24 AS freight
  FROM ({exports})
), newest AS (
  SELECT ym, max(export) AS export FROM seg GROUP BY ym
), named AS (
  SELECT CAST(s.ym / 100 AS VARCHAR) || '-' || lpad(CAST(s.ym % 100 AS VARCHAR), 2, '0') AS month,
         coalesce(o.new_code, s.origin) AS src, coalesce(d.new_code, s.dest) AS dst, s.passengers, s.freight
  FROM seg s
  JOIN newest n ON n.ym = s.ym AND n.export = s.export
  LEFT JOIN read_csv('{code_changes}', header => true) o ON o.old_code = s.origin
  LEFT JOIN read_csv('{code_changes}', header => true) d ON d.old_code = s.dest
)
SELECT month, src, dst, CAST(sum(passengers) AS BIGINT) AS passengers, CAST(sum(freight) AS BIGINT) AS freight
FROM named
WHERE src <> dst
GROUP BY month, src, dst
HAVING sum(passengers) > 0 OR sum(freight) > 0
