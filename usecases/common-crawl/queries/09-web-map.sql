-- Question: what does the web look like? A position for each domain in the
-- cut, from its links alone (layout_fa2), with its community, for drawing.
-- map.py draws it; the Shell can too.
-- Not checked against expected/: a layout's floats are not a stable answer.
SELECT d.name, round(a.pos_x, 2) AS x, round(a.pos_y, 2) AS y, a.community,
       a.links_in, d.hc_pos
FROM algorithms(top_web, pos => layout_fa2(seed => 1), community => louvain(seed => 1),
                links_in => degree(direction => 'in')) a
JOIN top_domains d ON d.id = a.id
ORDER BY d.hc_pos;
