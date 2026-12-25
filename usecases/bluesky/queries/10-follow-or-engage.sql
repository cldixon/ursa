-- Do the communities people follow in match the ones they engage in?
-- Both graphs come from one collection window (collect_jetstream.py): the
-- follows made in it, and the likes, reposts and replies, a tie counting the
-- times. One row per follow community of at least 1% of the accounts in both:
-- the engagement community that most of its accounts are in, how many hold a
-- tenth of it or more, and, on every row, how alike the two divisions are
-- (normalized mutual information: 1 the same, 0 unrelated).
CREATE OR REPLACE VIEW interactions AS FROM '{data}/interactions.parquet';
CREATE OR REPLACE VIEW new_follows AS
  SELECT DISTINCT src, dst FROM interactions WHERE kind = 'follow' AND src <> dst;
CREATE OR REPLACE VIEW engagements AS
  SELECT src, dst, count(*) AS times FROM interactions
  WHERE kind <> 'follow' AND src <> dst GROUP BY src, dst;
CREATE OR REPLACE PROPERTY GRAPH window_follows
  EDGE TABLES (new_follows SOURCE KEY (src) DESTINATION KEY (dst));
CREATE OR REPLACE PROPERTY GRAPH engagement
  EDGE TABLES (engagements SOURCE KEY (src) DESTINATION KEY (dst));
WITH both_in AS (
  SELECT f.id, f.leiden AS f, e.leiden AS e
  FROM leiden(window_follows, seed => 1) f
  JOIN leiden(engagement, weight => times, seed => 1) e ON e.id = f.id),
cells AS (SELECT f, e, CAST(count(*) AS DOUBLE) AS n, min(id) AS first_id FROM both_in GROUP BY f, e),
fs AS (SELECT f, sum(n) AS nf, min(first_id) AS first_id FROM cells GROUP BY f),
es AS (SELECT e, sum(n) AS ne FROM cells GROUP BY e),
t AS (SELECT sum(n) AS n FROM cells),
info AS (
  SELECT 2 * (SELECT sum(c.n / t.n * ln(c.n * t.n / (fs.nf * es.ne)))
              FROM cells c JOIN fs ON fs.f = c.f JOIN es ON es.e = c.e CROSS JOIN t)
         / nullif((SELECT -sum(nf / n * ln(nf / n)) FROM fs CROSS JOIN t)
                + (SELECT -sum(ne / n * ln(ne / n)) FROM es CROSS JOIN t), 0) AS nmi)
SELECT row_number() OVER (ORDER BY fs.nf DESC, fs.first_id) AS follow_community,
       CAST(fs.nf AS BIGINT) AS accounts, CAST(max(c.n) AS BIGINT) AS in_main_engagement_community,
       round(max(c.n) / fs.nf, 3) AS share,
       sum(CASE WHEN c.n * 10 >= fs.nf THEN 1 ELSE 0 END) AS engagement_communities,
       round(max(info.nmi), 4) AS alike
FROM cells c JOIN fs ON fs.f = c.f CROSS JOIN t CROSS JOIN info
WHERE fs.nf * 100 >= t.n
GROUP BY fs.f, fs.nf, fs.first_id
ORDER BY follow_community;
