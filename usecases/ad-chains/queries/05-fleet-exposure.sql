-- Question: for one operator, which ADs are in force on each aircraft it operates?
-- From the operator to its aircraft, to their models, to the ADs that name
-- the model. rule says how the AD's text was matched to the model: anything
-- but 'exact' or 'series' needs a person to look.
-- The operator is picked outside the pattern on purpose: with
-- (o:operator WHERE o.id IN (SELECT ...)) this pattern plans a cross join of
-- its aircraft and every AD (README.md, "What was awkward").
SELECT x.aircraft, x.model, f.id AS ad, f.effective_date, f.subject, x.rule
FROM GRAPH_TABLE (fleet
  MATCH (o:operator)<-[:operated_by]-(a:aircraft)-[:registered_as]->(m:model)<-[t:applies_to]-(d:ad)
  COLUMNS (o.id AS operator, a.id AS aircraft, m.id AS model, d.id AS ad, t.rule AS rule)
) x
JOIN chosen_operator c ON c.id = x.operator
JOIN in_force f ON f.id = x.ad
ORDER BY x.aircraft, ad;
