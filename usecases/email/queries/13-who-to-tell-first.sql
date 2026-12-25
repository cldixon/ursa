-- If ten people were told something, and each link had a small chance of passing it on, who should they be?
-- Ways of choosing ten, each scored by 2,000 simulated spreads at a 1% and a 5% chance; the ten count as reached.
-- "drawn at random" is 20 draws of ten: the mean over the draws, and in the last two columns the worst and best draw.
WITH picks AS (
  SELECT 'lowest constraint' AS choice, id, row_number() OVER (ORDER BY "constraint", id) AS place
    FROM constraint(office) WHERE "constraint" IS NOT NULL
  UNION ALL SELECT 'highest betweenness', id, row_number() OVER (ORDER BY betweenness DESC, id) FROM betweenness(office)
  UNION ALL SELECT 'write to the most people', id, row_number() OVER (ORDER BY degree DESC, id) FROM degree(office)
  UNION ALL SELECT 'elected apart (VoteRank)', id, rank FROM voterank(office, k => 10)
  UNION ALL SELECT 'chosen by simulation at 1%', id, rank
    FROM influence_maximization(office, k => 10, probability => 0.01, runs => 2000, seed => 1)
  UNION ALL SELECT concat('drawn at random ', d.value), p.id,
                   row_number() OVER (PARTITION BY d.value ORDER BY md5(concat(d.value, ' ', p.id)))
    FROM people p CROSS JOIN range(1, 21) d
), ten AS (SELECT * FROM picks WHERE place <= 10),
choices AS (SELECT DISTINCT choice FROM ten),
scores AS (
  SELECT 0.01 AS chance, c.choice, s.*
  FROM choices c, LATERAL cascade_size(office, seeds => (SELECT id FROM ten t WHERE t.choice = c.choice),
                                       probability => 0.01, runs => 2000, seed => 2) s
  UNION ALL SELECT 0.05, c.choice, s.*
  FROM choices c, LATERAL cascade_size(office, seeds => (SELECT id FROM ten t WHERE t.choice = c.choice),
                                       probability => 0.05, runs => 2000, seed => 2) s
)
SELECT chance, CASE WHEN choice LIKE 'drawn%' THEN 'drawn at random' ELSE choice END AS told,
       round(avg(mean_size), 1) AS people_reached, round(avg(stddev_size), 1) AS sd_between_runs,
       round(max(stddev_size) / sqrt(2000), 2) AS standard_error,
       round(min(mean_size), 1) AS worst_ten, round(max(mean_size), 1) AS best_ten
FROM scores GROUP BY 1, 2
ORDER BY chance, people_reached DESC, told;
