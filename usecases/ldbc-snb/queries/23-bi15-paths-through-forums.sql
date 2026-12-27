-- BI15: how close are two people, where friends count as closer the more they talk in recently opened forums? (-1: not connected)
SELECT coalesce(max(cost), -1) AS weight
FROM shortest_path(forum_trust, source => (SELECT bi15_person1 FROM params), target => (SELECT bi15_person2 FROM params),
                   weight => weight, direction => 'out');
