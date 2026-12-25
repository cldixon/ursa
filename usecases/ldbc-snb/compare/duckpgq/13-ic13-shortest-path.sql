-- IC13: how many friendships apart are these two people? (-1: not connected)
SELECT coalesce(max(hops), -1) AS hops
FROM GRAPH_TABLE (snb
  MATCH p = ANY SHORTEST (a:person WHERE a.id IN (SELECT ic13_person1 FROM params))
                          -[e1:knows]->*(b:person WHERE b.id IN (SELECT ic13_person2 FROM params))
  COLUMNS (path_length(p) AS hops)) CROSS JOIN params;
