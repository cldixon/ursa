-- Question: how big is the ledger, how much of it is laundering, and how
-- tangled is it?
-- in_a_loop: accounts in the largest strongly connected component, where money
-- could get back to where it started if time did not matter.
SELECT (SELECT count(*) FROM accounts) AS accounts,
       count(*) AS transfers,
       CAST(min(ts) AS DATE) AS first_day, CAST(max(ts) AS DATE) AS last_day,
       sum(laundering) AS laundering,
       round(100.0 * sum(laundering) / count(*), 2) AS laundering_pct,
       (SELECT max(n) FROM (SELECT count(*) AS n
                            FROM connected_components(ledger, mode => 'strong')
                            GROUP BY connected_components)) AS in_a_loop
FROM transfers;
