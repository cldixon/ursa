# Airline networks: hubs, and what breaks when one closes

Airports and nonstop routes make a graph anyone can picture. The questions are
the ones network planners at airlines and airports ask, and that travellers
feel: which airports hold the network together, how few flights a trip can
take, and which towns lose their only link to the world when a hub shuts (a
storm, a strike, a runway closure).

![The world route network: every nonstop airport pair as a line, airports as dots sized by their routes](route-map.svg)

## The graph

- **Nodes:** airports with at least one nonstop route. 3,265 in the sample.
- **Edges:** one per airport pair and direction with a nonstop route, however
  many airlines fly it. Directed (`src` to `dst`). 37,123 in the sample.
- **Weights:** `distance_km`, the great-circle distance between the two
  airports (haversine, mean Earth radius). `airlines` counts the carriers on
  the route; `carriers` lists their codes.

| File | Columns |
|---|---|
| `nodes.parquet` | `id` (BIGINT, the source's airport id), `code` (IATA, else ICAO), `name`, `city`, `country`, `lat`, `lon` |
| `edges.parquet` | `src`, `dst`, `airlines`, `carriers`, `distance_km`, `passengers`, `seats` (the last two NULL in the sample; T-100 only) |

`prep.py` leaves out routes with stops (11), routes whose airport is not in
`airports.dat` (571) and one self-loop; `sample/PROVENANCE.md` has the counts.
The queries name airports by `code`, so they run on any size.

**The data is old.** OpenFlights stopped updating its route database in June
2014, so this is the 2014 network: Istanbul's hub is Atatürk (ISL), closed
since 2019, and Denver has the routes it had then. It is a good teaching graph
and a real network, not today's schedule.

## Questions

| Query | Question |
|---|---|
| `01-busiest-hubs.sql` | Which airports have the most routes, and which does PageRank rank highest? |
| `02-bridges.sql` | Which airports sit on the most shortest trips between other airports (betweenness)? |
| `03-fewest-flights.sql` | The trip with the fewest flights from Ushuaia (Argentina) to Longyearbyen (Svalbard) |
| `04-shortest-distance.sql` | The same trip by the fewest kilometres (`shortest_path` weighted by distance) |
| `05-denver-stranded.sql` | If Denver closed, which airports would lose every connection to the main network? |
| `06-denver-reach.sql` | From mountain airports near Denver, how many airports are one or two flights away, with Denver open and closed? |
| `07-regions.sql` | The network's regions: Louvain communities, their sizes, busiest airport and main countries |
| `08-route-map.sql` | Map positions and a force-directed layout (`layout_fr`) of every airport, for drawing (not checked) |

"Denver closed" is a second property graph in `setup.sql`, `flights_without_den`:
the same tables with Denver and its routes filtered out by views, so every
algorithm runs on it unchanged.

### What the sample says

From `expected/` (the answers CI checks):

- **Hubs.** Atlanta has the highest PageRank; Frankfurt has the most routes (477).
  Paris, Los Angeles, Dubai and **Anchorage** have the highest betweenness.
  Anchorage has only 68 routes, but it is the way in and out of Alaska's
  bush airports: a bridge, not a hub.
- **Fewest flights.** Ushuaia to Longyearbyen takes 4 flights (USH, EZE, FRA,
  OSL, LYR). By distance, the shortest 4-flight route goes through London
  instead of Frankfurt: 16,706 km.
- **Denver closes.** 18 airports lose every connection to the rest of the
  network: Vail, Gunnison (Crested Butte), Hayden (Steamboat Springs),
  Montrose (Telluride), Cheyenne, Laramie and twelve small towns in Colorado,
  Wyoming, Nebraska and Kansas. From Jackson Hole the airports within two
  flights fall from 180 to 89; from Aspen, from 231 to 147.
- **Regions.** Louvain finds the regions you would draw by hand: North America
  around Atlanta (694 airports), Europe around Frankfurt, China and East Asia
  around Beijing, South America around São Paulo, Oceania around Sydney, the
  former Soviet Union around Moscow, plus northern Canada and Alaska apart.
  These are regions, not airline alliances: OpenFlights has no alliance data.

## Run it

```bash
cargo build --release -p ursa-cli                       # or a released ursa on the PATH
python3 usecases/airlines/run.py --size sample          # every query, checked against expected/
python3 usecases/airlines/fetch.py                      # rebuild the sample from the sources
python3 usecases/airlines/prep.py --size sample
python3 usecases/airlines/map.py                        # redraw route-map.svg
```

In Ursa Shell: [open the hubs, Ushuaia to Svalbard, and Denver closing](https://shell.ursagraph.dev/#run=WyItLSBBaXJsaW5lIG5ldHdvcmtzIGluIFVyc2EgU2hlbGw6IHRoZSBPcGVuRmxpZ2h0cyBzYW1wbGUsIGFzIHRoZSBTaGVsbCdzXG4tLSBkYXRhc2V0IGZpbGVzIGFpcmxpbmVzX2FpcnBvcnRzLnBhcnF1ZXQgYW5kIGFpcmxpbmVzX3JvdXRlcy5wYXJxdWV0LlxuQ1JFQVRFIFZJRVcgYWlycG9ydHMgQVMgRlJPTSAnYWlybGluZXNfYWlycG9ydHMucGFycXVldCc7IiwiQ1JFQVRFIFZJRVcgcm91dGVzIEFTIEZST00gJ2FpcmxpbmVzX3JvdXRlcy5wYXJxdWV0JzsiLCJDUkVBVEUgUFJPUEVSVFkgR1JBUEggZmxpZ2h0c1xuICBWRVJURVggVEFCTEVTIChhaXJwb3J0cylcbiAgRURHRSBUQUJMRVMgKHJvdXRlcyBTT1VSQ0UgS0VZIChzcmMpIFJFRkVSRU5DRVMgYWlycG9ydHMgKGlkKVxuICAgICAgICAgICAgICAgICAgICAgIERFU1RJTkFUSU9OIEtFWSAoZHN0KSBSRUZFUkVOQ0VTIGFpcnBvcnRzIChpZCkpOyIsIi0tIFRoZSBodWJzOiBtb3N0IHJvdXRlcyBpbiBhbmQgb3V0LCByYW5rZWQgYnkgUGFnZVJhbmsuXG5TRUxFQ1QgYS5jb2RlLCBhLmNpdHksIGQuZGVncmVlIEFTIHJvdXRlcywgcm91bmQocC5wYWdlcmFuaywgNSkgQVMgcGFnZXJhbmtcbkZST00gZGVncmVlKGZsaWdodHMsIGRpcmVjdGlvbiA9PiAnYm90aCcpIGRcbkpPSU4gcGFnZXJhbmsoZmxpZ2h0cykgcCBPTiBwLmlkID0gZC5pZFxuSk9JTiBhaXJwb3J0cyBhIE9OIGEuaWQgPSBkLmlkXG5PUkRFUiBCWSBwLnBhZ2VyYW5rIERFU0MgTElNSVQgMTA7IiwiLS0gVGhlIGZld2VzdCBmbGlnaHRzIGZyb20gVXNodWFpYSB0byBTdmFsYmFyZC5cblNFTEVDVCBwLnN0ZXAgKyAxIEFTIGZsaWdodCwgcy5jb2RlIEFTIFwiZnJvbVwiLCB0LmNvZGUgQVMgXCJ0b1wiXG5GUk9NIHNob3J0ZXN0X3BhdGgoZmxpZ2h0cyxcbiAgICAgICAgICAgICAgICAgICBzb3VyY2UgPT4gKFNFTEVDVCBpZCBGUk9NIGFpcnBvcnRzIFdIRVJFIGNvZGUgPSAnVVNIJyksXG4gICAgICAgICAgICAgICAgICAgdGFyZ2V0ID0-IChTRUxFQ1QgaWQgRlJPTSBhaXJwb3J0cyBXSEVSRSBjb2RlID0gJ0xZUicpKSBwXG5KT0lOIGFpcnBvcnRzIHMgT04gcy5pZCA9IHAuc3JjIEpPSU4gYWlycG9ydHMgdCBPTiB0LmlkID0gcC5kc3Rcbk9SREVSIEJZIHAuc3RlcDsiLCItLSBDbG9zZSBEZW52ZXI6IHdoaWNoIGFpcnBvcnRzIGxvc2UgZXZlcnkgY29ubmVjdGlvbj9cbkNSRUFURSBWSUVXIG9wZW5fYWlycG9ydHMgQVMgU0VMRUNUICogRlJPTSBhaXJwb3J0cyBXSEVSRSBjb2RlIDw-ICdERU4nOyIsIkNSRUFURSBWSUVXIG9wZW5fcm91dGVzIEFTIFNFTEVDVCAqIEZST00gcm91dGVzXG4gIFdIRVJFIHNyYyBJTiAoU0VMRUNUIGlkIEZST00gb3Blbl9haXJwb3J0cykgQU5EIGRzdCBJTiAoU0VMRUNUIGlkIEZST00gb3Blbl9haXJwb3J0cyk7IiwiQ1JFQVRFIFBST1BFUlRZIEdSQVBIIGZsaWdodHNfd2l0aG91dF9kZW5cbiAgVkVSVEVYIFRBQkxFUyAob3Blbl9haXJwb3J0cylcbiAgRURHRSBUQUJMRVMgKG9wZW5fcm91dGVzIFNPVVJDRSBLRVkgKHNyYykgUkVGRVJFTkNFUyBvcGVuX2FpcnBvcnRzIChpZClcbiAgICAgICAgICAgICAgICAgICAgICAgICAgIERFU1RJTkFUSU9OIEtFWSAoZHN0KSBSRUZFUkVOQ0VTIG9wZW5fYWlycG9ydHMgKGlkKSk7IiwiV0lUSCBhZnRlciBBUyAoU0VMRUNUIGlkLCBjb25uZWN0ZWRfY29tcG9uZW50cyBBUyBjIEZST00gY29ubmVjdGVkX2NvbXBvbmVudHMoZmxpZ2h0c193aXRob3V0X2RlbikpLFxuICAgICBtYWluIEFTIChTRUxFQ1QgYyBGUk9NIGFmdGVyIEdST1VQIEJZIGMgT1JERVIgQlkgY291bnQoKikgREVTQyBMSU1JVCAxKVxuU0VMRUNUIGEuY29kZSwgYS5jaXR5IEZST00gYWZ0ZXIgSk9JTiBhaXJwb3J0cyBhIFVTSU5HIChpZClcbldIRVJFIGFmdGVyLmMgPD4gKFNFTEVDVCBjIEZST00gbWFpbikgQU5EIGEuaWQgSU4gKFxuICBTRUxFQ1QgaWQgRlJPTSBjb25uZWN0ZWRfY29tcG9uZW50cyhmbGlnaHRzKVxuICBXSEVSRSBjb25uZWN0ZWRfY29tcG9uZW50cyA9IChTRUxFQ1QgY29ubmVjdGVkX2NvbXBvbmVudHMgRlJPTSBjb25uZWN0ZWRfY29tcG9uZW50cyhmbGlnaHRzKVxuICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICBHUk9VUCBCWSAxIE9SREVSIEJZIGNvdW50KCopIERFU0MgTElNSVQgMSkpXG5PUkRFUiBCWSBhLmNvZGU7Il0).
The link replays `shell.sql` (made with `bun web/scripts/share-link.ts
usecases/airlines/shell.sql`). **It works once the Shell serves the sample**:
`sample/nodes.parquet` and `sample/edges.parquet` uploaded to the Shell's
datasets as `airlines_airports.parquet` and `airlines_routes.parquet`, with the
ODbL notice in its manifest (URSA-124). Until then, the same SQL runs in the
CLI from a directory holding those two files.

## Sizes

| Size | Data | Where |
|---|---|---|
| `sample` | All of OpenFlights (2014 routes), about 400 KB | committed, `sample/` |
| `mid` | BTS T-100 Segment, all carriers, one year | `<cache>/mid`, not yet run |
| `full` | none: OpenFlights is the sample, T-100 for a year is `mid` | |

### `mid`: BTS T-100 Segment (to do by hand)

T-100 Segment is the US carriers' (and foreign carriers' US flights) monthly
departures, seats and passengers per airport pair: the weighted,
business-grade version of this graph. `transtats.bts.gov` needs a browser
download, and it is not reachable from cloud sessions, so `fetch.py` only
checks the file is there.

1. On BTS TranStats, "Air Carrier Statistics (Form 41 Traffic) - All Carriers",
   table **T-100 Segment (All Carriers)** (the URL in `usecase.toml`; check it
   still points there), download one year, these fields at least:
   `YEAR`, `MONTH`, `UNIQUE_CARRIER`, `ORIGIN_AIRPORT_ID`, `ORIGIN`,
   `ORIGIN_CITY_NAME`, `ORIGIN_COUNTRY_NAME`, `DEST_AIRPORT_ID`, `DEST`,
   `DEST_CITY_NAME`, `DEST_COUNTRY_NAME`, `DEPARTURES_PERFORMED`, `SEATS`,
   `PASSENGERS`, `DISTANCE`, `CLASS`.
2. Unzip the CSV (or one per month) into `~/.cache/ursa-usecases/airlines/raw/t100/`,
   and record the year and the file's SHA-256 in `usecase.toml`.
3. `python3 usecases/airlines/prep.py --size mid`, then
   `python3 usecases/airlines/run.py --size mid --report`.

`prep.py --size mid` keeps scheduled passenger service (`CLASS = 'F'`) with
passengers carried, and sums passengers and seats per airport pair over the
year. Untested until the data is fetched. Two things to know: T-100 has no
coordinates (`lat`, `lon` are NULL, so `map.py` and `08-route-map` draw
nothing useful on it), and its airports are US-centred, so queries 03 and 04
(Ushuaia to Svalbard) return no rows. The Denver questions are the interesting
ones there, with passengers to weigh them.

## Compared with NetworkX and igraph

`compare/compare.py` answers seven of the questions with each library and
checks every answer against Ursa's. On the sample all agree: degree, trip
lengths and the stranded airports exactly; PageRank, betweenness and
kilometres to the tolerances in `compare.py`; Louvain partitions within 0.02
of Ursa's modularity. Times are in
[`reports/2026-12-12-cloud-4cpu-16gb-sample-0.16.0-dev-compare.md`](reports/2026-12-12-cloud-4cpu-16gb-sample-0.16.0-dev-compare.md).

Library quirks, and how `compare/cell.py` handles them:

- **Clocks.** Ursa's time is its whole process: start, read both Parquet
  files, build the graph, answer. The libraries' "end to end" is read plus
  build plus kernel inside an already started Python with the libraries
  imported; `results.json` also has `process_s`, the whole process, which adds
  0.15 to 0.3 s of interpreter start and imports.
- **PageRank.** NetworkX stops when the L1 change is below `n * tol` (Ursa:
  below `tol`), so it is given `tol / n`. igraph solves exactly (PRPACK), so it
  differs from the iterative answers in the fifth digit. Ursa's default is 30
  iterations; the comparison asks all for up to 100.
- **Degree.** Ursa's `direction => 'both'` counts in- and out-routes, as
  NetworkX's `DiGraph.degree` and igraph's `degree(mode="all")` do.
- **Betweenness.** All three: directed, unnormalised, endpoints not counted.
- **Louvain.** Ursa runs it on the routes as undirected. NetworkX gets
  `to_undirected()`, igraph `as_undirected(mode="collapse")`. All are
  randomised, so the partitions differ; modularity is compared, on the same
  undirected simple graph.
- **Closing Denver.** NetworkX takes a subgraph view; igraph deletes the
  vertex, which renumbers the rest, so `cell.py` maps the indices back.

## Data and licence

OpenFlights' airport, airline and route databases are under the
[Open Database License (ODbL) 1.0](https://opendatacommons.org/licenses/odbl/1-0/),
their contents under the Database Contents License 1.0
([`data/LICENSE`](https://github.com/jpatokal/openflights/blob/master/data/LICENSE)
in `jpatokal/openflights`). The committed sample is a derived database of them
and is under the ODbL 1.0 too, with attribution in `sample/PROVENANCE.md`. The
code here is under the repository's licences. Airports and airlines are not
personal data. BTS T-100 is a US government work in the public domain.
