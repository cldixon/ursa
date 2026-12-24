-- IC14 (v2): what is the cheapest path between two people, where a friendship costs less the more they reply to each other?
SELECT array_to_string(array_prepend(arg_min(src, step), array_agg(dst ORDER BY step)), ';') AS people,
       CAST(max(cost) AS BIGINT) AS cost
FROM shortest_path(trust, source => (SELECT ic14_person1 FROM params), target => (SELECT ic14_person2 FROM params),
                   weight => weight, direction => 'out')
HAVING count(*) > 0;
