-- Question: which text could not be used, and has to be read by a person?
-- Model text that matched no model or was a guess, and links between ADs that
-- were left out because they can't be right.
SELECT 'model text' AS what, rule AS why, make_text || ' | ' || model_text AS text, sum(n) AS uses
FROM '{data}/model_map.parquet'
WHERE source = 'ad' AND rule IN ('unmatched', 'no aircraft', 'family, a guess')
GROUP BY rule, make_text, model_text
UNION ALL
SELECT 'link', reason, ad || ' ' || column_name || ' | ' || text, 1
FROM '{data}/rejects.parquet'
ORDER BY what, why, text;
