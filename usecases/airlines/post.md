---
title: "Close Denver: what an airline route graph says about hubs"
description: "The world's airline routes as a graph in Ursa SQL: the hubs, the bridges, the shortest trips, and the 18 airports that lose the world when Denver closes."
usecase: airlines
draft: true
---

Every winter storm teaches the same lesson. When a big hub shuts for a day,
the damage is not spread evenly. Some airports barely notice. Others, often
small towns with one or two routes, lose their only way out.

Airline network planners know which airports those are. So do the people who
run the hubs. This post asks the same questions of the world's route network,
in SQL, with Ursa: which airports hold the network together, how few flights a
trip can take, and what breaks when one hub closes.

![The world route network: every nonstop airport pair as a line](route-map.svg)

## The data

[OpenFlights](https://openflights.org/data) publishes airports, airlines and
routes under the Open Database License. The route table has 67,663 rows, and
a row is not a route: it is one airline on one route. London to New York is a
dozen rows. So before there is a graph of airports there is an aggregation,
one edge per airport pair with its airlines counted:

```sql
CREATE VIEW routes AS
  SELECT src, dst, count(DISTINCT airline) AS airlines
  FROM raw_routes
  WHERE stops = '0'
  GROUP BY src, dst;
```

That is all the data preparation there is, and it's the SQL anyone who has
written a report already knows. In Ursa the next statement is the graph. The
result is a directed graph of **3,265 airports and 37,123 routes**, each with
its airlines and its great-circle distance in kilometres.

One caveat up front. OpenFlights stopped updating routes in June 2014, so this
is the 2014 network. Istanbul's hub is still Atatürk, which closed in 2019. The
shape of the network has not changed much since; the details have.

The whole graph is about 400 KB of Parquet. In Ursa it is two views and a
property graph:

```sql
CREATE VIEW airports AS FROM 'nodes.parquet';
CREATE VIEW routes AS FROM 'edges.parquet';
CREATE PROPERTY GRAPH flights
  VERTEX TABLES (airports)
  EDGE TABLES (routes SOURCE KEY (src) REFERENCES airports (id)
                      DESTINATION KEY (dst) REFERENCES airports (id));
```

## Which airports are the hubs?

Counting routes is the obvious first answer. Frankfurt has the most, 477,
followed by Paris, Amsterdam and Istanbul. PageRank tells a slightly different
story, because it rewards routes from airports that are themselves well
connected:

```sql
SELECT a.code, a.city, d.degree AS routes, p.pagerank
FROM degree(flights, direction => 'both') d
JOIN pagerank(flights) p ON p.id = d.id
JOIN airports a ON a.id = d.id
ORDER BY p.pagerank DESC LIMIT 10;
```

Atlanta comes first, then Istanbul, Chicago O'Hare and Denver. Denver has 335
routes, fewer than any European hub in the top ten, but many of them come from
small airports that have nowhere else to go. Hold that thought.

So far a route counts once, however many airlines fly it. Weight it by its
airlines, `pagerank(flights, weight => airlines)`, and the busy, contested
routes count for more. Atlanta stays first, but Los Angeles climbs from 13th
to 3rd, London Heathrow from 17th to 6th and Singapore from 21st to 8th.
Their routes are the ones several airlines compete on.

## Which airports are bridges?

Betweenness counts how many of the shortest trips between all pairs of
airports change planes at a given airport. Paris, Los Angeles and Dubai lead.
Fourth is the surprise: **Anchorage**, with only 68 routes. It is the way in
and out of Alaska's bush airports, so every trip between them and the rest of
the world goes through it. A hub has many routes. A bridge has the routes that
nothing else has.

## The fewest flights to the end of the world

Ushuaia in Argentina is the southernmost airport with scheduled flights.
Longyearbyen in Svalbard is the northernmost. How few flights does it take?

```sql
SELECT p.step + 1 AS flight, s.code AS "from", t.code AS "to"
FROM shortest_path(flights,
                   source => (SELECT id FROM airports WHERE code = 'USH'),
                   target => (SELECT id FROM airports WHERE code = 'LYR')) p
JOIN airports s ON s.id = p.src JOIN airports t ON t.id = p.dst
ORDER BY p.step;
```

Four: Ushuaia, Buenos Aires, Frankfurt, Oslo, Longyearbyen. Add
`weight => distance_km` and the same function finds the four flights with the
fewest kilometres instead, through London rather than Frankfurt: 16,706 km.

## Close Denver

Now the question from the start. Take Denver out of the network, with every
route to or from it, and see who is left stranded. In Ursa that is a second
property graph over two filtered views, so every algorithm runs on it
unchanged:

```sql
CREATE VIEW airports_without_den AS SELECT * FROM airports WHERE code <> 'DEN';
CREATE VIEW routes_without_den AS SELECT * FROM routes
  WHERE src IN (SELECT id FROM airports_without_den)
    AND dst IN (SELECT id FROM airports_without_den);
CREATE PROPERTY GRAPH flights_without_den ...;
```

Then compare the connected components before and after. **Eighteen airports
lose every connection to the rest of the world.** Some are ski towns: Vail,
Gunnison for Crested Butte, Hayden for Steamboat Springs, Montrose for
Telluride. Others are Cheyenne, Laramie, Sheridan and Riverton in Wyoming,
and small towns in Nebraska and Kansas such as North Platte, Dodge City and
McCook, whose one route went to Denver.

The airports that do keep a link still feel it. From Jackson Hole, the
airports within two flights fall from 180 to 89. From Aspen, from 231 to 147.
Salt Lake City, a hub itself, barely notices: 777 to 757.

Denver is a hub and a bridge at once: the gateway to the mountain West, as
Anchorage is to Alaska.

Is Denver the worst airport to lose? One call checks every airport at once:
`articulation_points(flights)` finds each airport whose closure splits the
network and counts who is cut off. Denver is not even close. **Closing
Anchorage strands 87 airports.** Papeete strands 26, Bogotá 24 and
Yellowknife 19. Denver ties Bethel,
Alaska, for fifth with 18.

## Hub and spoke, or point to point

Airlines build networks in two ways. A network carrier funnels everything
through its hub; a low-cost carrier flies between pairs of cities. The routes
show which is which. For each airline, the share of its routes that touch its
busiest airport:

| Airline | Routes | Busiest airport | Share there |
|---|---:|---|---:|
| Turkish Airlines | 538 | Istanbul (ISL) | 81% |
| Lufthansa | 507 | Frankfurt | 56% |
| Air China | 780 | Beijing | 33% |
| Delta | 1,146 | Atlanta | 29% |
| Southwest | 1,095 | Chicago Midway | 11% |
| Ryanair | 2,484 | London Stansted | 10% |

(Counting only the routes each airline flies itself. 22% of the route rows in
OpenFlights are codeshares: one airline selling seats on a flight another
airline operates.)

The other side of point to point is the airports that depend on one airline.
At Rome Ciampino every route is flown by the same airline. At Bergamo and
Charleroi it is 99%, at Beauvais 98%, at London Stansted 90%. When that airline
moves a base, the airport doesn't lose a route; it loses its schedule.

## Regions, found by the graph

Louvain community detection groups airports that have more routes among
themselves than with the rest. Run on the route graph, it draws the map you
would draw by hand: North America around Atlanta (694 airports), Europe around
Frankfurt, East Asia around Beijing, South America around São Paulo, Oceania
around Sydney, the former Soviet Union around Moscow, and northern Canada and
Alaska on their own. Nothing told it about continents.

## How Ursa compares

This is a small graph, and pandas with NetworkX or igraph is what an analyst
would reach for. Speed isn't the main point at this size: most questions
answer in under a second whichever tool you pick. The question is what it takes to get from the files to an
answer.

So we did one task three ways, starting from the raw OpenFlights files: the
ten airports with the highest PageRank, each route weighted by its airlines,
and the airports stranded when Denver closes. In Ursa it is one SQL file:
`read_csv`, the `GROUP BY` above, `CREATE PROPERTY GRAPH`, two queries. With
the libraries it is pandas to read and aggregate, a conversion into the
library's graph, the algorithms, and a conversion back. All three give the
same answers. On a 4-core cloud machine, the whole process, cold:

| | Ursa | pandas + NetworkX | pandas + igraph |
|---|---|---|---|
| Install | one binary | pandas, networkx, scipy | pandas, igraph |
| Lines of code | 30 | 23 | 23 |
| Changes of form | 0 | 3 | 3 |
| Seconds to answer | 0.15 | 0.80 | 0.53 |
| Peak memory, MB | 95 | 149 | 127 |

Ursa's version is longer, and it's fair to say why. Ursa's `read_csv` can't
yet be told that `\N` means NULL, so the SQL filters it by hand; and closing
Denver takes a view and a second graph, where NetworkX takes one
`subgraph()` call. What Ursa saves is the changes of form. The data stays a
table the whole way: no DataFrame, no graph object to build from it, no
mapping of node numbers back to airport codes. The aggregation and the graph
analysis are one language, in one process.

We also asked all three engines eleven of the questions above, from the
prepared Parquet files, and checked every answer against Ursa's. All agree.
With Python's start and imports counted, as Ursa's own start always is, Ursa
is the fastest on every question: 0.06 s for PageRank against 0.72 s for
NetworkX and 0.54 s for igraph. Leave the start out and igraph is faster on
the small questions. Betweenness is where the work is: 0.26 s for Ursa, 0.67 s
for igraph and 22 s for NetworkX.

## What Ursa can't do yet

Building this showed what an airline analyst would ask for next. Some of it
Ursa added while we wrote: scaled closeness, distances in kilometres from one
airport to all the others, and the single worst closure above. Some is still
missing. There is no way yet to route on one airline only, no max flow for
when we have seat counts, and no edge betweenness to rank the routes
themselves. Each of these is on the list.

## Run it yourself

The sample is committed, so it runs in seconds:

```bash
cargo build --release -p ursa-cli
python3 usecases/airlines/run.py --size sample
```

Or open the [Ursa Shell example](https://shell.ursagraph.dev/#run=WyItLSBBaXJsaW5lIG5ldHdvcmtzIGluIFVyc2EgU2hlbGw6IHRoZSBPcGVuRmxpZ2h0cyBzYW1wbGUsIGFzIHRoZSBTaGVsbCdzXG4tLSBkYXRhc2V0IGZpbGVzIGFpcmxpbmVzX2FpcnBvcnRzLnBhcnF1ZXQgYW5kIGFpcmxpbmVzX3JvdXRlcy5wYXJxdWV0LlxuQ1JFQVRFIFZJRVcgYWlycG9ydHMgQVMgRlJPTSAnYWlybGluZXNfYWlycG9ydHMucGFycXVldCc7IiwiQ1JFQVRFIFZJRVcgcm91dGVzIEFTIEZST00gJ2FpcmxpbmVzX3JvdXRlcy5wYXJxdWV0JzsiLCJDUkVBVEUgUFJPUEVSVFkgR1JBUEggZmxpZ2h0c1xuICBWRVJURVggVEFCTEVTIChhaXJwb3J0cylcbiAgRURHRSBUQUJMRVMgKHJvdXRlcyBTT1VSQ0UgS0VZIChzcmMpIFJFRkVSRU5DRVMgYWlycG9ydHMgKGlkKVxuICAgICAgICAgICAgICAgICAgICAgIERFU1RJTkFUSU9OIEtFWSAoZHN0KSBSRUZFUkVOQ0VTIGFpcnBvcnRzIChpZCkpOyIsIi0tIFRoZSBodWJzOiBtb3N0IHJvdXRlcyBpbiBhbmQgb3V0LCByYW5rZWQgYnkgUGFnZVJhbmsuXG5TRUxFQ1QgYS5jb2RlLCBhLmNpdHksIGQuZGVncmVlIEFTIHJvdXRlcywgcm91bmQocC5wYWdlcmFuaywgNSkgQVMgcGFnZXJhbmtcbkZST00gZGVncmVlKGZsaWdodHMsIGRpcmVjdGlvbiA9PiAnYm90aCcpIGRcbkpPSU4gcGFnZXJhbmsoZmxpZ2h0cykgcCBPTiBwLmlkID0gZC5pZFxuSk9JTiBhaXJwb3J0cyBhIE9OIGEuaWQgPSBkLmlkXG5PUkRFUiBCWSBwLnBhZ2VyYW5rIERFU0MgTElNSVQgMTA7IiwiLS0gVGhlIGZld2VzdCBmbGlnaHRzIGZyb20gVXNodWFpYSB0byBTdmFsYmFyZC5cblNFTEVDVCBwLnN0ZXAgKyAxIEFTIGZsaWdodCwgcy5jb2RlIEFTIFwiZnJvbVwiLCB0LmNvZGUgQVMgXCJ0b1wiXG5GUk9NIHNob3J0ZXN0X3BhdGgoZmxpZ2h0cyxcbiAgICAgICAgICAgICAgICAgICBzb3VyY2UgPT4gKFNFTEVDVCBpZCBGUk9NIGFpcnBvcnRzIFdIRVJFIGNvZGUgPSAnVVNIJyksXG4gICAgICAgICAgICAgICAgICAgdGFyZ2V0ID0-IChTRUxFQ1QgaWQgRlJPTSBhaXJwb3J0cyBXSEVSRSBjb2RlID0gJ0xZUicpKSBwXG5KT0lOIGFpcnBvcnRzIHMgT04gcy5pZCA9IHAuc3JjIEpPSU4gYWlycG9ydHMgdCBPTiB0LmlkID0gcC5kc3Rcbk9SREVSIEJZIHAuc3RlcDsiLCItLSBDbG9zZSBEZW52ZXI6IHdoaWNoIGFpcnBvcnRzIGxvc2UgZXZlcnkgY29ubmVjdGlvbj9cbkNSRUFURSBWSUVXIG9wZW5fYWlycG9ydHMgQVMgU0VMRUNUICogRlJPTSBhaXJwb3J0cyBXSEVSRSBjb2RlIDw-ICdERU4nOyIsIkNSRUFURSBWSUVXIG9wZW5fcm91dGVzIEFTIFNFTEVDVCAqIEZST00gcm91dGVzXG4gIFdIRVJFIHNyYyBJTiAoU0VMRUNUIGlkIEZST00gb3Blbl9haXJwb3J0cykgQU5EIGRzdCBJTiAoU0VMRUNUIGlkIEZST00gb3Blbl9haXJwb3J0cyk7IiwiQ1JFQVRFIFBST1BFUlRZIEdSQVBIIGZsaWdodHNfd2l0aG91dF9kZW5cbiAgVkVSVEVYIFRBQkxFUyAob3Blbl9haXJwb3J0cylcbiAgRURHRSBUQUJMRVMgKG9wZW5fcm91dGVzIFNPVVJDRSBLRVkgKHNyYykgUkVGRVJFTkNFUyBvcGVuX2FpcnBvcnRzIChpZClcbiAgICAgICAgICAgICAgICAgICAgICAgICAgIERFU1RJTkFUSU9OIEtFWSAoZHN0KSBSRUZFUkVOQ0VTIG9wZW5fYWlycG9ydHMgKGlkKSk7IiwiV0lUSCBhZnRlciBBUyAoU0VMRUNUIGlkLCBjb25uZWN0ZWRfY29tcG9uZW50cyBBUyBjIEZST00gY29ubmVjdGVkX2NvbXBvbmVudHMoZmxpZ2h0c193aXRob3V0X2RlbikpLFxuICAgICBtYWluIEFTIChTRUxFQ1QgYyBGUk9NIGFmdGVyIEdST1VQIEJZIGMgT1JERVIgQlkgY291bnQoKikgREVTQyBMSU1JVCAxKVxuU0VMRUNUIGEuY29kZSwgYS5jaXR5IEZST00gYWZ0ZXIgSk9JTiBhaXJwb3J0cyBhIFVTSU5HIChpZClcbldIRVJFIGFmdGVyLmMgPD4gKFNFTEVDVCBjIEZST00gbWFpbikgQU5EIGEuaWQgSU4gKFxuICBTRUxFQ1QgaWQgRlJPTSBjb25uZWN0ZWRfY29tcG9uZW50cyhmbGlnaHRzKVxuICBXSEVSRSBjb25uZWN0ZWRfY29tcG9uZW50cyA9IChTRUxFQ1QgY29ubmVjdGVkX2NvbXBvbmVudHMgRlJPTSBjb25uZWN0ZWRfY29tcG9uZW50cyhmbGlnaHRzKVxuICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICBHUk9VUCBCWSAxIE9SREVSIEJZIGNvdW50KCopIERFU0MgTElNSVQgMSkpXG5PUkRFUiBCWSBhLmNvZGU7Il0) for the hubs,
the trip to Svalbard and the Denver closure in your browser.

The data: OpenFlights airports, airlines and routes, © OpenFlights
contributors, ODbL 1.0.
