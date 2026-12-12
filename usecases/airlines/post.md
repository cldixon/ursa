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
routes under the Open Database License. The route table has 67,663 rows: an
airline, a source airport and a destination airport. We keep the nonstop
routes and merge the airlines that fly the same pair, which gives a directed
graph of **3,265 airports and 37,123 routes**. Each route carries its
great-circle distance in kilometres.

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

## Regions, found by the graph

Louvain community detection groups airports that have more routes among
themselves than with the rest. Run on the route graph, it draws the map you
would draw by hand: North America around Atlanta (694 airports), Europe around
Frankfurt, East Asia around Beijing, South America around São Paulo, Oceania
around Sydney, the former Soviet Union around Moscow, and northern Canada and
Alaska on their own. Nothing told it about continents.

## How Ursa compares

This is a small graph, and NetworkX and igraph are what an analyst would
reach for. We asked each the same seven questions and checked every answer
against Ursa's. All three agree. The times, on a 4-core cloud machine, in
seconds from Parquet files to answer:

| Question | Ursa | NetworkX | igraph |
|---|---:|---:|---:|
| PageRank | 0.041 | 0.100 | 0.052 |
| Betweenness | 0.245 | 20.844 | 0.704 |
| Fewest flights | 0.041 | 0.077 | 0.052 |
| Close Denver | 0.062 | 0.110 | 0.057 |
| Louvain | 0.041 | 0.311 | 0.059 |

At this size most of Ursa's time is starting the process and reading the
files, and the libraries' times leave out Python's start and imports. igraph
is as fast or faster on the Denver question, and its kernels alone are faster
than Ursa's whole run on everything except betweenness. Betweenness is where
the work is, and there Ursa is about 3 times faster than igraph and 85 times
faster than NetworkX.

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
