SELECT id, pagerank FROM pagerank(club, direction => 'both') ORDER BY pagerank DESC, id LIMIT 5;
