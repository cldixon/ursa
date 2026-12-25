-- Question: do the laundering accounts sit together? Leiden communities of
-- accounts, and how many in each are on a laundering transfer.
-- lift: the community's share over the ledger's share; 1 is no better than
-- picking accounts at random. Accounts with no known label are not counted.
WITH members AS (
  SELECT c.leiden AS community, a.label
  FROM leiden(ledger, seed => 1) c JOIN accounts a ON a.id = c.id
), overall AS (
  SELECT 1.0 * count(*) FILTER (WHERE label = 'illicit') / count(*) AS share
  FROM accounts WHERE label <> 'unknown'
)
SELECT m.community, count(*) AS accounts,
       count(*) FILTER (WHERE m.label = 'illicit') AS illicit,
       round(100.0 * count(*) FILTER (WHERE m.label = 'illicit') / count(*), 1) AS illicit_pct,
       round(1.0 * count(*) FILTER (WHERE m.label = 'illicit') / count(*) / min(o.share), 2) AS lift
FROM members m CROSS JOIN overall o
WHERE m.label <> 'unknown'
GROUP BY m.community HAVING count(*) >= 10
ORDER BY illicit_pct DESC, accounts DESC, m.community
LIMIT 10;
