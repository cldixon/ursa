-- Question: what is the full history of one AD, back to the first?
-- Every AD behind chosen_ad at any depth. Where one AD replaced two, both
-- lines are here. A row marked "only mentioned" is an AD the data lacks.
WITH newest_ad AS (SELECT id FROM chosen_ad)
SELECT h.steps_back, h.ad, ad.effective_date,
       CASE WHEN ad.in_data THEN ad.subject ELSE '(only mentioned)' END AS subject
FROM GRAPH_TABLE (chains
  MATCH p = ANY SHORTEST (newest WHERE newest.id IN (SELECT id FROM newest_ad))
            -[s:supersedes]->{1,}(older)
  COLUMNS (older.id AS ad, path_length(p) AS steps_back)
) h
JOIN ad ON ad.id = h.ad
ORDER BY h.steps_back, h.ad;
