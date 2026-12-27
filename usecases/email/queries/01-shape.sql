-- How many people, links and emails are there, and is the timed network without gaps?
WITH s AS (SELECT * FROM describe(office)), t AS (SELECT * FROM describe(post)),
     gaps AS (SELECT second AS before, lead(second) OVER (ORDER BY second) - second AS quiet FROM emails)
SELECT 'members' AS what, n_nodes AS amount FROM s
UNION ALL SELECT 'departments', count(DISTINCT department) FROM people
UNION ALL SELECT 'members with no email to or from a colleague', count(*)
  FROM degree(office, direction => 'both') WHERE degree = 0
UNION ALL SELECT 'links: one member ever emailed another', n_edges FROM s
UNION ALL SELECT 'members in the largest connected group', max(n)
  FROM (SELECT count(*) AS n FROM connected_components(office) GROUP BY connected_components)
UNION ALL SELECT 'timed network: people', n_nodes FROM t
UNION ALL SELECT 'timed network: emails, one a recipient', n_edges FROM t
UNION ALL SELECT 'timed network: links', count(*) FROM (SELECT DISTINCT src, dst FROM emails)
UNION ALL SELECT 'timed network: days from first email to last', (max(second) - min(second)) / 86400 FROM emails
UNION ALL SELECT 'timed network: days of the longest silence', max(quiet) / 86400 FROM gaps
UNION ALL SELECT 'timed network: day the longest silence starts', max(before) / 86400
  FROM gaps WHERE quiet = (SELECT max(quiet) FROM gaps)
UNION ALL SELECT 'timed network: emails after the longest silence', count(*)
  FROM emails WHERE second > (SELECT max(before) FROM gaps WHERE quiet = (SELECT max(quiet) FROM gaps))
UNION ALL SELECT 'timed network: emails sent in the same second as another', sum(n)
  FROM (SELECT count(*) AS n FROM emails GROUP BY second HAVING count(*) > 1)
ORDER BY what;
