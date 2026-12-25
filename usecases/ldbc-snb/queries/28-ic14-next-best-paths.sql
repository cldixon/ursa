-- Not an LDBC query: beyond IC14's cheapest path, what are the five best routes between the two people?
SELECT path + 1 AS rank,
       array_to_string(array_prepend(arg_min(src, step), array_agg(dst ORDER BY step)), ';') AS people,
       CAST(max(cost) AS BIGINT) AS cost
FROM k_shortest_paths(trust, source => (SELECT ic14_person1 FROM params), target => (SELECT ic14_person2 FROM params),
                      k => 5, weight => weight, direction => 'out')
GROUP BY path
ORDER BY rank;
