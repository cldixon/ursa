-- Question: how much of the make and model text was matched, and by which rule?
-- texts counts different spellings, uses the ADs or aircraft that have them
-- (once per model an AD's text covers).
SELECT source, rule, count(*) AS texts, sum(n) AS uses, count(DISTINCT model) AS models
FROM '{data}/model_map.parquet'
GROUP BY source, rule
ORDER BY source, rule;
