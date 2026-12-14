SELECT id, round(pagerank, 6) AS pagerank FROM pagerank(club, direction => 'both') ORDER BY pagerank DESC, id LIMIT 5;
